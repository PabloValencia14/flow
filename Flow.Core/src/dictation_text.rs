//! Deterministic cleanup around the contextual dictation model.
//!
//! This module mirrors Flow.Windows' DictationTextProcessor. Patterns that need
//! lookaround or backreferences are handled by small scanners so this stays on
//! the linear-time regex engine.

use std::sync::OnceLock;

use regex::{Captures, Regex};
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

fn cached_regex(cache: &'static OnceLock<Regex>, pattern: &'static str) -> &'static Regex {
    cache.get_or_init(|| Regex::new(pattern).expect("valid dictation regex"))
}

fn bracketed_stage_note_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(
        &RE,
        r"(?i)^\s*(?:\[[^\]]+\]|\([^)]+\)|\*[^*]+\*|♪[^♪]*♪|[.…,;:!?¡¿—\s-]+)\s*$",
    )
}

fn embedded_asr_artifact_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // The optional prefix capture replaces the source lookbehind. It is
    // restricted to one line, and is put back by the replacement closure.
    cached_regex(
        &RE,
        r"(?im)^(?P<prefix>.*?[\s.!?])?(?:dictado breve en español de españa\.?|transcribe literalmente las palabras pronunciadas\.?|gracias por ver (?:el|este|mi) v[íi]deo\.?|subt[íi]tulos (?:realizados )?por[^.\n]*\.?)\s*$",
    )
}

fn model_wrapper_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(
        &RE,
        r"(?i)^\s*(?:```(?:text|plaintext)?\s*)?(?:texto final|respuesta)\s*:\s*|\s*```\s*$",
    )
}

fn assistant_reply_prefix_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(
        &RE,
        r"(?i)^\s*(?:aquí tienes(?: la corrección| el texto)?|te dejo(?: la corrección| el texto)?|he corregido|(?:texto|resultado) (?:corregido|editado|final)\s*(?:es|:)|la (?:transcripción|corrección)(?: final| corregida)?\s*(?:es|:)|este es el texto(?: final| corregido)?\s*(?:es|:)|(?:por supuesto|claro)[,!:.]\s*(?:aquí|te|la (?:transcripción|corrección)|el texto)|lo siento[,!:]|como (?:ia|modelo)|espero que)\b",
    )
}

fn assistant_reply_marker_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(
        &RE,
        r"(?im)^\s*(?:aquí tienes(?: la corrección| el texto)?|te dejo(?: la corrección| el texto)?|he corregido|(?:texto|resultado) (?:corregido|editado|final)\s*(?:es|:)|la (?:transcripción|corrección)(?: final| corregida)?\s*(?:es|:)|este es el texto(?: final| corregido)?\s*(?:es|:)|nota\s*:|explicación\s*:|si quieres que|espero que)",
    )
}

fn reasoning_or_structured_reply_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(
        &RE,
        r"(?i)^\s*(?:analysis|reasoning|thoughts?)\s*:|^\s*<(?:analysis|reasoning|final|answer)\b|^\s*(?:\{|\[)",
    )
}

fn code_fence_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(&RE, r"(?i)```(?:text|plaintext)?")
}

fn ellipsis_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(&RE, r"(?:\.{3,}|…+)")
}

fn space_before_punctuation_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(&RE, r"\s+([,.;:!?])")
}

fn many_spaces_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(&RE, r"[ \t]{2,}")
}

fn many_line_breaks_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached_regex(&RE, r"\n{3,}")
}

fn is_letter(ch: char) -> bool {
    ch.len_utf16() == 1
        && matches!(
            get_general_category(ch),
            GeneralCategory::UppercaseLetter
                | GeneralCategory::LowercaseLetter
                | GeneralCategory::TitlecaseLetter
                | GeneralCategory::ModifierLetter
                | GeneralCategory::OtherLetter
        )
}

fn is_number(ch: char) -> bool {
    ch.len_utf16() == 1
        && matches!(
            get_general_category(ch),
            GeneralCategory::DecimalNumber
                | GeneralCategory::LetterNumber
                | GeneralCategory::OtherNumber
        )
}

fn is_letter_or_decimal_digit(ch: char) -> bool {
    is_letter(ch) || get_general_category(ch) == GeneralCategory::DecimalNumber
}

fn is_word_character(ch: char) -> bool {
    is_letter(ch) || is_number(ch)
}

