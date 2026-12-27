use std::io::Cursor;

use hound::{SampleFormat, WavSpec, WavWriter};

use crate::error::EngineError;

/// Target sample rate expected by whisper.cpp and cloud STT providers.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Frame duration in milliseconds used by the energy + zero-crossing VAD.
const VAD_FRAME_MS: usize = 20;
const VAD_FRAME_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize * VAD_FRAME_MS) / 1000; // 320

/// Mixes interleaved multi-channel PCM samples down to mono.
///
/// Handles `0`, `1`, `2`, and `N` channels safely without panicking.
pub fn interleaved_to_mono(samples: &[f32], channels: usize) -> Vec<f32> {
    if channels == 0 || samples.is_empty() {
        return Vec::new();
    }
    if channels == 1 {
        return samples.to_vec();
    }

    let mut mono = Vec::with_capacity(samples.len().div_ceil(channels));
    for frame in samples.chunks(channels) {
        let sum: f32 = frame.iter().copied().sum();
        mono.push(sum / frame.len() as f32);
    }
    mono
}

/// Resamples a mono `f32` audio buffer from `src_rate` to `dst_rate` using linear interpolation.
///
/// Returns `samples.to_vec()` when `src_rate == dst_rate`, and an empty `Vec` if `samples`
/// is empty or either sample rate is zero.
pub fn resample_mono_linear(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return samples.to_vec();
    }

    let out_len = ((samples.len() as f64 * dst_rate as f64) / src_rate as f64)
        .round()
        .max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    let last_idx = samples.len() - 1;
    let ratio = src_rate as f64 / dst_rate as f64;

    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx = (src_pos.floor() as usize).min(last_idx);
        let next = (idx + 1).min(last_idx);
        let frac = (src_pos - idx as f64) as f32;
        let sample = samples[idx] + (samples[next] - samples[idx]) * frac;
        out.push(sample);
    }

    out
}

/// Trims leading and trailing silence from a 16 kHz mono signal using 20 ms frames
/// with RMS energy and zero-crossing checks, preserving `pad_ms` of context on each edge.
///
/// Returns an empty `Vec` if the entire buffer is silence so low-power CPUs (e.g. N5030)
/// can skip running Whisper completely.
pub fn trim_silence_vad(samples_16k: &[f32], energy_threshold: f32, pad_ms: usize) -> Vec<f32> {
    if samples_16k.is_empty() {
        return Vec::new();
    }

    let threshold = energy_threshold.max(0.0);
    let mut first_active: Option<usize> = None;
    let mut last_active: Option<usize> = None;

    for (frame_idx, frame) in samples_16k.chunks(VAD_FRAME_SAMPLES).enumerate() {
        let rms = compute_rms_unclamped(frame);
        let zcr = zero_crossing_rate(frame);

        let is_active = if threshold == 0.0 {
            rms > 0.0
        } else {
            // Primary energy gate, plus a slightly gentler speech-band ZCR gate
            // for low-energy unvoiced consonants near phrase boundaries.
            rms >= threshold || (rms >= threshold * 0.7 && (0.02..=0.5).contains(&zcr))
        };

        if is_active {
            if first_active.is_none() {
                first_active = Some(frame_idx);
            }
            last_active = Some(frame_idx);
        }
    }

    let (Some(first), Some(last)) = (first_active, last_active) else {
        return Vec::new();
    };

    let pad_samples = (pad_ms.saturating_mul(TARGET_SAMPLE_RATE as usize)) / 1000;
    let start = first
        .saturating_mul(VAD_FRAME_SAMPLES)
        .saturating_sub(pad_samples);
    let end = (last + 1)
        .saturating_mul(VAD_FRAME_SAMPLES)
        .min(samples_16k.len())
        .saturating_add(pad_samples)
        .min(samples_16k.len());

    samples_16k[start..end].to_vec()
}

/// Computes the RMS level of `samples`, clamped to `0.0..=1.0`.
/// Returns `0.0` for an empty slice.
pub fn compute_rms_level(samples: &[f32]) -> f32 {
    compute_rms_unclamped(samples).clamp(0.0, 1.0)
}

fn compute_rms_unclamped(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = if s.is_finite() { s as f64 } else { 0.0 };
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

fn zero_crossing_rate(frame: &[f32]) -> f32 {
    if frame.len() < 2 {
        return 0.0;
    }
    let mut crossings = 0usize;
    for pair in frame.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if (a >= 0.0 && b < 0.0) || (a < 0.0 && b >= 0.0) {
            crossings += 1;
        }
    }
    crossings as f32 / (frame.len() - 1) as f32
}

