use crate::INCONCLUSIVE;

pub(super) const HEADER: &str =
    "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

pub(super) struct Word<'a> {
    pub text: &'a str,
    pub confidence: f64,
}

pub(super) fn parse_tsv(tsv: &str) -> Result<Vec<Word<'_>>, &'static str> {
    let mut lines = tsv.lines();
    if lines.next() != Some(HEADER) {
        return Err(INCONCLUSIVE);
    }
    let mut words = Vec::new();
    for line in lines {
        let fields: Vec<_> = line.splitn(12, '\t').collect();
        let [level, coordinates @ .., confidence, word] = fields.as_slice() else {
            return Err(INCONCLUSIVE);
        };
        if coordinates.len() != 9
            || coordinates
                .iter()
                .any(|field| field.parse::<u32>().is_err())
        {
            return Err(INCONCLUSIVE);
        }
        match *level {
            "5" => {
                let confidence = confidence.parse::<f64>().map_err(|_| INCONCLUSIVE)?;
                let text = word.trim();
                if !(0.0..=100.0).contains(&confidence) || text.is_empty() {
                    return Err(INCONCLUSIVE);
                }
                words.push(Word { text, confidence });
            }
            "1" | "2" | "3" | "4" if *confidence == "-1" && word.is_empty() => {}
            _ => return Err(INCONCLUSIVE),
        }
    }
    Ok(words)
}

/// Keep punctuation used inside emails, hostnames and site aliases.
pub(super) fn tokens(text: &str) -> impl Iterator<Item = Vec<char>> + '_ {
    text.split(|character: char| !character.is_alphanumeric() && !".@_-".contains(character))
        .map(|token| token.trim_matches(|character: char| !character.is_alphanumeric()))
        .filter_map(|token| {
            let normalized: Vec<_> = token.chars().flat_map(char::to_lowercase).collect();
            (normalized.len() >= 4).then_some(normalized)
        })
}

/// Compare only the diagonal band that can still be reached in two edits.
pub(super) fn within_two_edits(left: &[char], right: &[char]) -> bool {
    const LIMIT: usize = 2;
    const TOO_FAR: usize = LIMIT + 1;
    if left.len().abs_diff(right.len()) > LIMIT {
        return false;
    }
    let mut previous = vec![TOO_FAR; right.len() + 1];
    let mut current = previous.clone();
    for (column, value) in previous.iter_mut().take(LIMIT + 1).enumerate() {
        *value = column;
    }
    for (index, character) in left.iter().enumerate() {
        let row = index + 1;
        let start = row.saturating_sub(LIMIT).max(1);
        let end = (row + LIMIT).min(right.len());
        current[start - 1] = if start == 1 { row } else { TOO_FAR };
        if end < right.len() {
            current[end + 1] = TOO_FAR;
        }
        for column in start..=end {
            current[column] = (previous[column] + 1)
                .min(current[column - 1] + 1)
                .min(previous[column - 1] + usize::from(*character != right[column - 1]));
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()] <= LIMIT
}
