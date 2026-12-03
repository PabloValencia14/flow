#![forbid(unsafe_op_in_unsafe_fn)]

use std::slice;

pub mod dictation_text;
pub mod meeting_export;
pub mod profile;
mod sound;
mod text_ffi;
pub mod transcript;

const TICKS_PER_MILLISECOND: f64 = 10_000.0;
const WINDOW_MILLISECONDS: f64 = 20.0;
const WINDOW_PADDING_MILLISECONDS: f64 = 250.0;
const RMS_THRESHOLD: f64 = 0.0022;
const PEAK_THRESHOLD: f64 = 0.0085;
const STATIONARY_PEAK_LIMIT: f64 = 0.022;

/// Analyzes a RIFF/WAVE PCM16 byte slice using Flow's speech-energy heuristic.
///
/// Some(true) means speech energy was detected, Some(false) means the WAV
/// was valid but did not meet the heuristic, and None means the input was not
/// a supported WAV or the analysis could not reserve its bounded working memory.
///
/// Times are .NET ticks (100 ns each). A range is applied only when
/// range_end_ticks > range_start_ticks; otherwise the entire WAV is analyzed.
/// For a complete recording, pass 0, 0.
pub fn analyze_wave_speech(
    data: &[u8],
    range_start_ticks: i64,
    range_end_ticks: i64,
) -> Option<bool> {
    let wave = parse_pcm16_wave(data)?;
    let bytes_per_frame = wave.channels.checked_mul(2)?;
    let frames_per_window = (wave.sample_rate / 50).max(1);
    let bytes_per_window = frames_per_window.checked_mul(bytes_per_frame)?;
    let window_count = wave.samples.len() / bytes_per_window;
    if window_count < 4 {
        return Some(false);
    }

    let (start_window, end_window) =
        selected_window_range(window_count, range_start_ticks, range_end_ticks);
    let selected_windows = start_window..=end_window;

    // Keep one RMS per window for the whole-recording percentile. Accumulate
    // the selected range's statistics during the same pass over the samples.
    let mut window_rms = Vec::new();
    window_rms.try_reserve_exact(window_count).ok()?;
    let mut active_windows = 0usize;
    let mut range_max_rms = 0.0f64;
    let mut range_max_peak = 0.0f64;
    for (index, window) in wave.samples.chunks_exact(bytes_per_window).enumerate() {
        let (rms, peak) = window_metrics(window, bytes_per_frame, frames_per_window);
        window_rms.push(rms);
        if !selected_windows.contains(&index) {
            continue;
        }
        range_max_rms = range_max_rms.max(rms);
        range_max_peak = range_max_peak.max(peak);
        if rms >= RMS_THRESHOLD && peak >= PEAK_THRESHOLD {
            active_windows += 1;
        }
    }

    if active_windows < 3 {
        return Some(false);
    }
    if range_max_peak >= STATIONARY_PEAK_LIMIT {
        return Some(true);
    }

    let baseline_index = ((window_count as f64 * 0.10).floor() as usize).min(window_count - 1);
    let baseline_rms = *window_rms
        .select_nth_unstable_by(baseline_index, f64::total_cmp)
        .1;
    Some(range_max_rms > RMS_THRESHOLD.max(baseline_rms * 1.30))
}

fn selected_window_range(
    window_count: usize,
    range_start_ticks: i64,
    range_end_ticks: i64,
) -> (usize, usize) {
    let last_window = window_count - 1;
    if range_end_ticks <= range_start_ticks {
        return (0, last_window);
    }

    let mut start_ms =
        (range_start_ticks as f64 / TICKS_PER_MILLISECOND - WINDOW_PADDING_MILLISECONDS).max(0.0);
    let mut end_ms = range_end_ticks as f64 / TICKS_PER_MILLISECOND + WINDOW_PADDING_MILLISECONDS;

    if end_ms - start_ms < 160.0 {
        let midpoint = (start_ms + end_ms) / 2.0;
        start_ms = (midpoint - 80.0).max(0.0);
        end_ms = start_ms + 160.0;
    }

    // Clamp in floating point before conversion. This preserves the original
    // intended bounds even for tick values far beyond the WAV duration.
    let start_raw = (start_ms / WINDOW_MILLISECONDS).floor();
    let end_raw = (end_ms / WINDOW_MILLISECONDS).ceil();
    let start_window = clamp_window_index(start_raw, last_window);
    let end_window = clamp_window_index(end_raw, last_window).max(start_window);
    (start_window, end_window)
}