/// Encodes 16 kHz mono `f32` samples into an in-memory 16-bit PCM WAV byte buffer.
///
/// Samples are clamped to `[-1.0, 1.0]` before quantization.
pub fn encode_wav_16k_mono(samples_16k: &[f32]) -> Result<Vec<u8>, EngineError> {
    let spec = WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };

    let mut cursor = Cursor::new(Vec::with_capacity(44 + samples_16k.len() * 2));
    {
        let mut writer =
            WavWriter::new(&mut cursor, spec).map_err(|e| EngineError::Audio(e.to_string()))?;

        for &sample in samples_16k {
            let clamped = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let pcm = (clamped * i16::MAX as f32).round() as i16;
            writer
                .write_sample(pcm)
                .map_err(|e| EngineError::Audio(e.to_string()))?;
        }

        writer
            .finalize()
            .map_err(|e| EngineError::Audio(e.to_string()))?;
    }

    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;
    use std::io::Cursor;

    use hound::WavReader;

    use super::*;

    #[test]
    fn interleaved_to_mono_handles_zero_one_two_and_n_channels() {
        assert!(interleaved_to_mono(&[0.5, -0.5], 0).is_empty());
        assert!(interleaved_to_mono(&[], 2).is_empty());
        assert_eq!(interleaved_to_mono(&[0.25, -0.5], 1), vec![0.25, -0.5]);

        let stereo = vec![0.2, 0.6, -0.4, 0.0];
        let mono_stereo = interleaved_to_mono(&stereo, 2);
        assert_eq!(mono_stereo.len(), 2);
        assert!((mono_stereo[0] - 0.4).abs() < 1e-6);
        assert!((mono_stereo[1] - (-0.2)).abs() < 1e-6);

        let quad = vec![0.1, 0.2, 0.3, 0.4, 0.8, 0.0];
        let mono_quad = interleaved_to_mono(&quad, 4);
        assert_eq!(mono_quad.len(), 2);
        assert!((mono_quad[0] - 0.25).abs() < 1e-6);
        assert!((mono_quad[1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn resample_mono_linear_identity_edge_cases_and_ratio() {
        assert!(resample_mono_linear(&[], 48_000, 16_000).is_empty());
        assert!(resample_mono_linear(&[0.1, 0.2], 0, 16_000).is_empty());
        assert!(resample_mono_linear(&[0.1, 0.2], 48_000, 0).is_empty());

        let input = vec![0.1, -0.3, 0.7];
        assert_eq!(resample_mono_linear(&input, 16_000, 16_000), input);

        // Downsample 48 kHz -> 16 kHz (3:1 ratio)
        let ramp: Vec<f32> = (0..480).map(|i| i as f32 / 480.0).collect();
        let down = resample_mono_linear(&ramp, 48_000, 16_000);
        assert_eq!(down.len(), 160);
        assert!((down[0] - 0.0).abs() < 1e-5);
        assert!((down[80] - (240.0 / 480.0)).abs() < 1e-4);

        // Upsample 8 kHz -> 16 kHz (1:2 ratio)
        let up = resample_mono_linear(&[0.0, 1.0], 8_000, 16_000);
        assert_eq!(up.len(), 4);
        assert!((up[1] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn trim_silence_vad_drops_pure_silence_and_preserves_padded_speech() {
        let silence = vec![0.0; 16_000];
        assert!(trim_silence_vad(&silence, 0.01, 100).is_empty());
        assert!(trim_silence_vad(&[], 0.01, 100).is_empty());

        // 1.5s buffer: 0.5s silence + 0.5s 440Hz tone + 0.5s silence
        let mut buf = vec![0.0f32; 24_000];
        for (i, sample) in buf[8_000..16_000].iter_mut().enumerate() {
            *sample = 0.25 * (2.0 * PI * 440.0 * i as f32 / 16_000.0).sin();
        }

        let trimmed = trim_silence_vad(&buf, 0.02, 100);
        // Active region is 8_000..16_000 (8_000 samples). With 100ms (1_600 samples) pad on both sides:
        // ~11_200 samples (aligned to 320-sample frame boundary).
        assert!(trimmed.len() >= 8_000 && trimmed.len() <= 12_000);
        assert!(compute_rms_level(&trimmed) > 0.1);
    }

    #[test]
    fn compute_rms_level_clamps_and_handles_empty() {
        assert_eq!(compute_rms_level(&[]), 0.0);
        assert_eq!(compute_rms_level(&[0.0, 0.0]), 0.0);
        assert!((compute_rms_level(&[0.5, -0.5]) - 0.5).abs() < 1e-6);
        assert_eq!(compute_rms_level(&[2.5, -2.5]), 1.0);
    }

    #[test]
    fn encode_wav_16k_mono_writes_valid_16bit_mono_16khz_wav() {
        let samples = vec![0.0, 0.5, -0.5, 1.5, -1.5];
        let wav_bytes = encode_wav_16k_mono(&samples).expect("wav encoding should succeed");

        let mut reader = WavReader::new(Cursor::new(&wav_bytes)).expect("valid wav header");
        let spec = reader.spec();
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.sample_rate, 16_000);
        assert_eq!(spec.bits_per_sample, 16);
        assert_eq!(spec.sample_format, SampleFormat::Int);

        let decoded: Vec<i16> = reader.samples::<i16>().map(|s| s.unwrap()).collect();
        assert_eq!(decoded.len(), 5);
        assert_eq!(decoded[0], 0);
        assert_eq!(decoded[3], i16::MAX);
        assert_eq!(decoded[4], -i16::MAX);
    }

    #[test]
    fn compute_rms_and_encode_wav_handle_non_finite_samples() {
        let samples = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5];
        assert!(compute_rms_level(&samples).is_finite());
        let wav = encode_wav_16k_mono(&samples).expect("non-finite values should be sanitized");
        assert!(!wav.is_empty());
    }

    #[test]
    fn trim_silence_vad_clamps_pad_to_buffer_bounds() {
        let mut buf = vec![0.0f32; 960]; // 3 frames (60 ms)
        for s in &mut buf[320..640] {
            *s = 0.4;
        }
        let trimmed = trim_silence_vad(&buf, 0.05, 500);
        assert_eq!(trimmed.len(), 960);
    }
}
