use std::{panic::catch_unwind, ptr, slice};

use serde::{Deserialize, Serialize};

use crate::{dictation_text, meeting_export, profile, transcript};

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Request {
    CleanAsrSegmentText {
        text: Option<String>,
        no_speech_probability: Option<f64>,
        avg_log_prob: Option<f64>,
        compression_ratio: Option<f64>,
        token_probability: Option<f64>,
    },
    NeedsAudioEnergyConfirmation {
        text: Option<String>,
        no_speech_probability: Option<f64>,
        avg_log_prob: Option<f64>,
    },
    PrepareForCorrection {
        text: String,
        remove_fillers: bool,
        remove_repetitions: bool,
    },
    CleanFinal {
        text: String,
        remove_fillers: bool,
        remove_repetitions: bool,
    },
    TryAcceptModelCorrection {
        original: String,
        candidate: String,
        remove_fillers: bool,
        remove_repetitions: bool,
    },
    ExpandSnippets {
        text: String,
        snippets: Vec<(String, String)>,
    },
    NormalizeStyle {
        style: Option<String>,
    },
    StyleDisplayName {
        style: Option<String>,
    },
    StyleInstruction {
        style: Option<String>,
    },
    DefaultForCategory {
        category: String,
    },
    CategoryLabel {
        category: String,
    },
    ApplicationCategory {
        app_name: Option<String>,
    },
    DetectTarget {
        process_name: Option<String>,
        window_title: Option<String>,
    },
    ContextualStyleInstruction {
        context: CorrectionContext,
    },
    BuildSystemPrompt {
        context: CorrectionContext,
    },
    BuildUserPrompt {
        transcript: String,
    },
    ExportMeetingMarkdown {
        meeting: meeting_export::MarkdownMeeting,
    },
    ExportMeetingText {
        transcript: Option<String>,
        segments: Vec<meeting_export::Segment>,
    },
    SafeWindowsName {
        value: String,
    },
    MergeTranscriptChunks {
        existing: String,
        incoming: String,
    },
    CombineCommittedAndTail {
        committed: String,
        tail: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CorrectionContext {
    target_app_name: Option<String>,
    options: CorrectionOptions,
    styles: Option<CorrectionStyles>,
    dictionary: Vec<(String, Option<String>)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CorrectionOptions {
    remove_fillers: bool,
    remove_repetitions: bool,
    resolve_self_corrections: bool,
    format_text: bool,
    tone: String,
}

impl CorrectionOptions {
    fn borrowed(&self) -> profile::CorrectionOptions<'_> {
        profile::CorrectionOptions {
            remove_fillers: self.remove_fillers,
            remove_repetitions: self.remove_repetitions,
            resolve_self_corrections: self.resolve_self_corrections,
            format_text: self.format_text,
            tone: &self.tone,
        }
    }
}

#[derive(Deserialize)]
struct CorrectionStyles {
    work: String,
    email: String,
    code: String,
    personal: String,
}

impl CorrectionStyles {
    fn borrowed(&self) -> profile::CorrectionStyles<'_> {
        profile::CorrectionStyles {
            work: &self.work,
            email: &self.email,
            code: &self.code,
            personal: &self.personal,
        }
    }
}

impl CorrectionContext {
    fn style_instruction(&self) -> String {
        let styles = self.styles.as_ref().map(CorrectionStyles::borrowed);
        profile::contextual_style_instruction(
            self.target_app_name.as_deref(),
            &self.options.borrowed(),
            styles.as_ref(),
        )
    }

    fn system_prompt(&self) -> String {
        let styles = self.styles.as_ref().map(CorrectionStyles::borrowed);
        profile::build_system_prompt(
            self.target_app_name.as_deref(),
            &self.options.borrowed(),
            styles.as_ref(),
            &self.dictionary,
        )
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum Response {
    Text(String),
    OptionalText(Option<String>),
    Label(&'static str),
    Flag(bool),
}

impl Request {
    fn evaluate(self) -> Response {
        match self {
            Self::CleanAsrSegmentText {
                text,
                no_speech_probability,
                avg_log_prob,
                compression_ratio,
                token_probability,
            } => Response::Text(dictation_text::clean_asr_segment_text(
                text.as_deref(),
                no_speech_probability,
                avg_log_prob,
                compression_ratio,
                token_probability,
            )),
            Self::NeedsAudioEnergyConfirmation {
                text,
                no_speech_probability,
                avg_log_prob,
            } => Response::Flag(dictation_text::needs_audio_energy_confirmation(
                text.as_deref(),
                no_speech_probability,
                avg_log_prob,
            )),
            Self::PrepareForCorrection {
                text,
                remove_fillers,
                remove_repetitions,
            } => Response::Text(dictation_text::prepare_for_correction(
                &text,
                remove_fillers,
                remove_repetitions,
            )),
            Self::CleanFinal {
                text,
                remove_fillers,
                remove_repetitions,
            } => Response::Text(dictation_text::clean_final(
                &text,
                remove_fillers,
                remove_repetitions,
            )),
            Self::TryAcceptModelCorrection {
                original,
                candidate,
                remove_fillers,
                remove_repetitions,
            } => Response::OptionalText(dictation_text::try_accept_model_correction(
                &original,
                &candidate,
                remove_fillers,
                remove_repetitions,
            )),
            Self::ExpandSnippets { text, snippets } => {
                Response::Text(dictation_text::expand_snippets(&text, &snippets))
            }
            Self::NormalizeStyle { style } => {
                Response::Label(profile::normalize_style(style.as_deref()))
            }
            Self::StyleDisplayName { style } => {
                Response::Label(profile::style_display_name(style.as_deref()))
            }
            Self::StyleInstruction { style } => {
                Response::Label(profile::style_instruction(style.as_deref()))
            }
            Self::DefaultForCategory { category } => {
                Response::Label(profile::default_for_category(&category))
            }
            Self::CategoryLabel { category } => Response::Label(profile::category_label(&category)),
            Self::ApplicationCategory { app_name } => {
                Response::Label(profile::application_category(app_name.as_deref()))
            }
            Self::DetectTarget {
                process_name,
                window_title,
            } => Response::OptionalText(profile::detect_target(
                process_name.as_deref(),
                window_title.as_deref(),
            )),
            Self::ContextualStyleInstruction { context } => {
                Response::Text(context.style_instruction())
            }
            Self::BuildSystemPrompt { context } => Response::Text(context.system_prompt()),
            Self::BuildUserPrompt { transcript } => {
                Response::Text(profile::build_user_prompt(&transcript))
            }
            Self::ExportMeetingMarkdown { meeting } => {
                Response::Text(meeting_export::markdown(meeting))
            }
            Self::ExportMeetingText {
                transcript,
                segments,
            } => Response::Text(meeting_export::text(transcript, segments)),
            Self::SafeWindowsName { value } => {
                Response::Text(meeting_export::safe_windows_name(&value))
            }
            Self::MergeTranscriptChunks { existing, incoming } => {
                Response::Text(transcript::merge_chunks(&existing, &incoming))
            }
            Self::CombineCommittedAndTail { committed, tail } => {
                Response::Text(transcript::combine_committed_and_tail(&committed, &tail))
            }
        }
    }
}

#[repr(C)]
pub struct TextBuffer {
    data: *mut u8,
    len: usize,
}

/// Evaluates a tagged UTF-8 JSON text request and writes a Rust-owned JSON response.
/// Returns 0 on success, -1 for invalid arguments and -2 for internal errors.
///
/// # Safety
///
/// A non-null `output` must point to a writable, aligned TextBuffer. A non-null
/// `data` with 1 <= `len` <= isize::MAX must be readable for `len` bytes in
/// one allocation through the call and must not overlap `output`.
/// Release a successful output once with `flow_free_text_v1`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flow_text_v1(data: *const u8, len: usize, output: *mut TextBuffer) -> i32 {
    if output.is_null() {
        return -1;
    }
    // SAFETY: The caller provides a writable, aligned output.
    unsafe {
        output.write(TextBuffer {
            data: ptr::null_mut(),
            len: 0,
        })
    };
    if data.is_null() || len == 0 || len > isize::MAX as usize {
        return -1;
    }
    // SAFETY: The caller keeps the non-overlapping input alive for the call.
    let bytes = unsafe { slice::from_raw_parts(data, len) };
    let serialized = match catch_unwind(|| {
        let request = serde_json::from_slice::<Request>(bytes).map_err(|_| -1)?;
        serde_json::to_vec(&request.evaluate()).map_err(|_| -2)
    }) {
        Ok(Ok(serialized)) => serialized,
        Ok(Err(status)) => return status,
        Err(_) => return -2,
    };
    let response = serialized.into_boxed_slice();
    let len = response.len();
    let data = Box::into_raw(response).cast::<u8>();
    // SAFETY: The caller's output is still writable. The buffer now belongs to the caller.
    unsafe { output.write(TextBuffer { data, len }) };
    0
}

/// Frees an output of `flow_text_v1` using Rust's allocator.
///
/// # Safety
///
/// The non-null data and length must come from the same successful call and
/// must not have been freed already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flow_free_text_v1(data: *mut u8, len: usize) {
    if !data.is_null() {
        // SAFETY: The caller passes the original Box slice allocation and length.
        unsafe { drop(Box::from_raw(ptr::slice_from_raw_parts_mut(data, len))) };
    }
}
