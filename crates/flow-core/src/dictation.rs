//! Shared deterministic text processing, ported from Flow.Windows.
use fancy_regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

mod fidelity;
mod coverage;
#[cfg(test)]
mod fidelity_tests;

static ELLIPSIS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:\.{3,}|…+)"#).expect("Ellipsis regex"));
static HESITATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(?<!\p{L})(?:eh+|em+|mm+|mmm+|hmm+|eee+)(?!\p{L})"#).expect("Hesitation regex"));
static REPEATED_PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"([,;:])\s*\1+"#).expect("RepeatedPunctuation regex"));
static SPACE_BEFORE_PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\s+([,.;:!?])"#).expect("SpaceBeforePunctuation regex"));
static MANY_SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[ \t]{2,}"#).expect("ManySpaces regex"));
static MANY_LINE_BREAKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\n{3,}"#).expect("ManyLineBreaks regex"));
static ADJACENT_REPEATED_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\b(?P<word>\p{L}+)[ \t]+\k<word>\b"#).expect("AdjacentRepeatedWord regex"));
static ADJACENT_RESTART: LazyLock<regex::Regex> = LazyLock::new(|| {
    let pairs = ["no sé", "creo que", "lo que quiero", "a ver", "es que"]
        .map(|phrase| {
            let phrase = phrase.replace(' ', r"[ \t]+");
            format!(r"({phrase})(?:[ \t]+|,[ \t]*){phrase}")
        })
        .join("|");
    regex::Regex::new(&format!(r"(?i)\b(?:{pairs})\b")).expect("Repeated dictation restart")
});
static MODEL_WRAPPER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)^\s*(?:```(?:text|plaintext)?\s*)?(?:texto final|respuesta)\s*:\s*|\s*```\s*$"#).expect("ModelWrapper regex"));
static ASSISTANT_REPLY_PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)^\s*(?:aquí tienes(?: la corrección| el texto)?|te dejo(?: la corrección| el texto)?|he corregido|(?:texto|resultado) (?:corregido|editado|final)\s*(?:es|:)|la (?:transcripción|corrección)(?: final| corregida)?\s*(?:es|:)|este es el texto(?: final| corregido)?\s*(?:es|:)|(?:por supuesto|claro)[,!:.]\s*(?:aquí|te|la (?:transcripción|corrección)|el texto)|lo siento[,!:]|como (?:ia|modelo)|espero que)\b"#).expect("AssistantReplyPrefix regex"));
static ASSISTANT_REPLY_MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?im)^\s*(?:aquí tienes(?: la corrección| el texto)?|te dejo(?: la corrección| el texto)?|he corregido|(?:texto|resultado) (?:corregido|editado|final)\s*(?:es|:)|la (?:transcripción|corrección)(?: final| corregida)?\s*(?:es|:)|este es el texto(?: final| corregido)?\s*(?:es|:)|nota\s*:|explicación\s*:|si quieres que|espero que)"#).expect("AssistantReplyMarker regex"));
static REASONING_OR_STRUCTURED_REPLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)^\s*(?:analysis|reasoning|thoughts?)\s*:|^\s*<(?:analysis|reasoning|final|answer)\b|^\s*[\{\[]"#).expect("ReasoningOrStructuredReply regex"));
static CODE_FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)```(?:text|plaintext)?"#).expect("CodeFence regex"));
static BRACKETED_STAGE_NOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*(?:\[[^\]]+\]|\([^)]+\)|\*[^*]+\*|♪[^♪]*♪|[.…,;:!?¡¿\-—\s]+)\s*$"#).expect("BracketedStageNote regex"));
static EMBEDDED_ASR_ARTIFACT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?im)(?:^|(?<=[\s.!?]))(?:dictado breve en español de españa\.?|transcribe literalmente las palabras pronunciadas\.?|gracias por ver (?:el|este|mi) v[íi]deo\.?|subt[íi]tulos (?:realizados )?por[^.\n]*\.?)\s*$"#).expect("EmbeddedAsrArtifact regex"));
const ALWAYS_HALLUCINATED_KEYS: &[&str] = &["transcribe literalmente las palabras pronunciadas", "dictado breve en espanol de espana", "dictado breve en espanol de espana transcribe literalmente las palabras pronunciadas", "gracias por ver el video", "gracias por ver este video", "gracias por ver mi video", "gracias por ver el proximo video", "gracias por vernos", "gracias por mirar", "gracias por ver", "suscribete al canal", "suscribete", "no olvides suscribirte", "dale a like", "dale like y suscribete", "dale me gusta y suscribete", "fin de la transcripcion", "amara org", "subtitulos realizados por la comunidad de amara org", "thank you for watching", "thanks for watching", "please subscribe"];
const HALLUCINATED_PREFIXES: &[&str] = &["subtitulos realizados por", "subtitulos por", "subtitulado por", "traducido por", "subtitles by", "subtitled by"];
const SILENCE_PRONE_CLOSING_KEYS: &[&str] = &["gracias", "muchas gracias", "de nada", "hasta la proxima", "nos vemos en el proximo video", "thank you", "thanks"];

#[derive(Clone, Debug)]
pub struct CorrectionOptions {
    pub remove_fillers: bool,
    pub remove_repetitions: bool,
    pub resolve_self_corrections: bool,
    pub format_text: bool,
}
impl Default for CorrectionOptions {
    fn default() -> Self {
        Self { remove_fillers: true, remove_repetitions: true, resolve_self_corrections: true, format_text: true }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AsrConfidence {
    pub no_speech_probability: Option<f64>,
    pub avg_log_prob: Option<f64>,
    pub compression_ratio: Option<f64>,
    pub token_probability: Option<f64>,
}

fn matches(re: &Regex, text: &str) -> bool {
    re.is_match(text).unwrap_or(false)
}
fn normalize(text: &str) -> String {
    let spaces = MANY_SPACES.replace_all(text, " ");
    let lines = spaces.split('\n').map(str::trim).collect::<Vec<_>>().join("\n");
    MANY_LINE_BREAKS.replace_all(&lines, "\n\n").trim().to_owned()
}
fn line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
fn stutters(mut text: String) -> String {
    for _ in 0..3 {
        let restarts = ADJACENT_RESTART.replace_all(&text, |matched: &regex::Captures<'_>| {
            matched.iter().skip(1).flatten().next().expect("Matched restart").as_str().to_owned()
        });
        let next = ADJACENT_REPEATED_WORD.replace_all(&restarts, |matched: &fancy_regex::Captures<'_>| {
            if fidelity::meaningful_repetition(&matched["word"]) {
                matched[0].to_owned()
            } else {
                matched["word"].to_owned()
            }
        }).into_owned();
        if next == text { break; }
        text = next;
    }
    text
}
fn cleanup_fillers(text: &str, options: &CorrectionOptions) -> String {
    if options.remove_fillers {
        return fidelity::outside_literals(text, |text| {
            let text = ELLIPSIS.replace_all(text, " ");
            HESITATION.replace_all(&text, " ").into_owned()
        });
    }
    text.to_owned()
}
/// Produces the source for model correction and the local fallback if it is rejected.
pub fn prepare_for_correction(text: &str, options: &CorrectionOptions) -> String {
    let text = cleanup_fillers(&line_endings(text), options);
    let text = if options.remove_repetitions {
        fidelity::outside_literals(&text, |text| stutters(text.to_owned()))
    } else {
        text
    };
    let text = if options.resolve_self_corrections {
        fidelity::resolve_repairs(&text)
    } else {
        text
    };
    normalize(&text)
}
pub fn clean_final(text: &str, options: &CorrectionOptions) -> String {
    let text = line_endings(text);
    let text = MODEL_WRAPPER.replace_all(&text, " ");
    let text = CODE_FENCE.replace_all(&text, " ");
    let text = cleanup_fillers(&text, options);
    let text = fidelity::outside_literals(&text, |text| {
        let text = if options.remove_repetitions { stutters(text.to_owned()) } else { text.to_owned() };
        let text = REPEATED_PUNCTUATION.replace_all(&text, "$1");
        SPACE_BEFORE_PUNCTUATION.replace_all(&text, "$1").into_owned()
    });
    normalize(&text).trim_matches([' ', '\t', ',', ';', ':']).to_owned()
}
/// Finish a prose dictation when neither the recognizer nor the editor added
/// a closing mark. Leave short fragments, lists and trailing literals alone.
pub fn finish_prose(text: &str, options: &CorrectionOptions) -> String {
    let text = text.trim();
    let Some(last) = text.split_whitespace().next_back() else { return String::new() };
    if !options.format_text
        || text.contains('\n')
        || text.starts_with(['-', '*', '+', '•'])
        || !last.chars().all(char::is_alphabetic)
        || text.split_whitespace().filter(|word| word.chars().any(char::is_alphabetic)).take(4).count() < 4
    {
        return text.to_owned();
    }

    let mark = match text.chars().rev().find(|&c| matches!(c, '¿' | '¡' | '?' | '!')) {
        Some('¿') => '?',
        Some('¡') => '!',
        _ => '.',
    };
    format!("{text}{mark}")
}
pub fn try_accept_model_correction(original: &str, candidate: &str, options: &CorrectionOptions) -> Option<String> {
    let candidate = candidate.trim();
    if candidate.is_empty() || matches(&REASONING_OR_STRUCTURED_REPLY, candidate) { return None; }
    let cleaned = clean_final(candidate, options);
    if cleaned.is_empty() { return None; }
    for re in [&*ASSISTANT_REPLY_PREFIX, &*ASSISTANT_REPLY_MARKER] {
        if matches(re, &cleaned) && !matches(re, original.trim()) { return None; }
    }
    let max = 1200usize.max(original.encode_utf16().count().saturating_mul(4));
    if cleaned.encode_utf16().count() > max { return None; }
    let reference = prepare_for_correction(original, options);
    (fidelity::preserves_facts(&reference, &cleaned, options.format_text)
        && coverage::preserves_coverage(&reference, &cleaned)).then_some(cleaned)
}

#[cfg(test)]
mod prose_tests {
    use super::*;

    #[test]
    fn repeated_restart_does_not_make_an_edited_sentence_fail_the_fact_check() {
        let raw = "no sé No sé si puedes mirarlo y mejorar la puntuación";
        let candidate = "No sé si puedes mirarlo y mejorar la puntuación.";
        assert_eq!(try_accept_model_correction(raw, candidate, &CorrectionOptions::default()).as_deref(), Some(candidate));
        let distinct = "No sé si se puede y no quiero perder la reserva.";
        assert_eq!(prepare_for_correction(distinct, &CorrectionOptions::default()), distinct);
    }

    #[test]
    fn adds_a_sentence_end_without_touching_short_commands_or_literals() {
        let options = CorrectionOptions::default();
        assert_eq!(finish_prose("Esto lo he dictado entero", &options), "Esto lo he dictado entero.");
        assert_eq!(finish_prose("¿Puedes revisar esto mañana", &options), "¿Puedes revisar esto mañana?");
        for text in ["¿Puedes revisarlo mañana?", "hola", "- Actualizar mañana el informe", "pasa el enlace https://example.test", "Pon la clave AB-319", "uno\ndos\ntres"] {
            assert_eq!(finish_prose(text, &options), text);
        }
        let disabled = CorrectionOptions { format_text: false, ..options };
        assert_eq!(finish_prose("Esto lo he dictado entero", &disabled), "Esto lo he dictado entero");
    }
}
pub fn expand_snippets(text: &str, snippets: &[(&str, &str)]) -> String {
    if text.trim().is_empty() || snippets.is_empty() { return text.to_owned(); }
    let mut valid = snippets.iter().filter(|(trigger, expansion)| !trigger.trim().is_empty() && !expansion.trim().is_empty()).collect::<Vec<_>>();
    valid.sort_by_key(|(trigger, _)| std::cmp::Reverse(trigger.encode_utf16().count()));
    let mut expanded = text.to_owned();
    for (trigger, expansion) in valid {
        let re = Regex::new(&format!(r"(?i)(?<!\p{{L}}){}(?!\p{{L}})", regex::escape(trigger.trim()))).expect("escaped trigger");
        expanded = re.replace_all(&expanded, fancy_regex::NoExpand(expansion.trim())).into_owned();
    }
    normalize(&expanded)
}
fn hallucination_key(text: &str) -> String {
    let mut key = String::new();
    let mut pending = false;
    for ch in text.nfkd().filter(|&ch| !is_combining_mark(ch)) {
        if ch.is_alphanumeric() {
            if pending && !key.is_empty() { key.push(' '); }
            key.extend(ch.to_lowercase());
            pending = false;
        } else if !key.is_empty() { pending = true; }
    }
    key
}
pub fn clean_asr_segment_text(raw: &str, confidence: AsrConfidence) -> String {
    let mut text = raw.trim().to_owned();
    if text.is_empty() || matches(&BRACKETED_STAGE_NOTE, &text) { return String::new(); }
    let AsrConfidence { no_speech_probability: ns, avg_log_prob: log, compression_ratio: ratio, token_probability: token } = confidence;
    if ns.is_some_and(|x| x >= 0.60) || (ns.is_some_and(|x| x >= 0.40) && log.is_some_and(|x| x < -0.80)) || log.is_some_and(|x| x < -1.25) || ratio.is_some_and(|x| x >= 2.40) { return String::new(); }
    for _ in 0..3 {
        let next = EMBEDDED_ASR_ARTIFACT.replace_all(&text, "").trim().to_owned();
        if next == text { break; }
        text = next;
    }
    let key = hallucination_key(&text);
    if key.is_empty() || ALWAYS_HALLUCINATED_KEYS.contains(&key.as_str()) || HALLUCINATED_PREFIXES.iter().any(|prefix| key.starts_with(*prefix)) { return String::new(); }
    if SILENCE_PRONE_CLOSING_KEYS.contains(&key.as_str()) && (ns.is_some_and(|x| x >= 0.20) || log.is_some_and(|x| x < -0.45) || token.is_some_and(|x| x > 0.0 && x < 0.60)) { return String::new(); }
    text
}
pub fn remove_asr_artifacts(text: &str) -> String {
    clean_asr_segment_text(text, AsrConfidence::default())
}
pub fn needs_audio_energy_confirmation(text: &str, confidence: AsrConfidence) -> bool {
    confidence.no_speech_probability.is_some_and(|x| x >= 0.25)
        || confidence.avg_log_prob.is_some_and(|x| x < -0.55)
        || SILENCE_PRONE_CLOSING_KEYS.contains(&hallucination_key(text).as_str())
}
