use regex_syntax::hir::{Class, Hir, HirKind};

const MAX_ALTERNATIVES: usize = 32;

/// Extract bounded, fully literal regex branches. Open-ended matches supply
/// their actual originals at capture time rather than treating syntax as text.
pub(super) fn pattern_literals(pattern: &str) -> Vec<String> {
    let Ok(hir) = regex_syntax::Parser::new().parse(pattern) else {
        return Vec::new();
    };
    match hir.kind() {
        HirKind::Alternation(branches) => branches.iter().filter_map(spellings).flatten().collect(),
        _ => spellings(&hir).unwrap_or_default(),
    }
}

fn spellings(hir: &Hir) -> Option<Vec<String>> {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => Some(vec![String::new()]),
        HirKind::Literal(literal) => Some(vec![String::from_utf8(literal.0.to_vec()).ok()?]),
        HirKind::Capture(capture) => spellings(&capture.sub),
        HirKind::Repetition(repetition) if repetition.min == 0 && repetition.max == Some(1) => {
            let mut alternatives = spellings(&repetition.sub)?;
            alternatives.push(String::new());
            (alternatives.len() <= MAX_ALTERNATIVES).then_some(alternatives)
        }
        HirKind::Class(Class::Unicode(class)) => {
            let characters: Vec<_> = class
                .iter()
                .flat_map(|range| range.start()..=range.end())
                .take(MAX_ALTERNATIVES + 1)
                .map(|character| character.to_string())
                .collect();
            (characters.len() <= MAX_ALTERNATIVES).then_some(characters)
        }
        HirKind::Alternation(branches) => {
            let mut result = Vec::new();
            for branch in branches {
                result.extend(spellings(branch)?);
                if result.len() > MAX_ALTERNATIVES {
                    return None;
                }
            }
            Some(result)
        }
        HirKind::Concat(parts) => {
            let mut result = vec![String::new()];
            for part in parts {
                let suffixes = spellings(part)?;
                if result.len() * suffixes.len() > MAX_ALTERNATIVES {
                    return None;
                }
                result = result
                    .iter()
                    .flat_map(|prefix| {
                        suffixes
                            .iter()
                            .map(move |suffix| format!("{prefix}{suffix}"))
                    })
                    .collect();
            }
            Some(result)
        }
        _ => None,
    }
}
