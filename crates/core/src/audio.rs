use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;
use tokio::sync::{mpsc, watch};

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
pub const CHUNK_MS: u64 = 100;
pub const CHUNK_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize * CHUNK_MS as usize) / 1000; // 1600
pub const CHUNK_BYTES: usize = CHUNK_SAMPLES * 2; // 3200 bytes (Mono PCM16)
pub const SPEECH_RMS_THRESHOLD: f32 = 0.04;

#[derive(Debug, Clone)]
pub struct AudioFrame {
    pub pcm_16k_mono: Vec<u8>,
    pub rms_level: f32,
    pub is_speech: bool,
}

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("无法读取模拟音频文件 {path}: {source}")]
    OpenWav {
        path: String,
        #[source]
        source: hound::Error,
    },
    #[error("音频格式不受支持: {0}")]
    UnsupportedFormat(String),
    #[error("麦克风设备不可用: {0}")]
    DeviceUnavailable(String),
}

#[async_trait]
pub trait AudioSource: Send + Sync {
    async fn stream(
        &self,
        tx: mpsc::Sender<AudioFrame>,
        stop_rx: watch::Receiver<bool>,
    ) -> Result<(), AudioError>;
}

/// Computes perceptual normalized amplitude in [0.0, 1.0] for Orb ripple rendering.
pub fn compute_rms_level(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let norm = f64::from(s) / 32768.0;
            norm * norm
        })
        .sum();
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    (rms * 4.5).sqrt().clamp(0.0, 1.0)
}

/// Mixes down interleaved f32 audio to mono and resamples linearly to 16kHz PCM16.
pub fn resample_to_16k_mono(interleaved: &[f32], src_rate: u32, channels: u16) -> Vec<i16> {
    if interleaved.is_empty() || src_rate == 0 || channels == 0 {
        return Vec::new();
    }
    let ch = channels as usize;
    let frame_count = interleaved.len() / ch;
    if frame_count == 0 {
        return Vec::new();
    }

    let mut mono = Vec::with_capacity(frame_count);
    for frame in interleaved.chunks_exact(ch) {
        let avg = frame.iter().copied().sum::<f32>() / ch as f32;
        mono.push(avg.clamp(-1.0, 1.0));
    }

    if src_rate == TARGET_SAMPLE_RATE {
        return mono
            .into_iter()
            .map(|s| (s * 32767.0).round().clamp(-32768.0, 32767.0) as i16)
            .collect();
    }

    let ratio = f64::from(src_rate) / f64::from(TARGET_SAMPLE_RATE);
    let out_len = ((mono.len() as f64) / ratio).floor().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = mono[idx.min(mono.len() - 1)];
        let s1 = mono[(idx + 1).min(mono.len() - 1)];
        let interp = s0 + (s1 - s0) * frac;
        out.push((interp * 32767.0).round().clamp(-32768.0, 32767.0) as i16);
    }
    out
}

pub fn samples_to_le_bytes(samples: &[i16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    bytes
}

/// Reads any PCM/IEEE-float WAV file and decodes it to 16kHz Mono PCM16 samples.
pub fn load_wav_as_16k_mono(path: &Path) -> Result<Vec<i16>, AudioError> {
    let reader = hound::WavReader::open(path).map_err(|source| AudioError::OpenWav {
        path: path.display().to_string(),
        source,
    })?;
    let spec = reader.spec();
    let f32_samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => reader
            .into_samples::<i16>()
            .map(|r| r.map(|v| f32::from(v) / 32768.0))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AudioError::UnsupportedFormat(e.to_string()))?,
        (hound::SampleFormat::Int, 8) => reader
            .into_samples::<i8>()
            .map(|r| r.map(|v| f32::from(v) / 128.0))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AudioError::UnsupportedFormat(e.to_string()))?,
        (hound::SampleFormat::Int, 24 | 32) => {
            let max_val = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .into_samples::<i32>()
                .map(|r| r.map(|v| v as f32 / max_val))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AudioError::UnsupportedFormat(e.to_string()))?
        }
        (hound::SampleFormat::Float, 32) => reader
            .into_samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AudioError::UnsupportedFormat(e.to_string()))?,
        (fmt, bits) => {
            return Err(AudioError::UnsupportedFormat(format!(
                "{fmt:?} {bits}-bit"
            )));
        }
    };

    Ok(resample_to_16k_mono(
        &f32_samples,
        spec.sample_rate,
        spec.channels,
    ))
}

