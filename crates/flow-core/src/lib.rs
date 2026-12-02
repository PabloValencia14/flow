#![forbid(unsafe_code)]
pub mod dictation;
pub mod protocol;
pub mod audio;
pub mod engines;
#[cfg(feature = "local-whisper")]
pub mod local_whisper;
