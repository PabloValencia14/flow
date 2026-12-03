//! Optional local Whisper implementation. Requires a local ggml model and a CPU build of whisper.cpp.
use crate::{
    audio::{pcm, SpeechProfile},
    dictation::{self, AsrConfidence},
    engines::Transcription,
    protocol::MeetingSegmentRequest,
};
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperSysContext,
    WhisperSysState,
};

const SAMPLES_PER_MS: usize = 16;
const SAMPLES_PER_AUDIO_TOKEN: usize = 20 * SAMPLES_PER_MS;
const MIN_AUDIO_CONTEXT: usize = 256;
const FINAL_CONTEXT_PADDING: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum LocalWhisperError {
    #[error("unsupported model; choose tiny, base or small")]
    Model,
    #[error("expected 16 kHz mono PCM16 WAV")]
    Audio,
    #[error("local Whisper model unavailable")]
    Missing,
    #[error("Whisper failed: {0}")]
    Whisper(#[from] whisper_rs::WhisperError),
    #[error("transcription cancelled")]
    Cancelled,
}
pub fn model_path(directory: &Path, model: &str) -> Result<PathBuf, LocalWhisperError> {
    let model = model.trim().to_ascii_lowercase();
    if !matches!(model.as_str(), "tiny" | "base" | "small") {
        return Err(LocalWhisperError::Model);
    }
    Ok(directory.join(format!("ggml-{model}.bin")))
}
fn audio_context(samples: usize, model_context: i32, preview: bool) -> i32 {
    let tokens = samples.div_ceil(SAMPLES_PER_AUDIO_TOKEN);
    let padding = if preview { 0 } else { FINAL_CONTEXT_PADDING };
    let requested = tokens.saturating_add(padding).max(MIN_AUDIO_CONTEXT);
    // Keep Whisper's full window for long clips. Short clips don't need to encode 30 s.
    let rounded = requested.div_ceil(32).saturating_mul(32);
    if model_context > 0 && rounded < model_context as usize {
        rounded as i32
    } else {
        0
    }
}

fn segment_timestamps(start: i64, end: i64, duration_ms: i64) -> (i64, i64) {
    let start_ms = start.saturating_mul(10).clamp(0, duration_ms);
    let end_ms = end.saturating_mul(10).clamp(start_ms, duration_ms);
    (start_ms, end_ms)
}

unsafe extern "C" fn should_abort(data: *mut c_void) -> bool {
    // SAFETY: transcribe passes the address of the live AtomicBool held by its Arc.
    let cancel = unsafe { &*data.cast::<AtomicBool>() };
    cancel.load(Ordering::Relaxed)
}

unsafe extern "C" fn should_start_encoder(
    _context: *mut WhisperSysContext,
    _state: *mut WhisperSysState,
    data: *mut c_void,
) -> bool {
    // SAFETY: transcribe installs the same live cancellation flag for both callbacks.
    !unsafe { should_abort(data) }
}

pub struct LocalWhisper {
    context: WhisperContext,
}
impl LocalWhisper {
    pub fn open(path: &Path) -> Result<Self, LocalWhisperError> {
        if !path.is_file() {
            return Err(LocalWhisperError::Missing);
        }
        let params = WhisperContextParameters::default();
        Ok(Self {
            context: WhisperContext::new_with_params(path, params)?,
        })
    }
    pub fn transcribe(
        &self,
        wav: &[u8],
        preview: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Transcription, LocalWhisperError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(LocalWhisperError::Cancelled);
        }
        let (channels, rate, bytes) = pcm(wav).ok_or(LocalWhisperError::Audio)?;
        if channels != 1 || rate != 1000 * SAMPLES_PER_MS {
            return Err(LocalWhisperError::Audio);
        }
        let profile = SpeechProfile::from_wave(wav).ok_or(LocalWhisperError::Audio)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(LocalWhisperError::Cancelled);
        }
        if !profile.has_speech(None) {
            return Ok(Transcription {
                text: String::new(),
                segments: Vec::new(),
            });
        }
        let samples: Vec<f32> = bytes
            .chunks_exact(2)
            .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32768.0)
            .collect();
        let duration_ms = (samples.len() / SAMPLES_PER_MS) as i64;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("es"));
        params.set_n_threads(
            (std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                / 2)
            .clamp(4, 8) as i32,
        );
        params.set_no_speech_thold(0.6);
        params.set_logprob_thold(-1.0);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);
        if preview {
            params.set_no_context(true);
        }
        params.set_audio_ctx(audio_context(
            samples.len(),
            self.context.model_n_audio_ctx(),
            preview,
        ));
        // whisper-rs 0.16.0's closure trampoline interprets the boxed userdata
        // as a different type. Use the C callback with one concrete pointer.
        // SAFETY: full is synchronous, doesn't retain the callback, and cancel
        // remains alive until after full returns. C only reads the atomic flag.
        unsafe {
            let data = Arc::as_ptr(&cancel).cast_mut().cast();
            params.set_abort_callback(Some(should_abort));
            params.set_abort_callback_user_data(data);
            params.set_start_encoder_callback(Some(should_start_encoder));
            params.set_start_encoder_callback_user_data(data);
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(LocalWhisperError::Cancelled);
        }
        // A fresh state also resets the decoder's temperature-fallback RNG.
        // Whisper's no_context flag clears the prompt history only.
        let mut state = self.context.create_state()?;
        if cancel.load(Ordering::Relaxed) {
            return Err(LocalWhisperError::Cancelled);
        }
        let result = state.full(params, &samples);
        if cancel.load(Ordering::Relaxed) {
            return Err(LocalWhisperError::Cancelled);
        }
        result?;
        let mut segments = Vec::new();
        for index in 0..state.full_n_segments() {
            let Some(s) = state.get_segment(index) else {
                continue;
            };
            let (start, end) =
                segment_timestamps(s.start_timestamp(), s.end_timestamp(), duration_ms);
            let confidence = AsrConfidence {
                no_speech_probability: Some(s.no_speech_probability() as f64),
                ..Default::default()
            };
            let text = dictation::clean_asr_segment_text(s.to_str()?, confidence);
            if text.is_empty() {
                continue;
            }
            // A collapsed interval still needs a local energy check. SpeechProfile
            // treats an empty range as a request to check the entire clip.
            let energy_end = end.max(1);
            let energy_start = start.min(energy_end - 1);
            if dictation::needs_audio_energy_confirmation(&text, confidence)
                && !profile.has_speech(Some((energy_start, energy_end)))
            {
                continue;
            }
            segments.push(MeetingSegmentRequest {
                segment_id: index.to_string(),
                speaker: "Persona 1".into(),
                start_ms: start,
                end_ms: end,
                text,
            });
        }
        Ok(Transcription {
            text: segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            segments,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_path_is_restricted() {
        assert_eq!(
            model_path(Path::new("models"), " SMALL ").unwrap(),
            Path::new("models").join("ggml-small.bin")
        );
        assert!(model_path(Path::new("models"), "../other").is_err());
    }

    #[test]
    fn cancellation_reads_the_flag_supplied_to_whisper() {
        let cancel = AtomicBool::new(false);
        let ptr = std::ptr::from_ref(&cancel).cast_mut().cast();
        assert!(!unsafe { should_abort(ptr) });
        assert!(unsafe { should_start_encoder(std::ptr::null_mut(), std::ptr::null_mut(), ptr) });
        cancel.store(true, Ordering::Relaxed);
        assert!(unsafe { should_abort(ptr) });
        assert!(!unsafe { should_start_encoder(std::ptr::null_mut(), std::ptr::null_mut(), ptr) });
    }

    #[test]
    fn segment_timestamps_stay_inside_the_recording() {
        assert_eq!(segment_timestamps(31, 98, 1237), (310, 980));
        assert_eq!(segment_timestamps(-5, 151, 1237), (0, 1237));
        assert_eq!(segment_timestamps(150, i64::MAX, 1237), (1237, 1237));
        assert_eq!(segment_timestamps(40, 30, 1237), (400, 400));
    }

    #[test]
    fn short_clips_use_a_context_that_covers_the_entire_audio() {
        assert_eq!(audio_context(4_500 * 16, 1500, true), 256);
        let final_context = audio_context(7_600 * 16, 1500, false);
        assert!(final_context as usize * SAMPLES_PER_AUDIO_TOKEN >= 7_600 * 16);
        assert!(final_context < 750);
        assert_eq!(audio_context(28_000 * 16, 1500, false), 1472);
        assert_eq!(audio_context(30_000 * 16, 1500, false), 0);
    }
}
