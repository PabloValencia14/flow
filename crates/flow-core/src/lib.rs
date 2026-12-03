#![deny(unsafe_code)]
pub mod dictation;
pub mod protocol;
pub mod audio;
pub mod engines;
pub mod transcript;
#[cfg(feature = "local-whisper")]
#[allow(unsafe_code)] // Only this module bridges Whisper's C cancellation callback.
pub mod local_whisper;

pub mod wave_sink;
