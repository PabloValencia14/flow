//! Reject corrections that lose a substantial part of the dictated text.

use std::collections::HashMap;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

fn words(text: &str) -> Vec<String> {
    text.nfkd()
        .filter(|&c| !is_combining_mark(c))
        .collect::<String>()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn informative(word: &str) -> bool {
    word.chars().count() > 2
        && !matches!(
            word,
            "que"
                | "con"
                | "por"
                | "para"
                | "del"
                | "los"
                | "las"
                | "una"
                | "uno"
                | "sus"
                | "son"
                | "era"
                | "como"
                | "pero"
                | "este"
                | "esta"
                | "ese"
                | "esa"
                | "esto"
                | "eso"
                | "hay"
                | "fue"
                | "muy"
        )
}

pub(super) fn preserves_coverage(original: &str, candidate: &str) -> bool {
    let source = words(original);
    if source.len() < 8 {
        return true;
    }
    let edited = words(candidate);
    let mut available = HashMap::<&str, usize>::new();
    for word in &edited {
        *available.entry(word).or_default() += 1;
    }
    let mut matched = 0;
    for word in &source {
        if let Some(count) = available.get_mut(word.as_str()) {
            if *count > 0 {
                *count -= 1;
                matched += 1;
            }
        }
    }
    if matched * 100 < source.len() * 75 {
        return false;
    }

    // A long prefix can pass a length check while losing the final sentence.
    let tail: Vec<_> = source
        .iter()
        .rev()
        .filter(|w| informative(w))
        .take(4)
        .collect();
    if tail.len() < 2 {
        return true;
    }
    let edited_tail: Vec<_> = edited
        .iter()
        .rev()
        .filter(|w| informative(w))
        .take(8.max(edited.len() / 3))
        .collect();
    let matches = tail
        .iter()
        .filter(|word| edited_tail.contains(word))
        .count();
    matches >= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_middle_or_end_without_numbers() {
        let source = "El equipo revisará las propuestas durante la mañana y enviará los documentos corregidos al departamento jurídico después de la reunión.";
        assert!(!preserves_coverage(
            source,
            "El equipo revisará las propuestas durante la mañana."
        ));
        assert!(!preserves_coverage(source, "El equipo revisará las propuestas durante la mañana y enviará los documentos corregidos."));
        assert!(preserves_coverage(source, "El equipo revisara las propuestas durante la mañana. Y enviará los documentos corregidos al departamento jurídico después de la reunión."));
    }
}
