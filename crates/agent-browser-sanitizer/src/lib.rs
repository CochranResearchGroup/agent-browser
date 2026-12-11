//! Shared redaction and local verification for browser observation exports.

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashSet,
    io,
    path::Path,
    process::Stdio,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

mod literals;
mod ocr;

pub const FAILED: &str = "sanitize_failed";
pub const INCONCLUSIVE: &str = "sanitize_inconclusive";
pub const OCR_MISSING: &str =
    "sanitize_inconclusive: install Tesseract with English language data and make it available on PATH";

pub fn is_inconclusive(error: &str) -> bool {
    matches!(error, INCONCLUSIVE | OCR_MISSING)
}
const DEFAULT_CONFIG: &str = include_str!("../sanitizer.json");
static DEFAULT_SANITIZER: OnceLock<Result<Arc<Sanitizer>, &'static str>> = OnceLock::new();
const PLACEHOLDERS: [&str; 4] = ["[token]", "[email]", "[host]", "[publication site]"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    minimum_ocr_confidence: f64,
    rules: Vec<RuleConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleConfig {
    replacement: String,
    #[serde(default)]
    patterns: Vec<String>,
    #[serde(default)]
    domains: Vec<String>,
}

struct Rule {
    replacement: String,
    patterns: Vec<Regex>,
    domains: Vec<Regex>,
    dom_patterns: Vec<(String, bool)>,
}

pub struct Sanitizer {
    rules: Vec<Rule>,
    original_tokens: HashSet<Vec<char>>,
    minimum_ocr_confidence: f64,
}

impl Sanitizer {
    /// Load the operator's single config, or use the shipped table when absent.
    pub fn load(config_dir: &Path) -> Result<Arc<Self>, &'static str> {
        match std::fs::read_to_string(config_dir.join("sanitizer.json")) {
            Ok(contents) => Self::from_config(&contents).map(Arc::new),
            Err(error) if error.kind() == io::ErrorKind::NotFound => DEFAULT_SANITIZER
                .get_or_init(|| Self::from_config(DEFAULT_CONFIG).map(Arc::new))
                .clone(),
            Err(_) => Err(FAILED),
        }
    }

    pub fn from_config(contents: &str) -> Result<Self, &'static str> {
        let config: Config = serde_json::from_str(contents).map_err(|_| FAILED)?;
        if !(0.0..=100.0).contains(&config.minimum_ocr_confidence)
            || config.rules.len() < 2
            || config.rules.len() > PLACEHOLDERS.len()
            || config.rules[0].replacement != "[token]"
            || config.rules[1].replacement != "[email]"
        {
            return Err(FAILED);
        }
        let mut rules = Vec::new();
        let mut original_tokens = HashSet::new();
        let mut seen = HashSet::new();
        for rule in config.rules {
            if !PLACEHOLDERS.contains(&rule.replacement.as_str())
                || !seen.insert(rule.replacement.clone())
                || (rule.patterns.is_empty() && rule.domains.is_empty())
            {
                return Err(FAILED);
            }
            for domain in &rule.domains {
                original_tokens.extend(ocr::tokens(domain));
                original_tokens.extend(domain.split('.').flat_map(ocr::tokens));
            }
            for pattern in &rule.patterns {
                for literal in literals::pattern_literals(pattern) {
                    original_tokens.extend(ocr::tokens(&literal));
                }
            }
            let mut dom_patterns: Vec<_> = rule
                .patterns
                .iter()
                .map(|pattern| (pattern.clone(), false))
                .collect();
            let patterns = rule
                .patterns
                .into_iter()
                .map(|pattern| {
                    let compiled = Regex::new(&format!("(?i:{pattern})")).map_err(|_| FAILED)?;
                    if compiled.is_match("")
                        || PLACEHOLDERS.iter().any(|value| compiled.is_match(value))
                    {
                        return Err(FAILED);
                    }
                    Ok(compiled)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let domains = rule.domains.into_iter().map(|domain| {
                if domain.is_empty() || !domain.split('.').all(|label| {
                    !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                }) {
                    return Err(FAILED);
                }
                dom_patterns.push((format!(
                    r"(^|[^a-z0-9.-])(?:[a-z0-9-]+\.)*{}(?=$|[^a-z0-9.-]|\.+(?:$|[^a-z0-9.]))",
                    regex::escape(&domain)
                ), true));
                Regex::new(&format!(
                    r"(?i)(?:^|[^a-z0-9.-])((?:[a-z0-9-]+\.)*{})(?:$|[^a-z0-9.-]|\.+(?:$|[^a-z0-9.]))",
                    regex::escape(&domain)
                )).map_err(|_| FAILED)
            }).collect::<Result<Vec<_>, _>>()?;
            rules.push(Rule {
                replacement: rule.replacement,
                patterns,
                domains,
                dom_patterns,
            });
        }
        Ok(Self {
            rules,
            original_tokens,
            minimum_ocr_confidence: config.minimum_ocr_confidence,
        })
    }

    /// Build a page script that redacts visible DOM text and installs a restore callback.
    pub fn sanitize_dom(&self, restore_key: &str) -> String {
        let patterns: Vec<_> = self
            .rules
            .iter()
            .flat_map(|rule| {
                rule.dom_patterns
                    .iter()
                    .map(|(source, domain)| (&rule.replacement, source, domain))
            })
            .collect();
        format!(
            "{}({}, {})",
            include_str!("dom.js").trim(),
            serde_json::json!(patterns),
            serde_json::json!(restore_key)
        )
    }

    pub fn restore_dom(restore_key: &str) -> String {
        format!("(() => {{ const restore = globalThis[{}]; if (typeof restore !== 'function') return false; restore(); return true; }})()", serde_json::json!(restore_key))
    }

    /// Redact a single browser string, with token URLs handled before emails and hosts.
    pub fn sanitize_text(&self, text: &str) -> String {
        self.redact_text(text, |_| {})
    }

    /// Retain matched originals locally when a caller will verify the same
    /// observation's pixels. These values must never be exported or logged.
    pub fn sanitize_text_with_originals(&self, text: &str) -> (String, Vec<String>) {
        let mut originals = Vec::new();
        let redacted = self.redact_text(text, |original| originals.push(original.to_owned()));
        (redacted, originals)
    }

    fn redact_text(&self, text: &str, mut replaced: impl FnMut(&str)) -> String {
        let mut output = text.to_owned();
        for rule in &self.rules {
            for pattern in &rule.patterns {
                output = pattern
                    .replace_all(&output, |captures: &regex::Captures<'_>| {
                        replaced(&captures[0]);
                        rule.replacement.as_str()
                    })
                    .into_owned();
            }
            for domain in &rule.domains {
                // The whole match includes delimiters. Re-scan from immediately
                // after each host so the delimiter can be shared by adjacent hosts.
                let mut offset = 0;
                while let Some(found) = domain
                    .captures_at(&output, offset)
                    .and_then(|captures| captures.get(1))
                {
                    let start = found.start();
                    replaced(found.as_str());
                    output.replace_range(found.range(), &rule.replacement);
                    offset = start + rule.replacement.len();
                }
            }
        }
        output
    }

    pub fn verify_text(&self, text: &str, expected: &[String]) -> Result<(), &'static str> {
        if self.sanitize_text(text) != text {
            return Err(FAILED);
        }
        Self::verify_expected(text, expected)
    }

    fn verify_expected(text: &str, expected: &[String]) -> Result<(), &'static str> {
        let text = text.to_ascii_lowercase();
        if expected.iter().any(|placeholder| {
            !PLACEHOLDERS.contains(&placeholder.as_str()) || !text.contains(placeholder)
        }) {
            return Err(INCONCLUSIVE);
        }
        Ok(())
    }

    /// Preserve JSON types and enforce the same policy on keys and values.
    pub fn sanitize_json(&self, value: Value) -> Result<Value, &'static str> {
        match value {
            Value::String(text) => {
                let text = self.sanitize_text(&text);
                self.verify_text(&text, &[])?;
                Ok(Value::String(text))
            }
            Value::Array(values) => values
                .into_iter()
                .map(|value| self.sanitize_json(value))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            Value::Object(values) => {
                let mut sanitized = serde_json::Map::new();
                for (key, value) in values {
                    let key = self.sanitize_text(&key);
                    self.verify_text(&key, &[])?;
                    if sanitized.insert(key, self.sanitize_json(value)?).is_some() {
                        return Err(FAILED);
                    }
                }
                Ok(Value::Object(sanitized))
            }
            value => Ok(value),
        }
    }

    /// Check the full screenshot with local OCR, and check serialized text separately.
    pub async fn verify(
        &self,
        screenshot: &[u8],
        text: &str,
        expected: &[String],
    ) -> Result<(), &'static str> {
        self.verify_with_originals(screenshot, text, expected, &[])
            .await
    }

    /// Use the originals collected during redaction to recognize uncertain OCR
    /// that resembles a protected value from this particular capture.
    pub async fn verify_with_originals(
        &self,
        screenshot: &[u8],
        text: &str,
        expected: &[String],
        originals: &[String],
    ) -> Result<(), &'static str> {
        self.verify_text(text, expected)?;
        Self::verify_originals_absent(text, originals)?;
        let tsv = timeout(Duration::from_secs(15), local_ocr(screenshot))
            .await
            .map_err(|_| INCONCLUSIVE)??;
        self.verify_ocr(&tsv, expected, originals)
    }

    fn verify_originals_absent(text: &str, originals: &[String]) -> Result<(), &'static str> {
        if originals.is_empty() {
            return Ok(());
        }
        let text = text.to_lowercase();
        for original in originals {
            let original = original.to_lowercase();
            if !original.is_empty()
                && text.match_indices(&original).any(|(index, matched)| {
                    let left = text[..index].chars().next_back();
                    let right = text[index + matched.len()..].chars().next();
                    !left.is_some_and(char::is_alphanumeric)
                        && !right.is_some_and(char::is_alphanumeric)
                })
            {
                return Err(FAILED);
            }
        }
        Ok(())
    }

    fn verify_ocr(
        &self,
        tsv: &str,
        expected: &[String],
        originals: &[String],
    ) -> Result<(), &'static str> {
        let words = ocr::parse_tsv(tsv)?;
        if words.is_empty() {
            return Ok(());
        }
        let recognized = words
            .iter()
            .map(|word| word.text)
            .collect::<Vec<_>>()
            .join(" ");
        self.verify_text(&recognized, &[])?;
        Self::verify_originals_absent(&recognized, originals)?;
        Self::verify_expected(&recognized, expected)?;

        let capture_tokens: HashSet<_> = originals
            .iter()
            .flat_map(|original| ocr::tokens(original))
            .collect();
        let uncertain = words
            .iter()
            .filter(|word| word.confidence < self.minimum_ocr_confidence)
            .flat_map(|word| ocr::tokens(word.text))
            .any(|token| {
                self.original_tokens
                    .iter()
                    .chain(&capture_tokens)
                    .any(|original| ocr::within_two_edits(&token, original))
            });
        if uncertain {
            return Err(INCONCLUSIVE);
        }
        Ok(())
    }
}

