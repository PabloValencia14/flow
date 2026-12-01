use unicode_general_category::{GeneralCategory, get_general_category};

const MAX_OVERLAP_WORDS: usize = 24;

pub fn combine_committed_and_tail(committed: &str, tail: &str) -> String {
    if committed.trim().is_empty() {
        return tail.trim().to_owned();
    }
    if tail.trim().is_empty() {
        return committed.trim().to_owned();
    }
    merge_chunks(committed, tail)
}

pub fn merge_chunks(existing: &str, incoming: &str) -> String {
    let new_words: Vec<_> = incoming.split_whitespace().collect();
    let mut previous_keys: Vec<_> = existing
        .split_whitespace()
        .rev()
        .take(MAX_OVERLAP_WORDS)
        .map(word_key)
        .collect();
    if previous_keys.is_empty() {
        return new_words.join(" ");
    }
    if new_words.is_empty() {
        return existing.to_owned();
    }

    previous_keys.reverse();
    let new_keys: Vec<_> = new_words
        .iter()
        .take(MAX_OVERLAP_WORDS)
        .map(|word| word_key(word))
        .collect();
    let max_overlap = previous_keys.len().min(new_keys.len());
    let overlap = (1..=max_overlap)
        .rev()
        .find(|&count| {
            let required = if count == 1 {
                1
            } else {
                ((count as f64 * 0.7).ceil() as usize).max(2)
            };
            let matches = previous_keys[previous_keys.len() - count..]
                .iter()
                .zip(&new_keys[..count])
                .filter(|(left, right)| !left.is_empty() && left == right)
                .count();
            matches >= required && (count > 1 || new_keys[0].encode_utf16().count() >= 5)
        })
        .unwrap_or(0);

    let suffix = new_words[overlap..].join(" ");
    if suffix.is_empty() {
        return existing.to_owned();
    }
    format!("{} {suffix}", existing.trim_end())
}

fn word_key(word: &str) -> String {
    word.chars()
        // The previous .NET filter classifies UTF-16 char units.
        .filter(|ch| {
            ch.len_utf16() == 1
                && matches!(
                    get_general_category(*ch),
                    GeneralCategory::UppercaseLetter
                        | GeneralCategory::LowercaseLetter
                        | GeneralCategory::TitlecaseLetter
                        | GeneralCategory::ModifierLetter
                        | GeneralCategory::OtherLetter
                        | GeneralCategory::DecimalNumber
                )
        })
        .map(|ch| {
            let mut lowercase = ch.to_lowercase();
            let first = lowercase.next().unwrap_or(ch);
            if lowercase.next().is_none() {
                first
            } else {
                ch
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{combine_committed_and_tail, merge_chunks};

    #[test]
    fn merges_the_overlap_without_reformatting_old_text() {
        assert_eq!(
            merge_chunks(
                "Vamos\na Córdoba, mañana.  ",
                "CÓRDOBA mañana a primera hora"
            ),
            "Vamos\na Córdoba, mañana. a primera hora"
        );
        assert_eq!(merge_chunks("sí", "SÍ, vale"), "sí SÍ, vale");
        assert_eq!(merge_chunks("Perfecto. ", "perfecto"), "Perfecto. ");
        assert_eq!(combine_committed_and_tail("  ", "  hola  "), "hola");
    }
}