fn simple_lowercase(ch: char) -> char {
    let mut lower = ch.to_lowercase();
    let first = lower.next().unwrap_or(ch);
    if lower.next().is_none() && u32::from(first) <= u32::from(u16::MAX) {
        first
    } else {
        ch
    }
}

fn normalize_hallucination_key(text: &str) -> String {
    let decomposed: String = text.nfkd().collect();
    let mut builder = String::with_capacity(decomposed.len());
    let mut pending_space = false;

    // CharUnicodeInfo.GetUnicodeCategory(char) and char.IsLetterOrDigit(char)
    // inspect UTF-16 code units. Surrogate halves therefore act as separators,
    // just as they do in the C# source implementation.
    for unit in decomposed.encode_utf16() {
        let Some(ch) = char::from_u32(u32::from(unit)) else {
            if !builder.is_empty() {
                pending_space = true;
            }
            continue;
        };

        if get_general_category(ch) == GeneralCategory::NonspacingMark {
            continue;
        }

        if is_letter_or_decimal_digit(ch) {
            if pending_space && !builder.is_empty() {
                builder.push(' ');
            }
            builder.push(simple_lowercase(ch));
            pending_space = false;
        } else if !builder.is_empty() {
            pending_space = true;
        }
    }

    builder
}

fn strip_trailing_asr_artifacts(text: &str) -> String {
    let mut current = text.trim().to_owned();

    for _ in 0..3 {
        let next = embedded_asr_artifact_regex()
            .replace_all(&current, |captures: &Captures<'_>| {
                captures
                    .name("prefix")
                    .map_or_else(String::new, |prefix| prefix.as_str().to_owned())
            })
            .trim()
            .to_owned();

        if next == current {
            break;
        }
        current = next;
    }

    current
}

fn normalize_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn consume_repeated_ascii(text: &str, start: usize, wanted: char, minimum: usize) -> Option<usize> {
    let mut cursor = start;
    let mut count = 0usize;

    while let Some(ch) = text.get(cursor..)?.chars().next() {
        if !ch.is_ascii() || ch.to_ascii_lowercase() != wanted {
            break;
        }
        count += 1;
        cursor += ch.len_utf8();
    }

    (count >= minimum).then_some(cursor)
}

fn hesitation_match_end(text: &str, start: usize) -> Option<usize> {
    let first = text.get(start..)?.chars().next()?.to_ascii_lowercase();
    let after_first = start + first.len_utf8();

    match first {
        'e' => {
            let second = text
                .get(after_first..)?
                .chars()
                .next()?
                .to_ascii_lowercase();
            let after_second = after_first + second.len_utf8();
            match second {
                'h' | 'm' => consume_repeated_ascii(text, after_second, second, 0),
                'e' => consume_repeated_ascii(text, after_second, 'e', 1),
                _ => None,
            }
        }
        'm' => consume_repeated_ascii(text, after_first, 'm', 1),
        'h' => {
            let second = text
                .get(after_first..)?
                .chars()
                .next()?
                .to_ascii_lowercase();
            if second != 'm' {
                return None;
            }
            let after_second = after_first + second.len_utf8();
            consume_repeated_ascii(text, after_second, 'm', 1)
        }
        _ => None,
    }
}

fn remove_hesitations(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied_until = 0usize;
    let mut scan = 0usize;

    while scan < text.len() {
        if let Some(end) = hesitation_match_end(text, scan) {
            let previous_is_letter = text[..scan].chars().next_back().is_some_and(is_letter);
            let next_is_letter = text[end..].chars().next().is_some_and(is_letter);

            if !previous_is_letter && !next_is_letter {
                output.push_str(&text[copied_until..scan]);
                output.push(' ');
                copied_until = end;
                scan = end;
                continue;
            }
        }

        let ch = text[scan..]
            .chars()
            .next()
            .expect("scan remains on a character boundary");
        scan += ch.len_utf8();
    }

    output.push_str(&text[copied_until..]);
    output
}

fn next_char_boundary(text: &str, at: usize) -> usize {
    if at >= text.len() {
        return text.len();
    }
    at + text[at..]
        .chars()
        .next()
        .expect("at is a character boundary")
        .len_utf8()
}