fn clamp_window_index(index: f64, last_window: usize) -> usize {
    if index <= 0.0 {
        0
    } else if index >= last_window as f64 {
        last_window
    } else {
        index as usize
    }
}

fn window_metrics(window: &[u8], bytes_per_frame: usize, frames_per_window: usize) -> (f64, f64) {
    let mut sum_squares = 0.0f64;
    let mut peak = 0.0f64;
    for frame in window.chunks_exact(bytes_per_frame) {
        let mut frame_peak = 0.0f64;
        for sample_bytes in frame.chunks_exact(2) {
            let sample = i16::from_le_bytes([sample_bytes[0], sample_bytes[1]]);
            let normalized = f64::from(sample).abs() / 32_768.0;
            frame_peak = frame_peak.max(normalized);
        }
        sum_squares += frame_peak * frame_peak;
        peak = peak.max(frame_peak);
    }

    ((sum_squares / frames_per_window as f64).sqrt(), peak)
}

struct Pcm16Wave<'a> {
    samples: &'a [u8],
    channels: usize,
    sample_rate: usize,
}

#[derive(Clone, Copy)]
struct WaveFormat {
    audio_format: u16,
    channels: u16,
    sample_rate: i32,
    bits_per_sample: u16,
}

fn parse_pcm16_wave(data: &[u8]) -> Option<Pcm16Wave<'_>> {
    if data.len() < 44 || data.get(0..4)? != b"RIFF" || data.get(8..12)? != b"WAVE" {
        return None;
    }

    let mut cursor = 12usize;
    let mut format = None;

    loop {
        let header_end = match cursor.checked_add(8) {
            Some(end) if end <= data.len() => end,
            _ => break,
        };
        let header = data.get(cursor..header_end)?;
        let chunk_size_i32 = i32::from_le_bytes(header.get(4..8)?.try_into().ok()?);
        if chunk_size_i32 < 0 {
            return None;
        }
        let chunk_size = usize::try_from(chunk_size_i32).ok()?;
        let payload_offset = header_end;

        if header.get(0..4)? == b"fmt " {
            if chunk_size < 16 {
                return None;
            }
            let payload_end = payload_offset.checked_add(16)?;
            let payload = data.get(payload_offset..payload_end)?;
            format = Some(WaveFormat {
                audio_format: u16::from_le_bytes(payload.get(0..2)?.try_into().ok()?),
                channels: u16::from_le_bytes(payload.get(2..4)?.try_into().ok()?),
                sample_rate: i32::from_le_bytes(payload.get(4..8)?.try_into().ok()?),
                bits_per_sample: u16::from_le_bytes(payload.get(14..16)?.try_into().ok()?),
            });
        } else if header.get(0..4)? == b"data" {
            let format = format?;
            if format.audio_format != 1
                || format.channels == 0
                || format.sample_rate < 8_000
                || format.bits_per_sample != 16
            {
                return None;
            }

            // Match the source behavior: an overdeclared data chunk is clipped
            // to bytes actually present in the input.
            let available = data.len().checked_sub(payload_offset)?;
            let payload_length = chunk_size.min(available);
            let payload_end = payload_offset.checked_add(payload_length)?;
            return Some(Pcm16Wave {
                samples: data.get(payload_offset..payload_end)?,
                channels: usize::from(format.channels),
                sample_rate: usize::try_from(format.sample_rate).ok()?,
            });
        }

        let padded_size = chunk_size.checked_add(chunk_size & 1)?;
        let next = payload_offset.checked_add(padded_size)?;
        if next <= cursor {
            return None;
        }
        cursor = next;
    }

    None
}