async fn local_ocr(screenshot: &[u8]) -> Result<String, &'static str> {
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", "eng", "tsv"])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => OCR_MISSING,
            _ => INCONCLUSIVE,
        })?;
    let mut input = child.stdin.take().ok_or(INCONCLUSIVE)?;
    let (_, output) = tokio::try_join!(
        async move { input.write_all(screenshot).await },
        child.wait_with_output()
    )
    .map_err(|_| INCONCLUSIVE)?;
    if !output.status.success() {
        return Err(INCONCLUSIVE);
    }
    String::from_utf8(output.stdout).map_err(|_| INCONCLUSIVE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tsv(words: &[(&str, f64)]) -> String {
        let mut result = format!("{}\n", ocr::HEADER);
        for (word, confidence) in words {
            result.push_str(&format!(
                "5\t1\t1\t1\t1\t1\t0\t0\t10\t10\t{confidence}\t{word}\n"
            ));
        }
        result
    }

    #[test]
    fn low_confidence_requires_a_near_match_to_an_original() {
        let sanitizer = Sanitizer::from_config(DEFAULT_CONFIG).unwrap();
        let (text, originals) = sanitizer.sanitize_text_with_originals("fixture@example.test");
        assert_eq!(text, "[email]");
        assert_eq!(originals, ["fixture@example.test"]);
        let recognized = tsv(&[("[email]", 95.0), ("F1xtureExample.test", 79.9)]);
        assert_eq!(
            sanitizer.verify_ocr(&recognized, &["[email]".into()], &originals),
            Err(INCONCLUSIVE)
        );
        assert_eq!(
            sanitizer.verify_ocr(&tsv(&[("Sundae", 22.0), ("Hub", 42.0)]), &[], &[]),
            Ok(())
        );
        assert_eq!(
            sanitizer.verify_ocr(&tsv(&[("F1xtureExample.test", 80.0)]), &[], &originals),
            Ok(())
        );
        assert_eq!(
            sanitizer.verify_ocr(
                &tsv(&[("fixture@example.test", 95.0)]),
                &["[email]".into()],
                &originals
            ),
            Err(FAILED)
        );
        assert_eq!(
            sanitizer.verify_ocr(&tsv(&[]), &["[email]".into()], &originals),
            Ok(())
        );
        assert_eq!(
            sanitizer.verify_ocr(&tsv(&[("word", f64::NAN)]), &[], &[]),
            Err(INCONCLUSIVE)
        );
        assert_eq!(
            sanitizer.verify_ocr("not a TSV response", &[], &[]),
            Err(INCONCLUSIVE)
        );
    }

    #[test]
    fn handles_domain_boundaries_and_token_urls() {
        let mut config: Value = serde_json::from_str(DEFAULT_CONFIG).unwrap();
        config["rules"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "replacement": "[host]",
                "domains": ["example.internal"]
            }));
        config["rules"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "replacement": "[publication site]",
                "domains": ["example.org"]
            }));
        let sanitizer = Sanitizer::from_config(&config.to_string()).unwrap();
        let input = "EXAMPLE.INTERNAL,cdn.example.internal;example.internal.test https://login.example/redirect?code=Synthetic123 example.org";
        assert_eq!(
            sanitizer.sanitize_text(input),
            "[host],[host];example.internal.test [token] [publication site]"
        );
        let defaults = Sanitizer::from_config(DEFAULT_CONFIG).unwrap();
        assert_eq!(
            defaults.sanitize_text("example.internal example.org fixture@example.test"),
            "example.internal example.org [email]"
        );
    }
}