fn find_repeated_word_at(text: &str, start: usize) -> Option<(usize, usize)> {
    let first = text.get(start..)?.chars().next()?;
    if !is_word_character(first) || text[..start].chars().next_back().is_some_and(is_letter) {
        return None;
    }

    let mut first_end = start;
    while let Some(ch) = text.get(first_end..)?.chars().next() {
        if !is_word_character(ch) {
            break;
        }
        first_end += ch.len_utf8();
    }

    let mut second_start = first_end;
    while matches!(text.get(second_start..)?.chars().next(), Some(' ' | '\t')) {
        second_start += text[second_start..].chars().next()?.len_utf8();
    }
    if second_start == first_end {
        return None;
    }

    let mut second_end = second_start;
    for original_ch in text[start..first_end].chars() {
        let candidate_ch = text.get(second_end..)?.chars().next()?;
        if simple_lowercase(original_ch) != simple_lowercase(candidate_ch) {
            return None;
        }
        second_end += candidate_ch.len_utf8();
    }

    if text[second_end..].chars().next().is_some_and(is_letter) {
        return None;
    }

    Some((first_end, second_end))
}

fn remove_adjacent_repeated_words_once(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied_until = 0usize;
    let mut scan = 0usize;

    while scan < text.len() {
        if let Some((first_end, match_end)) = find_repeated_word_at(text, scan) {
            output.push_str(&text[copied_until..scan]);
            output.push_str(&text[scan..first_end]);
            copied_until = match_end;
            scan = match_end;
            continue;
        }

        scan = next_char_boundary(text, scan);
    }

    output.push_str(&text[copied_until..]);
    output
}

fn remove_obvious_stutters(text: &str) -> String {
    let mut current = text.to_owned();

    for _ in 0..3 {
        let next = remove_adjacent_repeated_words_once(&current);
        if next == current {
            break;
        }
        current = next;
    }

    current
}

fn remove_repeated_punctuation(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;

    while cursor < text.len() {
        let ch = text[cursor..]
            .chars()
            .next()
            .expect("cursor remains on a character boundary");
        let after_first = cursor + ch.len_utf8();

        if matches!(ch, ',' | ';' | ':') {
            let mut repeated_start = after_first;
            while let Some(next) = text.get(repeated_start..).and_then(|s| s.chars().next()) {
                if !next.is_whitespace() {
                    break;
                }
                repeated_start += next.len_utf8();
            }

            if text.get(repeated_start..).and_then(|s| s.chars().next()) == Some(ch) {
                output.push(ch);
                cursor = repeated_start;
                while text.get(cursor..).and_then(|s| s.chars().next()) == Some(ch) {
                    cursor += ch.len_utf8();
                }
                continue;
            }
        }

        output.push(ch);
        cursor = after_first;
    }

    output
}

fn normalize(text: &str) -> String {
    let with_single_spaces = many_spaces_regex().replace_all(text, " ");
    let lines = with_single_spaces
        .split('\n')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n");
    many_line_breaks_regex()
        .replace_all(&lines, "\n\n")
        .trim()
        .to_owned()
}

fn utf16_length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Filters prompt leakage, silence hallucinations, and low-confidence
/// non-speech segments before they enter preview text or final dictation.
pub fn clean_asr_segment_text(
    text: Option<&str>,
    no_speech_probability: Option<f64>,
    avg_log_prob: Option<f64>,
    compression_ratio: Option<f64>,
    token_probability: Option<f64>,
) -> String {
    let Some(text) = text else {
        return String::new();
    };
    let trimmed = text.trim();
    if trimmed.is_empty() || bracketed_stage_note_regex().is_match(trimmed) {
        return String::new();
    }

    if no_speech_probability.is_some_and(|value| value >= 0.60)
        || (no_speech_probability.is_some_and(|value| value >= 0.40)
            && avg_log_prob.is_some_and(|value| value < -0.80))
        || avg_log_prob.is_some_and(|value| value < -1.25)
        || compression_ratio.is_some_and(|value| value >= 2.40)
    {
        return String::new();
    }

    let stripped = strip_trailing_asr_artifacts(trimmed);
    if stripped.trim().is_empty() {
        return String::new();
    }

    let key = normalize_hallucination_key(&stripped);
    if key.is_empty() {
        return String::new();
    }

    const ALWAYS_HALLUCINATED_KEYS: &[&str] = &[
        "transcribe literalmente las palabras pronunciadas",
        "dictado breve en espanol de espana",
        "dictado breve en espanol de espana transcribe literalmente las palabras pronunciadas",
        "gracias por ver el video",
        "gracias por ver este video",
        "gracias por ver mi video",
        "gracias por ver el proximo video",
        "gracias por vernos",
        "gracias por mirar",
        "gracias por ver",
        "suscribete al canal",
        "suscribete",
        "no olvides suscribirte",
        "dale a like",
        "dale like y suscribete",
        "dale me gusta y suscribete",
        "fin de la transcripcion",
        "amara org",
        "subtitulos realizados por la comunidad de amara org",
        "thank you for watching",
        "thanks for watching",
        "please subscribe",
    ];
    if ALWAYS_HALLUCINATED_KEYS.contains(&key.as_str()) {
        return String::new();
    }

    const HALLUCINATED_PREFIXES: &[&str] = &[
        "subtitulos realizados por",
        "subtitulos por",
        "subtitulado por",
        "traducido por",
        "subtitles by",
        "subtitled by",
    ];
    if HALLUCINATED_PREFIXES
        .iter()
        .any(|prefix| key.starts_with(prefix))
    {
        return String::new();
    }

    const SILENCE_PRONE_CLOSING_KEYS: &[&str] = &[
        "gracias",
        "muchas gracias",
        "de nada",
        "hasta la proxima",
        "nos vemos en el proximo video",
        "thank you",
        "thanks",
    ];
    if SILENCE_PRONE_CLOSING_KEYS.contains(&key.as_str())
        && (no_speech_probability.is_some_and(|value| value >= 0.20)
            || avg_log_prob.is_some_and(|value| value < -0.45)
            || token_probability.is_some_and(|value| value > 0.0 && value < 0.60))
    {
        return String::new();
    }

    stripped
}

