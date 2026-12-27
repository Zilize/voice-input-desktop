use async_trait::async_trait;
use tokio::sync::{mpsc, watch};
use voice_input_core::audio::{AudioError, AudioFrame, AudioSource};

#[derive(Debug, Clone)]
pub struct MicrophoneAudioSource {
    pub device_name: Option<String>,
}

impl MicrophoneAudioSource {
    pub fn new(device_name: Option<String>) -> Self {
        Self { device_name }
    }
}

#[cfg(target_os = "windows")]
pub fn list_input_devices() -> Vec<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    devices.filter_map(|d| d.name().ok()).collect()
}

#[cfg(not(target_os = "windows"))]
pub fn list_input_devices() -> Vec<String> {
    Vec::new()
}

#[cfg(target_os = "windows")]
#[async_trait]
impl AudioSource for MicrophoneAudioSource {
    async fn stream(
        &self,
        tx: mpsc::Sender<AudioFrame>,
        mut stop_rx: watch::Receiver<bool>,
    ) -> Result<(), AudioError> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        use std::sync::{Arc, Mutex};
        use tokio::sync::oneshot;
        use voice_input_core::audio::{
            compute_rms_level, resample_to_16k_mono, samples_to_le_bytes, CHUNK_SAMPLES,
            SPEECH_RMS_THRESHOLD,
        };

        let wanted_name = self.device_name.clone();
        let (init_tx, init_rx) = oneshot::channel::<Result<(), AudioError>>();
        let (halt_tx, halt_rx) = std::sync::mpsc::channel::<()>();

        // cpal::Stream is !Send on Windows (WASAPI COM handle), so keep it pinned to one OS thread.
        std::thread::Builder::new()
            .name("wasapi-mic-capture".into())
            .spawn(move || {
                let host = cpal::default_host();
                let device = match if let Some(ref wanted) = wanted_name {
                    host.input_devices()
                        .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))
                        .map(|mut devs| {
                            devs.find(|d| d.name().ok().as_deref() == Some(wanted.as_str()))
                                .or_else(|| host.default_input_device())
                        })
                } else {
                    Ok(host.default_input_device())
                } {
                    Ok(Some(d)) => d,
                    Ok(None) => {
                        let _ = init_tx.send(Err(AudioError::DeviceUnavailable(
                            "未检测到可用麦克风设备，可在设置中切换为「模拟音频」".into(),
                        )));
                        return;
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                let supported = match device.default_input_config() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = init_tx.send(Err(AudioError::DeviceUnavailable(e.to_string())));
                        return;
                    }
                };

                let sample_rate = supported.sample_rate().0;
                let channels = supported.channels();
                let sample_format = supported.sample_format();
                let config: cpal::StreamConfig = supported.into();

                let pending = Arc::new(Mutex::new(Vec::<i16>::with_capacity(CHUNK_SAMPLES * 2)));
                let pending_cb = Arc::clone(&pending);

                let push_f32 = move |interleaved: &[f32]| {
                    let resampled = resample_to_16k_mono(interleaved, sample_rate, channels);
                    if resampled.is_empty() {
                        return;
                    }
                    let Ok(mut buf) = pending_cb.lock() else {
                        return;
                    };
                    buf.extend_from_slice(&resampled);
                    while buf.len() >= CHUNK_SAMPLES {
                        let chunk: Vec<i16> = buf.drain(..CHUNK_SAMPLES).collect();
                        let rms = compute_rms_level(&chunk);
                        let frame = AudioFrame {
                            pcm_16k_mono: samples_to_le_bytes(&chunk),
                            rms_level: rms,
                            is_speech: rms >= SPEECH_RMS_THRESHOLD,
                        };
                        let _ = tx.try_send(frame);
                    }
                };

                let err_fn = |err| {
                    tracing::warn!("WASAPI 音频输入流错误: {err}");
                };

                let built = match sample_format {
                    cpal::SampleFormat::F32 => device
                        .build_input_stream(
                            &config,
                            move |data: &[f32], _| push_f32(data),
                            err_fn,
                            None,
                        )
                        .map_err(|e| AudioError::DeviceUnavailable(e.to_string())),
                    cpal::SampleFormat::I16 => device
                        .build_input_stream(
                            &config,
                            move |data: &[i16], _| {
                                let f: Vec<f32> =
                                    data.iter().map(|&v| f32::from(v) / 32768.0).collect();
                                push_f32(&f);
                            },
                            err_fn,
                            None,
                        )
                        .map_err(|e| AudioError::DeviceUnavailable(e.to_string())),
                    cpal::SampleFormat::U16 => device
                        .build_input_stream(
                            &config,
                            move |data: &[u16], _| {
                                let f: Vec<f32> = data
                                    .iter()
                                    .map(|&v| (f32::from(v) - 32768.0) / 32768.0)
                                    .collect();
                                push_f32(&f);
                            },
                            err_fn,
                            None,
                        )
                        .map_err(|e| AudioError::DeviceUnavailable(e.to_string())),
                    other => Err(AudioError::UnsupportedFormat(format!("{other:?}"))),
                };

                let stream = match built {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                if let Err(e) = stream.play() {
                    let _ = init_tx.send(Err(AudioError::DeviceUnavailable(e.to_string())));
                    return;
                }

                let _ = init_tx.send(Ok(()));
                // Block until async coordinator signals stop.
                let _ = halt_rx.recv();
                drop(stream);
            })
            .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))?;

        match init_rx.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                return Err(AudioError::DeviceUnavailable("音频采集线程异常退出".into()));
            }
        }

        while !*stop_rx.borrow() {
            if stop_rx.changed().await.is_err() {
                break;
            }
        }
        let _ = halt_tx.send(());
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
#[async_trait]
impl AudioSource for MicrophoneAudioSource {
    async fn stream(
        &self,
        _tx: mpsc::Sender<AudioFrame>,
        _stop_rx: watch::Receiver<bool>,
    ) -> Result<(), AudioError> {
        Err(AudioError::DeviceUnavailable(
            "真实麦克风采集仅支持 Windows，请切换为模拟音频流".into(),
        ))
    }
}