/// Analyzes a WAV buffer through the C ABI.
///
/// # Safety
///
/// When data is non-null and 1 <= len <= isize::MAX, data must point to len
/// readable bytes within one allocation and remain valid and unmodified for the
/// duration of this call. Null pointers, zero lengths, and larger lengths return
/// -1 without dereferencing data or constructing a slice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flow_analyze_wave_speech_v1(
    data: *const u8,
    len: usize,
    range_start_ticks: i64,
    range_end_ticks: i64,
) -> i32 {
    if data.is_null() || len == 0 || len > isize::MAX as usize {
        return -1;
    }

    // SAFETY: The caller guarantees that an accepted pointer is readable for
    // len bytes for this call; null, zero, and oversized lengths were rejected.
    let bytes = unsafe { slice::from_raw_parts(data, len) };
    match analyze_wave_speech(bytes, range_start_ticks, range_end_ticks) {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::{analyze_wave_speech, parse_pcm16_wave};

    fn mono_pcm16_wave(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_length = (samples.len() * 2) as u32;
        let mut wave = Vec::with_capacity(44 + data_length as usize);
        wave.extend_from_slice(b"RIFF");
        wave.extend_from_slice(&(36 + data_length).to_le_bytes());
        wave.extend_from_slice(b"WAVEfmt ");
        wave.extend_from_slice(&16u32.to_le_bytes());
        wave.extend_from_slice(&1u16.to_le_bytes());
        wave.extend_from_slice(&1u16.to_le_bytes());
        wave.extend_from_slice(&sample_rate.to_le_bytes());
        wave.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wave.extend_from_slice(&2u16.to_le_bytes());
        wave.extend_from_slice(&16u16.to_le_bytes());
        wave.extend_from_slice(b"data");
        wave.extend_from_slice(&data_length.to_le_bytes());
        for sample in samples {
            wave.extend_from_slice(&sample.to_le_bytes());
        }
        wave
    }

    #[test]
    fn oversized_data_chunk_is_clipped_to_available_bytes() {
        let mut wave = mono_pcm16_wave(8_000, &[0; 16]);
        wave[40..44].copy_from_slice(&i32::MAX.to_le_bytes());

        assert_eq!(
            parse_pcm16_wave(&wave).map(|parsed| parsed.samples.len()),
            Some(32)
        );
        assert_eq!(analyze_wave_speech(&wave, 0, 0), Some(false));
    }

    #[test]
    fn oversized_non_data_chunk_ends_parsing_without_overflow() {
        let mut wave = Vec::with_capacity(44);
        wave.extend_from_slice(b"RIFF");
        wave.extend_from_slice(&36u32.to_le_bytes());
        wave.extend_from_slice(b"WAVEJUNK");
        wave.extend_from_slice(&i32::MAX.to_le_bytes());
        wave.extend_from_slice(&[0; 24]);

        assert_eq!(wave.len(), 44);
        assert_eq!(parse_pcm16_wave(&wave).map(|_| ()), None);
    }

    #[test]
    fn nonpositive_range_uses_the_complete_wave_and_positive_range_is_bounded() {
        let mut samples = vec![0i16; 32_000];
        for window in 10..20 {
            samples[window * 320..(window + 1) * 320].fill(10_000);
        }
        let wave = mono_pcm16_wave(16_000, &samples);

        assert_eq!(analyze_wave_speech(&wave, 0, 0), Some(true));
        assert_eq!(
            analyze_wave_speech(&wave, 15_000_000, 16_000_000),
            Some(false)
        );
        assert_eq!(
            analyze_wave_speech(&wave, 16_000_000, 15_000_000),
            Some(true)
        );
    }
}