/// Determines whether a segment should be confirmed against audio energy.
pub fn needs_audio_energy_confirmation(
    text: Option<&str>,
    no_speech_probability: Option<f64>,
    avg_log_prob: Option<f64>,
) -> bool {
    if no_speech_probability.is_some_and(|value| value >= 0.25)
        || avg_log_prob.is_some_and(|value| value < -0.55)
    {
        return true;
    }

    let Some(text) = text else {
        return false;
    };
    if text.trim().is_empty() {
        return false;
    }

    let key = normalize_hallucination_key(text);
    [
        "gracias",
        "muchas gracias",
        "de nada",
        "hasta la proxima",
        "nos vemos en el proximo video",
        "thank you",
        "thanks",
    ]
    .contains(&key.as_str())
}

/// Prepares ASR output before sending it to the contextual correction model.
pub fn prepare_for_correction(
    text: &str,
    remove_fillers: bool,
    remove_repetitions: bool,
) -> String {
    if text.trim().is_empty() {
        return String::new();
    }

    let mut prepared = normalize_line_endings(text);
    if remove_fillers {
        prepared = ellipsis_regex().replace_all(&prepared, " ").into_owned();
        prepared = remove_hesitations(&prepared);
    }
    if remove_repetitions {
        prepared = remove_obvious_stutters(&prepared);
    }

    normalize(&prepared)
}

/// Applies final local cleanup after model correction.
pub fn clean_final(text: &str, remove_fillers: bool, remove_repetitions: bool) -> String {
    if text.trim().is_empty() {
        return String::new();
    }

    let mut cleaned = model_wrapper_regex()
        .replace_all(&normalize_line_endings(text), " ")
        .into_owned();
    cleaned = code_fence_regex().replace_all(&cleaned, " ").into_owned();

    if remove_fillers {
        cleaned = ellipsis_regex().replace_all(&cleaned, " ").into_owned();
        cleaned = remove_hesitations(&cleaned);
    }
    if remove_repetitions {
        cleaned = remove_obvious_stutters(&cleaned);
    }

    cleaned = remove_repeated_punctuation(&cleaned);
    cleaned = space_before_punctuation_regex()
        .replace_all(&cleaned, "$1")
        .into_owned();

    normalize(&cleaned)
        .trim_matches(|ch| matches!(ch, ' ' | '\t' | ',' | ';' | ':'))
        .to_owned()
}

/// Accepts a model response only if it looks like a copy-edit of the source.
pub fn try_accept_model_correction(
    original: &str,
    candidate: &str,
    remove_fillers: bool,
    remove_repetitions: bool,
) -> Option<String> {
    if candidate.trim().is_empty() {
        return None;
    }
    let trimmed = candidate.trim();
    if reasoning_or_structured_reply_regex().is_match(trimmed) {
        return None;
    }

    let cleaned = clean_final(trimmed, remove_fillers, remove_repetitions);
    if cleaned.trim().is_empty() {
        return None;
    }

    let original_trimmed = original.trim();
    if assistant_reply_prefix_regex().is_match(&cleaned)
        && !assistant_reply_prefix_regex().is_match(original_trimmed)
    {
        return None;
    }
    if assistant_reply_marker_regex().is_match(&cleaned)
        && !assistant_reply_marker_regex().is_match(original_trimmed)
    {
        return None;
    }

    let maximum_length = 1_200usize.max(utf16_length(original).saturating_mul(4));
    (utf16_length(&cleaned) <= maximum_length).then_some(cleaned)
}

