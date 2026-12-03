use fancy_regex::{Captures, Regex as CorrectionRegex};
use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

const SMALL: &[&str] = &[
    "cero",
    "uno",
    "dos",
    "tres",
    "cuatro",
    "cinco",
    "seis",
    "siete",
    "ocho",
    "nueve",
    "diez",
    "once",
    "doce",
    "trece",
    "catorce",
    "quince",
    "dieciséis",
    "diecisiete",
    "dieciocho",
    "diecinueve",
    "veinte",
    "veintiuno",
    "veintidós",
    "veintitrés",
    "veinticuatro",
    "veinticinco",
    "veintiséis",
    "veintisiete",
    "veintiocho",
    "veintinueve",
];
const TENS: &[&str] = &[
    "treinta",
    "cuarenta",
    "cincuenta",
    "sesenta",
    "setenta",
    "ochenta",
    "noventa",
];
const SCALE: &str = "ciento|doscient[oa]s|trescient[oa]s|cuatrocient[oa]s|quinient[oa]s|seiscient[oa]s|setecient[oa]s|ochocient[oa]s|novecient[oa]s|mil|millón|millones";

static NUMBER_WORD: LazyLock<String> = LazyLock::new(|| {
    format!(
        r"(?:{})(?:[\x20\t]+y[\x20\t]+(?:{}))?|{}|cien",
        TENS.join("|"),
        SMALL[1..10].join("|"),
        SMALL.join("|")
    )
});
const FIGURE: &str = r"[+\-−]?[0-9]+(?:[.,:/\-][0-9]+)*(?:[eE][+\-]?[0-9]+)?";
const CLOCK: &str = r"(?:[01]?[0-9]|2[0-3])(?::[0-5][0-9])?";
const CLOCK_SUFFIX: &str = r"(?:[\x20\t]+(?:y[\x20\t]+(?:media|cuarto)|menos[\x20\t]+cuarto))?";
const TIME_QUALIFIER: &str =
    r"de[\x20\t]+la[\x20\t]+(?:mañana|tarde|noche|madrugada)|[ap]\.[\x20\t]*m\.";

// Order matters: the URL, address or whole identifier takes precedence over its digits.
const LITERAL: &str = r#"
    \b(?:https?://|www\.)[^\s<>"«»“”]+
    | [\p{L}0-9._%+\-]+@(?:[\p{L}0-9\-]+\.)+\p{L}{2,}\b
    | \b(?:\p{L}[\p{L}0-9._/\-]*[0-9]|[0-9]+[._/\-]?\p{L})
        [\p{L}0-9]*(?:[._/\-][\p{L}0-9]+)*\b
"#;
static LITERALS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?ix){LITERAL}")).expect("dictation literals"));
const QUOTED: &str = r#""[^"\r\n]*"|«[^»\r\n]*»|“[^”\r\n]*”|'[^'\r\n]*'|`[^`\r\n]*`"#;
static CORRECTION_BOUNDARIES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?ix)(?:{LITERAL}|{QUOTED})")).expect("dictation literal boundaries")
});

// A single unpunctuated “no” can be the start of a literal negation. Require
// an explicit repair cue, double “no”, or a clearly parenthetical “, no,”.
const REPAIR_CUE: &str = r"
    (?:[\x20\t]*,[\x20\t]*no[\x20\t]*,[\x20\t]*
    | [\x20\t,]+no[\x20\t,]+(?:no|perdona|perdón|digo|quería[\x20\t]+decir)[\x20\t,]+)
";
const REPAIR_END: &str = r"(?!\w|[.,:/\-][0-9])(?![\x20\t,]+(?:sí|no|tampoco|también|ni|sino)\b)";
static CLOCK_REPAIR: LazyLock<CorrectionRegex> = LazyLock::new(|| {
    let time = format!(
        r"a[\x20\t]+las?[\x20\t]+(?:{CLOCK}|una|{}){CLOCK_SUFFIX}(?:[\x20\t]+(?:{TIME_QUALIFIER}))?",
        SMALL[1..24].join("|")
    );
    CorrectionRegex::new(&format!(
        r"(?ix)\b{time}{REPAIR_CUE}(?P<replacement>{time}){REPAIR_END}
          (?![\x20\t]+(?:y[\x20\t]+(?:media|cuarto)\b|menos[\x20\t]+cuarto\b|{TIME_QUALIFIER}))"
    ))
    .expect("clock repair")
});
static QUANTITY_REPAIR: LazyLock<CorrectionRegex> = LazyLock::new(|| {
    let number = format!(
        r"(?:{NUMBER_WORD}|un|una|{FIGURE})",
        NUMBER_WORD = *NUMBER_WORD
    );
    CorrectionRegex::new(&format!(
        r"(?ix)(?<![\w.,:/+−\-]){number}[\x20\t]+(?P<unit>\p{{L}}{{2,}})
           {REPAIR_CUE}
           (?P<replacement>{number}[\x20\t]+\k<unit>){REPAIR_END}"
    ))
    .expect("quantity repair")
});