/// Streams a local WAV file at realistic 1x cadence (100ms per 3200-byte PCM chunk)
/// so the full voice input loop can be developed and verified without a physical microphone.
#[derive(Debug, Clone)]
pub struct WavSimulatorSource {
    pub path: PathBuf,
    /// 1.0 = real-time (100ms per chunk); tests can lower this for fast execution.
    pub pace_factor: f64,
    /// If true, loops silence frames after WAV ends until user presses Enter/Esc.
    pub pad_silence_after_eof: bool,
}

impl WavSimulatorSource {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            pace_factor: 1.0,
            pad_silence_after_eof: true,
        }
    }
}

#[async_trait]
impl AudioSource for WavSimulatorSource {
    async fn stream(
        &self,
        tx: mpsc::Sender<AudioFrame>,
        mut stop_rx: watch::Receiver<bool>,
    ) -> Result<(), AudioError> {
        let samples = load_wav_as_16k_mono(&self.path)?;
        let delay = Duration::from_secs_f64((CHUNK_MS as f64 / 1000.0) * self.pace_factor.max(0.0));

        for chunk in samples.chunks(CHUNK_SAMPLES) {
            if *stop_rx.borrow() {
                return Ok(());
            }
            let rms = compute_rms_level(chunk);
            let frame = AudioFrame {
                pcm_16k_mono: samples_to_le_bytes(chunk),
                rms_level: rms,
                is_speech: rms >= SPEECH_RMS_THRESHOLD,
            };
            if tx.send(frame).await.is_err() {
                return Ok(());
            }
            if !delay.is_zero() {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            return Ok(());
                        }
                    }
                }
            }
        }

        if self.pad_silence_after_eof {
            let silent_bytes = vec![0u8; CHUNK_BYTES];
            loop {
                if *stop_rx.borrow() {
                    return Ok(());
                }
                let frame = AudioFrame {
                    pcm_16k_mono: silent_bytes.clone(),
                    rms_level: 0.0,
                    is_speech: false,
                };
                if tx.send(frame).await.is_err() {
                    return Ok(());
                }
                if !delay.is_zero() {
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = stop_rx.changed() => {
                            if *stop_rx.borrow() {
                                return Ok(());
                            }
                        }
                    }
                } else {
                    tokio::task::yield_now().await;
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streams_wav_in_16k_mono_chunks_with_rms() {
        let dir = tempfile::tempdir().unwrap();
        let wav_path = dir.path().join("tone.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&wav_path, spec).unwrap();
        // 0.25s of 440Hz stereo tone -> after resampling ~4000 samples = 3 chunks (1600, 1600, 800)
        for i in 0..12_000 {
            let t = i as f32 / 48_000.0;
            let s = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 16_000.0) as i16;
            writer.write_sample(s).unwrap();
            writer.write_sample(s).unwrap();
        }
        writer.finalize().unwrap();

        let sim = WavSimulatorSource {
            path: wav_path,
            pace_factor: 0.0,
            pad_silence_after_eof: false,
        };
        let (tx, mut rx) = mpsc::channel(16);
        let (_stop_tx, stop_rx) = watch::channel(false);
        sim.stream(tx, stop_rx).await.unwrap();

        let mut frames = Vec::new();
        while let Some(f) = rx.recv().await {
            frames.push(f);
        }
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].pcm_16k_mono.len(), CHUNK_BYTES);
        assert!(frames[0].rms_level > 0.3);
        assert!(frames[0].is_speech);
    }
}
