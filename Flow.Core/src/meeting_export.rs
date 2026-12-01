use std::fmt::Write as _;

use serde::Deserialize;

const NEWLINE: &str = "\r\n";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub speaker: String,
    pub start_ms: i64,
    pub text: String,
}

#[derive(Deserialize)]
pub struct MarkdownMeeting {
    pub title: String,
    pub date: String,
    pub id: String,
    pub summary: Option<String>,
    pub transcript: Option<String>,
    pub participants: Vec<String>,
    pub agreements: Vec<String>,
    pub tasks: Vec<String>,
    pub segments: Vec<Segment>,
}

pub fn markdown(mut meeting: MarkdownMeeting) -> String {
    let participants = if meeting.participants.is_empty() {
        "—".to_owned()
    } else {
        meeting.participants.join(", ")
    };
    let mut lines = vec![
        format!("# {}", meeting.title),
        String::new(),
        format!("Fecha: {} UTC", meeting.date),
        format!("Flow meeting ID: `{}`", meeting.id),
        String::new(),
        "## Resumen".to_owned(),
        String::new(),
        meeting.summary.unwrap_or_else(|| "—".to_owned()),
        String::new(),
        "## Participantes".to_owned(),
        String::new(),
        participants,
        String::new(),
        "## Acuerdos".to_owned(),
        String::new(),
    ];
    append_items(&mut lines, "- ", meeting.agreements);
    lines.extend(["".to_owned(), "## Tareas".to_owned(), "".to_owned()]);
    append_items(&mut lines, "- [ ] ", meeting.tasks);
    lines.extend(["".to_owned(), "## Transcripción".to_owned(), "".to_owned()]);

    if meeting.segments.is_empty() {
        lines.push(meeting.transcript.unwrap_or_else(|| "—".to_owned()));
    } else {
        meeting.segments.sort_by_key(|segment| segment.start_ms);
        lines.extend(meeting.segments.into_iter().map(|segment| {
            format!(
                "- **[{}] {}:** {}",
                timestamp(segment.start_ms),
                segment.speaker,
                segment.text
            )
        }));
    }

    let mut result = lines.join(NEWLINE);
    result.push_str(NEWLINE);
    result
}

pub fn text(transcript: Option<String>, mut segments: Vec<Segment>) -> String {
    if segments.is_empty() {
        return transcript.unwrap_or_default();
    }
    segments.sort_by_key(|segment| segment.start_ms);
    let mut result = String::new();
    for (index, segment) in segments.into_iter().enumerate() {
        if index != 0 {
            result.push_str(NEWLINE);
            result.push_str(NEWLINE);
        }
        let _ = write!(
            result,
            "[{}] {}: {}",
            timestamp(segment.start_ms),
            segment.speaker,
            segment.text
        );
    }
    result
}

pub fn safe_windows_name(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return "reunion".to_owned();
    }
    trimmed
        .chars()
        .map(|ch| {
            if ch < ' ' || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                ch
            }
        })
        .collect()
}

fn timestamp(milliseconds: i64) -> String {
    let seconds = (milliseconds / 1000).max(0);
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn append_items(lines: &mut Vec<String>, prefix: &str, items: Vec<String>) {
    if items.is_empty() {
        lines.push(format!("{prefix}—"));
    } else {
        lines.extend(items.into_iter().map(|item| format!("{prefix}{item}")));
    }
}