// Punctuation at the outside of an address belongs to the surrounding prose.
fn literal_end(value: &str) -> &str {
    value.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}'])
}

fn transform_between(text: &str, protected: &Regex, transform: impl Fn(&str) -> String) -> String {
    let mut matches = protected.find_iter(text).peekable();
    if matches.peek().is_none() {
        return transform(text);
    }
    let mut result = String::with_capacity(text.len());
    let mut end = 0;
    for matched in matches {
        let literal = literal_end(matched.as_str());
        let start = matched.start();
        result.push_str(&transform(&text[end..start]));
        result.push_str(literal);
        end = start + literal.len();
    }
    result.push_str(&transform(&text[end..]));
    result
}

pub(super) fn outside_literals(text: &str, transform: impl Fn(&str) -> String) -> String {
    transform_between(text, &LITERALS, transform)
}

fn replacement(captures: &Captures<'_>) -> String {
    let value = &captures["replacement"];
    if captures[0].starts_with(char::is_uppercase) {
        if let Some(first) = value.chars().next() {
            return format!("{}{}", first.to_uppercase(), &value[first.len_utf8()..]);
        }
    }
    value.to_owned()
}

pub(super) fn resolve_repairs(text: &str) -> String {
    transform_between(text, &CORRECTION_BOUNDARIES, |text| {
        let mut current = Cow::Borrowed(text);
        loop {
            let clock = CLOCK_REPAIR.replace_all(&current, replacement);
            let quantity = QUANTITY_REPAIR.replace_all(&clock, replacement);
            if quantity.len() == current.len() {
                return current.into_owned();
            }
            current = Cow::Owned(quantity.into_owned());
        }
    })
}

static FACT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?ix)(?P<literal>{LITERAL})
        | \b(?:a[\x20\t]+las?|son[\x20\t]+las|es[\x20\t]+la|desde[\x20\t]+las|hasta[\x20\t]+las)[\x20\t]+
          (?P<hour>{FIGURE}|una\b|(?:{number})\b)(?P<minutes>{CLOCK_SUFFIX})
          (?:[\x20\t]+(?P<qualification>{TIME_QUALIFIER}))?
        | (?P<figure>{FIGURE})
        | \b(?P<number>{number})\b
        | \b(?P<word>{SCALE}|no|ni|nunca|jamás|tampoco|sin|mediodía|medianoche)\b
        | (?P<currency>€|\$|£|\b(?:euros?|dólares?|libras?[\x20\t]+esterlinas?)\b)
        | (?P<percent>%|\bpor[\x20\t]+ciento\b)",
        number = *NUMBER_WORD,
    ))
    .expect("protected dictation facts")
});

#[derive(Debug, PartialEq, Eq)]
enum Fact<'a> {
    Literal(&'a str),
    Number(String),
    Clock(u8, u8, String),
    Word(String),
    Currency(String),
    Percent,
}

fn cardinal(text: &str) -> Option<u8> {
    let mut words = text.split_whitespace();
    let first = words.next()?;
    if first == "cien" {
        return Some(100);
    }
    if let Some(value) = SMALL.iter().position(|&word| word == first) {
        return Some(value as u8);
    }
    let tens = TENS.iter().position(|&word| word == first)? as u8 * 10 + 30;
    let units = words
        .nth(1)
        .and_then(|word| SMALL.iter().position(|&unit| unit == word));
    Some(tens + units.unwrap_or(0) as u8)
}

