use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, Stream};
use flowkey_engine::audio::{
    compute_rms_level, interleaved_to_mono, resample_mono_linear, TARGET_SAMPLE_RATE,
};

pub struct WasapiRecorder {
    samples: Arc<Mutex<Vec<f32>>>,
    rms_bits: Arc<AtomicU32>,
    sample_rate: u32,
    stream: Option<Stream>,
}

impl WasapiRecorder {
    pub fn start() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| "No default audio input device available".to_string())?;
        let supported = device
            .default_input_config()
            .map_err(|e| format!("Failed to query default input config: {e}"))?;

        let sample_rate = supported.sample_rate();
        let channels = supported.channels().max(1) as usize;
        let sample_format = supported.sample_format();
        let config = supported.config();

        let samples = Arc::new(Mutex::new(Vec::<f32>::with_capacity(
            sample_rate as usize * 10,
        )));
        let rms_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));

        let samples_cb = Arc::clone(&samples);
        let rms_cb = Arc::clone(&rms_bits);
        let err_fn = |err| {
            tracing::warn!("WASAPI audio stream error: {err}");
        };

        let stream = match sample_format {
            SampleFormat::F32 => device
                .build_input_stream(
                    config,
                    move |data: &[f32], _| {
                        let mono = interleaved_to_mono(data, channels);
                        let rms = compute_rms_level(&mono);
                        rms_cb.store(rms.to_bits(), Ordering::Relaxed);
                        if let Ok(mut guard) = samples_cb.lock() {
                            guard.extend_from_slice(&mono);
                        }
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("build_input_stream(F32): {e}"))?,
            SampleFormat::I16 => device
                .build_input_stream(
                    config,
                    move |data: &[i16], _| {
                        let floats: Vec<f32> =
                            data.iter().map(|&s| f32::from_sample(s)).collect();
                        let mono = interleaved_to_mono(&floats, channels);
                        let rms = compute_rms_level(&mono);
                        rms_cb.store(rms.to_bits(), Ordering::Relaxed);
                        if let Ok(mut guard) = samples_cb.lock() {
                            guard.extend_from_slice(&mono);
                        }
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("build_input_stream(I16): {e}"))?,
            SampleFormat::U16 => device
                .build_input_stream(
                    config,
                    move |data: &[u16], _| {
                        let floats: Vec<f32> =
                            data.iter().map(|&s| f32::from_sample(s)).collect();
                        let mono = interleaved_to_mono(&floats, channels);
                        let rms = compute_rms_level(&mono);
                        rms_cb.store(rms.to_bits(), Ordering::Relaxed);
                        if let Ok(mut guard) = samples_cb.lock() {
                            guard.extend_from_slice(&mono);
                        }
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("build_input_stream(U16): {e}"))?,
            other => {
                return Err(format!("Unsupported WASAPI input sample format: {other:?}"));
            }
        };

        stream
            .play()
            .map_err(|e| format!("Failed to start audio capture stream: {e}"))?;

        Ok(Self {
            samples,
            rms_bits,
            sample_rate,
            stream: Some(stream),
        })
    }

    pub fn live_rms(&self) -> f32 {
        f32::from_bits(self.rms_bits.load(Ordering::Relaxed))
    }

    pub fn live_rms_handle(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.rms_bits)
    }

    pub fn stop(mut self) -> Vec<f32> {
        drop(self.stream.take());
        let raw_mono = self
            .samples
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();

        if self.sample_rate == TARGET_SAMPLE_RATE {
            raw_mono
        } else {
            resample_mono_linear(&raw_mono, self.sample_rate, TARGET_SAMPLE_RATE)
        }
    }
}
