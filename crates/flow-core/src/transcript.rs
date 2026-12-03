const MAX_OVERLAP_WORDS: usize = 24;

/// Joins transcripts from overlapping audio windows. Require a matching
/// phrase so a guessed overlap cannot discard a word, negation, or number.
pub fn merge_overlapping(previous: &str, incoming: &str) -> String {
    let previous = previous.trim();
    let incoming = incoming.trim();
    if previous.is_empty() {
        return incoming.to_owned();
    }
    if incoming.is_empty() {
        return previous.to_owned();
    }

    let prefix: Vec<_> = incoming.split_whitespace().take(MAX_OVERLAP_WORDS).map(comparable).collect();
    let suffix: Vec<_> = previous.split_whitespace().rev().take(prefix.len()).map(comparable).collect();
    let overlap = (2..=suffix.len())
        .rev()
        .find(|&len| {
            suffix[..len].iter().rev().zip(&prefix[..len])
                .all(|(left, right)| !left.is_empty() && left == right)
        })
        .unwrap_or(0);
    if overlap == 0 {
        return format!("{previous} {incoming}");
    }

    let rest = incoming.split_whitespace().skip(overlap).collect::<Vec<_>>().join(" ");
    if rest.is_empty() {
        previous.to_owned()
    } else {
        format!("{previous} {rest}")
    }
}

fn comparable(word: &str) -> String {
    // Keep interior punctuation and signs because 1,5, 15, and -15 are distinct.
    word.trim_matches(|c| matches!(c, '.' | ',' | ':' | ';' | '¿' | '?' | '¡' | '!' | '"' | '«' | '»' | '(' | ')'))
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_a_phrase_across_two_windows() {
        assert_eq!(
            merge_overlapping("Llegamos tarde, al puerto", "Tarde al puerto y buscamos sitio."),
            "Llegamos tarde, al puerto y buscamos sitio."
        );
    }

    #[test]
    fn keeps_numbers_and_negations_when_the_boundary_is_uncertain() {
        for (earlier, later) in [
            ("El precio era 1,5 euros", "El precio era 15 euros en total."),
            ("Era menos de -15 euros", "Era menos de 15 euros en total."),
            ("Sí, enviamos el informe", "No enviamos el informe aún."),
            ("Se puede repetir mañana", "Mañana vuelvo a llamar."),
        ] {
            assert_eq!(merge_overlapping(earlier, later), format!("{earlier} {later}"));
        }
    }

    #[test]
    fn handles_empty_and_fully_overlapped_text() {
        assert_eq!(merge_overlapping(" ", " Gracias. "), "Gracias.");
        assert_eq!(merge_overlapping(" Antes de ayer. ", ""), "Antes de ayer.");
        assert_eq!(merge_overlapping("Fue antes de ayer", "Antes de ayer."), "Fue antes de ayer");
    }
}