fn expand_snippet(text: &str, trigger: &str, expansion: &str) -> String {
    let trigger: String = trigger.chars().map(simple_lowercase).collect();
    let mut lowercase = String::with_capacity(text.len());
    let mut original_offsets = Vec::with_capacity(text.len() + 1);
    for (offset, ch) in text.char_indices() {
        let lower = simple_lowercase(ch);
        lowercase.push(lower);
        // Case conversion can change the UTF-8 width (e.g. K → k).
        original_offsets.extend(std::iter::repeat_n(offset, lower.len_utf8()));
    }
    original_offsets.push(text.len());

    let mut output = String::with_capacity(text.len());
    let mut copied_until = 0;
    let mut search = 0;
    while let Some(relative_start) = lowercase[search..].find(&trigger) {
        let match_start = search + relative_start;
        let match_end = match_start + trigger.len();
        let start = original_offsets[match_start];
        let end = original_offsets[match_end];
        if text[..start].chars().next_back().is_some_and(is_letter)
            || text[end..].chars().next().is_some_and(is_letter)
        {
            search = next_char_boundary(&lowercase, match_start);
            continue;
        }

        output.push_str(&text[copied_until..start]);
        output.push_str(expansion);
        copied_until = end;
        search = match_end;
    }

    output.push_str(&text[copied_until..]);
    output
}

/// Expands literal snippets in stable descending trigger-length order.
pub fn expand_snippets(text: &str, snippets: &[(String, String)]) -> String {
    if text.trim().is_empty() || snippets.is_empty() {
        return text.to_owned();
    }

    let mut ordered: Vec<_> = snippets
        .iter()
        .filter(|(trigger, expansion)| !trigger.trim().is_empty() && !expansion.trim().is_empty())
        .collect();
    ordered.sort_by_cached_key(|(trigger, _)| std::cmp::Reverse(utf16_length(trigger)));

    let mut expanded = text.to_owned();
    for (trigger, expansion) in ordered {
        expanded = expand_snippet(&expanded, trigger.trim(), expansion.trim());
    }

    normalize(&expanded)
}

#[cfg(test)]
mod tests {
    use super::{
        clean_asr_segment_text, expand_snippets, needs_audio_energy_confirmation,
        prepare_for_correction, try_accept_model_correction,
    };

    #[test]
    fn removes_trailing_prompt_leak_and_confirms_silence_prone_closings() {
        assert_eq!(
            clean_asr_segment_text(
                Some("Dije hola. Gracias por ver este vídeo."),
                None,
                None,
                None,
                None,
            ),
            "Dije hola."
        );
        assert_eq!(
            clean_asr_segment_text(Some("Gracias"), Some(0.20), None, None, None),
            ""
        );
        assert!(needs_audio_energy_confirmation(
            Some("Muchas gracias"),
            None,
            None
        ));
    }

    #[test]
    fn removes_fillers_and_repeated_words_while_preserving_blank_paragraphs() {
        assert_eq!(
            prepare_for_correction("Eh hola hola...\r\n\nmañana", true, true),
            "hola\n\nmañana"
        );
    }

    #[test]
    fn expands_snippets_stably_and_only_at_letter_boundaries() {
        let snippets = vec![
            ("a".to_owned(), "b".to_owned()),
            ("b".to_owned(), "c".to_owned()),
        ];
        assert_eq!(expand_snippets("casa a!", &snippets), "casa c!");
        let snippets = vec![
            ("k".to_owned(), "kelvin".to_owned()),
            ("σ".to_owned(), "sigma".to_owned()),
            ("𐐀".to_owned(), "deseret".to_owned()),
        ];
        assert_eq!(
            expand_snippets("K Σ ς 𐐀 𐐨", &snippets),
            "kelvin sigma ς deseret 𐐨"
        );
    }

    #[test]
    fn candidate_length_uses_utf16_code_units() {
        let candidate = "😀".repeat(601);
        assert!(try_accept_model_correction("", &candidate, false, false).is_none());
    }
}
