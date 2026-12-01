use std::{f64::consts::PI, slice};

const SAMPLE_RATE: usize = 44_100;
const HEADER_BYTES: usize = 44;
const FADE_SAMPLES: usize = 176;

#[derive(Clone, Copy)]
enum BubbleSound {
    Start,
    Stop,
    Paste,
}

impl BubbleSound {
    fn sample_count(self) -> usize {
        let milliseconds = match self {
            Self::Start => 96,
            Self::Stop => 92,
            Self::Paste => 124,
        };
        SAMPLE_RATE * milliseconds / 1000
    }

    fn sample_at(self, t: f64) -> f64 {
        match self {
            Self::Start => {
                let env = attack(t, 0.004) * (-t * 36.0).exp();
                let main = (2.0 * PI * sweep(390.0, 390.0, 0.068, t)).sin() * env;
                let shimmer_t = (t - 0.022).max(0.0);
                let shimmer_env = if t < 0.022 {
                    0.0
                } else {
                    attack(shimmer_t, 0.004) * (-shimmer_t * 42.0).exp()
                };
                let shimmer =
                    (2.0 * PI * linear(780.0, 1120.0, 0.065, shimmer_t)).sin() * shimmer_env * 0.34;
                (main + shimmer) * 0.28
            }
            Self::Stop => {
                let env = attack(t, 0.004) * (-t * 38.0).exp();
                let main = (2.0 * PI * linear(680.0, 350.0, 0.078, t)).sin() * env;
                let overtone = (2.0 * PI * linear(1020.0, 560.0, 0.055, t)).sin() * env * 0.16;
                (main + overtone) * 0.27
            }
            Self::Paste => {
                let first_env = if t < 0.052 {
                    attack(t, 0.003) * (-t * 62.0).exp()
                } else {
                    0.0
                };
                let first = (2.0 * PI * linear(640.0, 860.0, 0.048, t)).sin() * first_env * 0.65;
                let second_t = t - 0.044;
                let second = if second_t >= 0.0 {
                    let env = attack(second_t, 0.003) * (-second_t * 44.0).exp();
                    (2.0 * PI * linear(860.0, 1160.0, 0.065, second_t)).sin() * env
                } else {
                    0.0
                };
                (first + second) * 0.22
            }
        }
    }

    fn write_wave(self, wave: &mut [u8]) {
        let sample_count = self.sample_count();
        let data_len = (sample_count * 2) as u32;
        wave[0..4].copy_from_slice(b"RIFF");
        wave[4..8].copy_from_slice(&(36 + data_len).to_le_bytes());
        wave[8..16].copy_from_slice(b"WAVEfmt ");
        wave[16..20].copy_from_slice(&16u32.to_le_bytes());
        wave[20..22].copy_from_slice(&1u16.to_le_bytes());
        wave[22..24].copy_from_slice(&1u16.to_le_bytes());
        wave[24..28].copy_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
        wave[28..32].copy_from_slice(&(SAMPLE_RATE as u32 * 2).to_le_bytes());
        wave[32..34].copy_from_slice(&2u16.to_le_bytes());
        wave[34..36].copy_from_slice(&16u16.to_le_bytes());
        wave[36..40].copy_from_slice(b"data");
        wave[40..44].copy_from_slice(&data_len.to_le_bytes());
        for (index, sample) in wave[HEADER_BYTES..].chunks_exact_mut(2).enumerate() {
            let t = index as f64 / SAMPLE_RATE as f64;
            let tail_fade = if index >= sample_count - FADE_SAMPLES {
                (sample_count - 1 - index) as f64 / FADE_SAMPLES as f64
            } else {
                1.0
            };
            let amplitude = (self.sample_at(t) * tail_fade).clamp(-1.0, 1.0);
            let pcm = (amplitude * i16::MAX as f64).round_ties_even() as i16;
            sample.copy_from_slice(&pcm.to_le_bytes());
        }
    }
}

fn attack(t: f64, duration: f64) -> f64 {
    if t <= 0.0 {
        0.0
    } else if t >= duration {
        1.0
    } else {
        0.5 * (1.0 - (PI * t / duration).cos())
    }
}

fn linear(f0: f64, f1: f64, duration: f64, t: f64) -> f64 {
    let clamped = t.clamp(0.0, duration);
    let slope = (f1 - f0) / duration;
    let phase = f0 * clamped + 0.5 * slope * clamped * clamped;
    phase + f1 * (t - duration).max(0.0)
}

fn sweep(f0: f64, delta: f64, duration: f64, t: f64) -> f64 {
    let clamped = t.clamp(0.0, duration);
    const POWER: f64 = 0.72;
    let phase =
        f0 * clamped + delta * clamped.powf(POWER + 1.0) / ((POWER + 1.0) * duration.powf(POWER));
    phase + (f0 + delta) * (t - duration).max(0.0)
}

/// Returns the size of the WAV for kind 0 (start), 1 (stop) or 2 (paste).
/// Writes it when the destination is non-null and has enough capacity.
/// Returns zero for an unknown kind.
///
/// # Safety
///
/// When the destination is non-null and capacity is sufficient, it must
/// point to a writable, exclusive allocation of at least the WAV size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flow_bubble_wave_v1(code: u32, data: *mut u8, capacity: usize) -> usize {
    let sound = match code {
        0 => BubbleSound::Start,
        1 => BubbleSound::Stop,
        2 => BubbleSound::Paste,
        _ => return 0,
    };
    let size = HEADER_BYTES + sound.sample_count() * 2;
    if !data.is_null() && capacity >= size {
        // SAFETY: The caller guarantees exclusive access to at least size bytes.
        let wave = unsafe { slice::from_raw_parts_mut(data, size) };
        sound.write_wave(wave);
    }
    size
}