pub(super) fn meaningful_repetition(word: &str) -> bool {
    let word = word.to_lowercase();
    cardinal(&word).is_some()
        || matches!(
            word.as_str(),
            "un" | "una" | "no" | "ni" | "nunca" | "jamás" | "tampoco" | "sin"
        )
}

fn clock_from_digits(value: &str) -> Option<(u8, u8)> {
    let (hour, minute) = value.split_once(':')?;
    if hour.len() > 2 || minute.len() != 2 {
        return None;
    }
    let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
    (hour < 24 && minute < 60).then_some((hour, minute))
}

fn clock(hour: &str, minutes: &str) -> Option<(u8, u8)> {
    let (mut hour, mut minute) = if let Some(clock) = clock_from_digits(hour) {
        clock
    } else {
        let lower = hour.to_lowercase();
        let hour = if lower == "una" {
            1
        } else {
            lower.parse().ok().or_else(|| cardinal(&lower))?
        };
        (hour, 0)
    };
    if hour >= 24 {
        return None;
    }
    match minutes
        .split_whitespace()
        .last()
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("media") => minute = 30,
        Some("cuarto") if minutes.trim_start().to_lowercase().starts_with("menos") => {
            hour = (hour + 23) % 24;
            minute = 45;
        }
        Some("cuarto") => minute = 15,
        _ => {}
    }
    Some((hour, minute))
}

fn figure(value: &str) -> Fact<'_> {
    if let Some((hour, minute)) = clock_from_digits(value) {
        return Fact::Clock(hour, minute, String::new());
    }
    let mut value = value.replace('−', "-");
    // Both decimal marks are used in Spanish. Leave a single three-digit
    // suffix and multi-separator formats intact as they can denote grouping.
    if let Some((whole, fraction)) = value.split_once(',') {
        if whole
            .trim_start_matches(['+', '-'])
            .bytes()
            .all(|b| b.is_ascii_digit())
            && fraction.bytes().all(|b| b.is_ascii_digit())
            && fraction.len() != 3
        {
            value = format!("{whole}.{fraction}");
        }
    }
    Fact::Number(value)
}

fn facts(text: &str) -> impl Iterator<Item = Fact<'_>> {
    FACT.captures_iter(text).map(|capture| {
        let get = |name| capture.name(name).map(|m| m.as_str());
        if let Some(value) = get("literal") {
            Fact::Literal(literal_end(value))
        } else if let Some(hour) = get("hour") {
            if let Some((hour, minute)) = clock(hour, get("minutes").unwrap_or("")) {
                let qualifier = get("qualification")
                    .unwrap_or("")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join("")
                    .to_lowercase();
                Fact::Clock(hour, minute, qualifier)
            } else if let Some(value) = cardinal(&hour.to_lowercase()) {
                Fact::Number(value.to_string())
            } else {
                figure(hour)
            }
        } else if let Some(value) = get("figure") {
            figure(value)
        } else if let Some(value) = get("number") {
            let value = value.to_lowercase();
            match cardinal(&value) {
                Some(number) => Fact::Number(number.to_string()),
                None => Fact::Word(value),
            }
        } else if let Some(word) = get("word") {
            Fact::Word(word.to_lowercase())
        } else if let Some(currency) = get("currency") {
            let currency = currency.to_lowercase();
            let normalized = match currency.as_str() {
                "euro" | "euros" | "€" => "€".to_owned(),
                "libra esterlina" | "libras esterlinas" | "£" => "£".to_owned(),
                _ => currency,
            };
            Fact::Currency(normalized)
        } else {
            Fact::Percent
        }
    })
}

static LIST_MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[\x20\t]*([0-9]+)[.)][\x20\t]+").expect("dictation list marker")
});

pub(super) fn preserves_facts(original: &str, candidate: &str, allow_format: bool) -> bool {
    if facts(original).eq(facts(candidate)) {
        return true;
    }
    // In a newly formatted list, consecutive indices are structural markers.
    if !allow_format || LIST_MARKER.is_match(original) {
        return false;
    }
    let mut count = 0;
    for marker in LIST_MARKER.captures_iter(candidate) {
        count += 1;
        if marker[1].parse::<usize>() != Ok(count) {
            return false;
        }
    }
    if count < 2 {
        return false;
    }
    let without_markers = LIST_MARKER.replace_all(candidate, "");
    facts(original).eq(facts(&without_markers))
}
