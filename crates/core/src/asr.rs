use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::audio::TARGET_SAMPLE_RATE;
use crate::audit::{ApiUsageMetrics, UsagePrecision};
use crate::config::ApiProvider;

/// Upper bound for buffered PCM audio in batch STT sessions (~10 min @ 16kHz 16-bit mono).
const MAX_BUFFERED_PCM_BYTES: usize = 20 * 1024 * 1024;
/// PCM16 bytes per second at 16kHz mono (16000 samples * 2 bytes).
const PCM16_BYTES_PER_SEC: usize = (TARGET_SAMPLE_RATE as usize) * 2;
/// Natural pause duration (~0.9s) that triggers segmented OpenRouter STT flush.
const OPENROUTER_PAUSE_SILENCE_BYTES: usize = (PCM16_BYTES_PER_SEC * 9) / 10;
/// Minimum voiced speech (~0.4s) required before flushing a pause-delimited segment.
const OPENROUTER_MIN_SEGMENT_SPEECH_BYTES: usize = (PCM16_BYTES_PER_SEC * 4) / 10;
/// Maximum single segment duration (12s) so long uninterrupted monologues still stream.
const OPENROUTER_MAX_SEGMENT_BYTES: usize = PCM16_BYTES_PER_SEC * 12;
/// Speech RMS threshold aligned with `audio.rs` energy detection.
const PCM16_SPEECH_RMS_THRESHOLD: f32 = 0.015;
const OPENROUTER_REFERER: &str = "https://github.com/Zilize/voice-input-desktop";
const OPENROUTER_APP_TITLE: &str = "Voice Input";

#[derive(Debug, Error)]
pub enum AsrError {
    #[error("识别接口地址无效: {0}")]
    InvalidEndpoint(String),
    #[error("识别服务连接失败: {0}")]
    Connect(String),
    #[error("鉴权或协议错误: {0}")]
    Protocol(String),
    #[error("服务端识别失败 ({code}): {message}")]
    TaskFailed { code: String, message: String },
    #[error("等待识别服务响应超时")]
    Timeout,
    #[error("连接已关闭")]
    Closed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AsrResult {
    pub text: String,
    pub usage: ApiUsageMetrics,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AsrSegment {
    pub text: String,
    /// Optional per-segment usage metrics (populated by chunked HTTP STT providers like OpenRouter).
    pub usage: Option<ApiUsageMetrics>,
}

#[async_trait]
pub trait AsrSession: Send + Sync {
    async fn send_audio(&mut self, pcm_16k_mono: Vec<u8>) -> Result<(), AsrError>;

    /// Takes a receiver of finalized speech segments emitted mid-session for streaming injection.
    /// Any segment emitted here is excluded from `finish()`'s trailing text so nothing duplicates.
    fn take_segment_receiver(&mut self) -> Option<mpsc::UnboundedReceiver<AsrSegment>> {
        None
    }

    async fn finish(self: Box<Self>) -> Result<AsrResult, AsrError>;
    async fn abort(self: Box<Self>);
}

#[async_trait]
pub trait AsrProvider: Send + Sync {
    fn provider_kind(&self) -> ApiProvider;
    fn model_name(&self) -> &str;
    async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError>;
    async fn test_connection(&self) -> Result<ApiUsageMetrics, AsrError>;
}

/// Wraps raw signed 16-bit little-endian PCM bytes into a standard 44-byte RIFF/WAVE container.
pub fn encode_pcm16_to_wav(pcm_bytes: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample) / 8;
    let block_align = channels * (bits_per_sample / 8);
    let data_len = pcm_bytes.len().min(u32::MAX as usize - 36) as u32;
    let riff_size = 36u32.saturating_add(data_len);

    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM audio format
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&pcm_bytes[..data_len as usize]);
    out
}

fn pcm16_rms_level(pcm_bytes: &[u8]) -> f32 {
    let mut sum_sq = 0.0f64;
    let mut count = 0usize;
    for chunk in pcm_bytes.chunks_exact(2) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as f64 / 32768.0;
        sum_sq += sample * sample;
        count += 1;
    }
    if count == 0 {
        return 0.0;
    }
    ((sum_sq / count as f64).sqrt() as f32).clamp(0.0, 1.0)
}

// ============================================================================
// Alibaba Cloud Bailian (DashScope) Realtime WebSocket ASR
// ============================================================================

#[derive(Debug, Clone)]
pub struct BailianAsrConfig {
    pub ws_url: String,
    pub api_key: String,
    pub model: String,
    pub connect_timeout: Duration,
    pub finish_timeout: Duration,
}

impl BailianAsrConfig {
    pub fn new(ws_url: String, api_key: String, model: String) -> Self {
        Self {
            ws_url,
            api_key,
            model,
            connect_timeout: Duration::from_secs(10),
            finish_timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BailianRealtimeAsr {
    cfg: BailianAsrConfig,
}

impl BailianRealtimeAsr {
    pub fn new(cfg: BailianAsrConfig) -> Self {
        crate::init_tls_provider();
        Self { cfg }
    }

    fn build_run_task_json(&self, task_id: &str) -> String {
        let mut params = serde_json::Map::new();
        params.insert("format".into(), json!("pcm"));
        params.insert("sample_rate".into(), json!(TARGET_SAMPLE_RATE));
        params.insert("disfluency_removal_enabled".into(), json!(true));
        if self.cfg.model.starts_with("qwen-audio-3.1-asr") {
            params.insert("vad_model".into(), json!("near_meeting_16k"));
        }

        json!({
            "header": {
                "action": "run-task",
                "task_id": task_id,
                "streaming": "duplex"
            },
            "payload": {
                "task_group": "audio",
                "task": "asr",
                "function": "recognition",
                "model": self.cfg.model,
                "parameters": params,
                "input": {}
            }
        })
        .to_string()
    }
}

#[derive(Debug, Deserialize)]
struct ServerEvent {
    header: ServerHeader,
    #[serde(default)]
    payload: Option<ServerPayload>,
}

#[derive(Debug, Deserialize)]
struct ServerHeader {
    event: String,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ServerPayload {
    #[serde(default)]
    output: Option<ServerOutput>,
    #[serde(default)]
    usage: Option<BailianUsagePayload>,
}

#[derive(Debug, Deserialize, Default)]
struct BailianUsagePayload {
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ServerOutput {
    #[serde(default)]
    sentence: Option<SentencePayload>,
}

#[derive(Debug, Deserialize)]
struct SentencePayload {
    #[serde(default)]
    begin_time: Option<i64>,
    #[serde(default)]
    end_time: Option<i64>,
    #[serde(default)]
    sentence_id: Option<i64>,
    #[serde(default)]
    sentence_end: Option<bool>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    heartbeat: Option<bool>,
}

type WsSink = futures_util::stream::SplitSink<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    Message,
>;

struct BailianAsrSession {
    task_id: String,
    sink: WsSink,
    result_rx: oneshot::Receiver<Result<AsrResult, AsrError>>,
    segment_rx: Option<mpsc::UnboundedReceiver<AsrSegment>>,
    streaming_enabled: Arc<AtomicBool>,
    finish_timeout: Duration,
    sent_audio_bytes: u64,
}

#[async_trait]
impl AsrSession for BailianAsrSession {
    async fn send_audio(&mut self, pcm_16k_mono: Vec<u8>) -> Result<(), AsrError> {
        if pcm_16k_mono.is_empty() {
            return Ok(());
        }
        self.sent_audio_bytes = self
            .sent_audio_bytes
            .saturating_add(pcm_16k_mono.len() as u64);
        self.sink
            .send(Message::Binary(pcm_16k_mono.into()))
            .await
            .map_err(|e| AsrError::Connect(e.to_string()))
    }

    fn take_segment_receiver(&mut self) -> Option<mpsc::UnboundedReceiver<AsrSegment>> {
        let rx = self.segment_rx.take()?;
        self.streaming_enabled.store(true, Ordering::Release);
        Some(rx)
    }

    async fn finish(mut self: Box<Self>) -> Result<AsrResult, AsrError> {
        let finish_msg = json!({
            "header": {
                "action": "finish-task",
                "task_id": self.task_id,
                "streaming": "duplex"
            },
            "payload": {
                "input": {}
            }
        })
        .to_string();

        self.sink
            .send(Message::Text(finish_msg.into()))
            .await
            .map_err(|e| AsrError::Connect(e.to_string()))?;

        let result = tokio::time::timeout(self.finish_timeout, self.result_rx)
            .await
            .map_err(|_| AsrError::Timeout)?
            .map_err(|_| AsrError::Closed)?;

        let _ = self.sink.send(Message::Close(None)).await;
        let mut res = result?;
        if res.usage.request_id.is_none() {
            res.usage.request_id = Some(self.task_id);
        }
        if res.usage.audio_seconds.is_none() && self.sent_audio_bytes > 0 {
            let secs = self.sent_audio_bytes as f64 / (f64::from(TARGET_SAMPLE_RATE) * 2.0);
            res.usage.audio_seconds = Some(secs);
            if res.usage.precision == UsagePrecision::Unreported {
                res.usage.precision = UsagePrecision::DurationOnly;
            }
        }
        Ok(res)
    }

    async fn abort(mut self: Box<Self>) {
        let _ = self.sink.send(Message::Close(None)).await;
    }
}

fn apply_bailian_usage(dst: &mut ApiUsageMetrics, src: &BailianUsagePayload) {
    if let Some(d) = src.duration.filter(|v| v.is_finite() && *v >= 0.0) {
        dst.audio_seconds = Some(d);
    }
    let prompt = src.prompt_tokens.or(src.input_tokens);
    let completion = src.completion_tokens.or(src.output_tokens);
    if let Some(p) = prompt {
        dst.prompt_tokens = p;
    }
    if let Some(c) = completion {
        dst.completion_tokens = c;
    }
    if let Some(t) = src.total_tokens {
        dst.total_tokens = t;
    } else if dst.prompt_tokens > 0 || dst.completion_tokens > 0 {
        dst.total_tokens = dst.prompt_tokens.saturating_add(dst.completion_tokens);
    }
    if dst.total_tokens > 0 || dst.prompt_tokens > 0 || dst.completion_tokens > 0 {
        dst.precision = UsagePrecision::Exact;
    } else if dst.audio_seconds.is_some() {
        dst.precision = UsagePrecision::DurationOnly;
    }
}

impl BailianRealtimeAsr {
    async fn open_bailian_session(&self) -> Result<BailianAsrSession, AsrError> {
        let mut req = self
            .cfg
            .ws_url
            .as_str()
            .into_client_request()
            .map_err(|e| AsrError::InvalidEndpoint(e.to_string()))?;

        let auth_val = HeaderValue::from_str(&format!("Bearer {}", self.cfg.api_key.trim()))
            .map_err(|e| AsrError::Protocol(e.to_string()))?;
        req.headers_mut().insert("Authorization", auth_val);

        let (ws_stream, _) = tokio::time::timeout(
            self.cfg.connect_timeout,
            tokio_tungstenite::connect_async(req),
        )
        .await
        .map_err(|_| AsrError::Timeout)?
        .map_err(|e| AsrError::Connect(e.to_string()))?;

        let (mut sink, mut stream) = ws_stream.split();
        let task_id = Uuid::new_v4().simple().to_string();
        let run_task = self.build_run_task_json(&task_id);

        sink.send(Message::Text(run_task.into()))
            .await
            .map_err(|e| AsrError::Connect(e.to_string()))?;

        // Wait for task-started before returning an active session.
        let started = tokio::time::timeout(self.cfg.connect_timeout, async {
            while let Some(msg) = stream.next().await {
                let msg = msg.map_err(|e| AsrError::Connect(e.to_string()))?;
                if let Message::Text(text) = msg {
                    let evt: ServerEvent = serde_json::from_str(&text)
                        .map_err(|e| AsrError::Protocol(e.to_string()))?;
                    match evt.header.event.as_str() {
                        "task-started" => return Ok(()),
                        "task-failed" => {
                            return Err(AsrError::TaskFailed {
                                code: evt.header.error_code.unwrap_or_else(|| "UNKNOWN".into()),
                                message: evt
                                    .header
                                    .error_message
                                    .unwrap_or_else(|| "未知错误".into()),
                            });
                        }
                        _ => {}
                    }
                }
            }
            Err(AsrError::Closed)
        })
        .await
        .map_err(|_| AsrError::Timeout)?;
        started?;

        let (result_tx, result_rx) = oneshot::channel();
        let (segment_tx, segment_rx) = mpsc::unbounded_channel();
        let streaming_enabled = Arc::new(AtomicBool::new(false));
        let streaming_enabled_bg = Arc::clone(&streaming_enabled);
        let task_id_bg = task_id.clone();
        let model_bg = self.cfg.model.clone();
        tokio::spawn(async move {
            let mut sentences: BTreeMap<i64, String> = BTreeMap::new();
            let mut emitted_keys: HashSet<i64> = HashSet::new();
            let mut fallback_idx: i64 = 0;
            let mut usage = ApiUsageMetrics {
                request_id: Some(task_id_bg),
                response_model: Some(model_bg),
                ..Default::default()
            };

            while let Some(item) = stream.next().await {
                match item {
                    Ok(Message::Text(text)) => {
                        let Ok(evt) = serde_json::from_str::<ServerEvent>(&text) else {
                            continue;
                        };
                        if let Some(payload_usage) =
                            evt.payload.as_ref().and_then(|p| p.usage.as_ref())
                        {
                            apply_bailian_usage(&mut usage, payload_usage);
                        }
                        match evt.header.event.as_str() {
                            "result-generated" => {
                                if let Some(sentence) = evt
                                    .payload
                                    .and_then(|p| p.output)
                                    .and_then(|o| o.sentence)
                                {
                                    if sentence.heartbeat == Some(true) {
                                        continue;
                                    }
                                    let trimmed = sentence.text.trim();
                                    if !trimmed.is_empty() {
                                        let is_final = sentence.sentence_end == Some(true)
                                            || sentence.end_time.is_some();
                                        // Deduplicate intermediate updates for the same sentence.
                                        let key = sentence
                                            .sentence_id
                                            .or(sentence.begin_time)
                                            .unwrap_or_else(|| {
                                                if is_final {
                                                    let k = fallback_idx;
                                                    fallback_idx += 1;
                                                    k
                                                } else {
                                                    fallback_idx
                                                }
                                            });
                                        sentences.insert(key, trimmed.to_string());

                                        if is_final
                                            && streaming_enabled_bg.load(Ordering::Acquire)
                                            && !emitted_keys.contains(&key)
                                            && segment_tx
                                                .send(AsrSegment {
                                                    text: trimmed.to_string(),
                                                    usage: None,
                                                })
                                                .is_ok()
                                        {
                                            emitted_keys.insert(key);
                                        }
                                    }
                                }
                            }
                            "task-finished" => {
                                let merged = sentences
                                    .into_iter()
                                    .filter(|(k, _)| !emitted_keys.contains(k))
                                    .map(|(_, v)| v)
                                    .collect::<Vec<_>>()
                                    .join("");
                                let _ = result_tx.send(Ok(AsrResult {
                                    text: merged,
                                    usage,
                                }));
                                return;
                            }
                            "task-failed" => {
                                let _ = result_tx.send(Err(AsrError::TaskFailed {
                                    code: evt
                                        .header
                                        .error_code
                                        .unwrap_or_else(|| "UNKNOWN".into()),
                                    message: evt
                                        .header
                                        .error_message
                                        .unwrap_or_else(|| "未知错误".into()),
                                }));
                                return;
                            }
                            _ => {}
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Err(e) => {
                        let _ = result_tx.send(Err(AsrError::Connect(e.to_string())));
                        return;
                    }
                    _ => {}
                }
            }

            let merged = sentences
                .into_iter()
                .filter(|(k, _)| !emitted_keys.contains(k))
                .map(|(_, v)| v)
                .collect::<Vec<_>>()
                .join("");
            let _ = result_tx.send(Ok(AsrResult {
                text: merged,
                usage,
            }));
        });

        Ok(BailianAsrSession {
            task_id,
            sink,
            result_rx,
            segment_rx: Some(segment_rx),
            streaming_enabled,
            finish_timeout: self.cfg.finish_timeout,
            sent_audio_bytes: 0,
        })
    }
}

#[async_trait]
impl AsrProvider for BailianRealtimeAsr {
    fn provider_kind(&self) -> ApiProvider {
        ApiProvider::Bailian
    }

    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        Ok(Box::new(self.open_bailian_session().await?))
    }

    async fn test_connection(&self) -> Result<ApiUsageMetrics, AsrError> {
        let session = self.open_bailian_session().await?;
        let task_id = session.task_id.clone();
        Box::new(session).abort().await;
        Ok(ApiUsageMetrics {
            request_id: Some(task_id),
            response_model: Some(self.cfg.model.clone()),
            precision: UsagePrecision::Unreported,
            ..Default::default()
        })
    }
}

// ============================================================================
// OpenRouter Unified Speech-to-Text API (POST /api/v1/audio/transcriptions)
// ============================================================================

#[derive(Debug, Clone)]
pub struct OpenRouterAsrConfig {
    pub endpoint_url: String,
    pub api_key: String,
    pub model: String,
    pub timeout: Duration,
}

impl OpenRouterAsrConfig {
    pub fn new(endpoint_url: String, api_key: String, model: String) -> Self {
        Self {
            endpoint_url,
            api_key,
            model,
            timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone)]
pub struct OpenRouterSttAsr {
    cfg: OpenRouterAsrConfig,
    client: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct OpenRouterSttResponse {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    usage: Option<OpenRouterSttUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenRouterSttUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    input_token_details: Option<OpenRouterSttInputTokenDetails>,
    #[serde(default)]
    prompt_tokens_details: Option<OpenRouterSttPromptTokenDetails>,
    #[serde(default)]
    seconds: Option<f64>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    cost: Option<f64>,
    #[serde(default)]
    cost_details: Option<OpenRouterSttCostDetails>,
}

#[derive(Debug, Deserialize)]
struct OpenRouterSttInputTokenDetails {
    #[serde(default)]
    audio_tokens: Option<u64>,
    #[serde(default)]
    cached_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct OpenRouterSttPromptTokenDetails {
    #[serde(default)]
    audio_tokens: Option<u64>,
    #[serde(default)]
    cached_tokens: Option<u64>,
    #[serde(default)]
    cache_write_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct OpenRouterSttCostDetails {
    #[serde(default)]
    upstream_inference_cost: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct OpenRouterErrorEnvelope {
    #[serde(default)]
    error: Option<OpenRouterErrorDetail>,
}

#[derive(Debug, Deserialize)]
struct OpenRouterErrorDetail {
    #[serde(default)]
    message: Option<String>,
}

impl OpenRouterSttAsr {
    pub fn new(cfg: OpenRouterAsrConfig) -> Result<Self, AsrError> {
        crate::init_tls_provider();
        let client = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .build()
            .map_err(|e| AsrError::Connect(e.to_string()))?;
        Ok(Self { cfg, client })
    }

    async fn transcribe_pcm(&self, pcm_16k_mono: &[u8]) -> Result<AsrResult, AsrError> {
        let wav_bytes = encode_pcm16_to_wav(pcm_16k_mono, TARGET_SAMPLE_RATE, 1);
        let measured_secs = pcm_16k_mono.len() as f64 / (f64::from(TARGET_SAMPLE_RATE) * 2.0);
        let b64_audio = base64::engine::general_purpose::STANDARD.encode(wav_bytes);

        let payload = json!({
            "model": self.cfg.model,
            "input_audio": {
                "data": b64_audio,
                "format": "wav"
            }
        });

        let resp = self
            .client
            .post(&self.cfg.endpoint_url)
            .bearer_auth(self.cfg.api_key.trim())
            .header("HTTP-Referer", OPENROUTER_REFERER)
            .header("X-Title", OPENROUTER_APP_TITLE)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    AsrError::Timeout
                } else {
                    AsrError::Connect(e.to_string())
                }
            })?;

        let status = resp.status();
        let header_req_id = resp
            .headers()
            .get("x-request-id")
            .or_else(|| resp.headers().get("x-openrouter-id"))
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let body = resp
            .text()
            .await
            .map_err(|e| AsrError::Connect(e.to_string()))?;

        if !status.is_success() {
            let err_msg = serde_json::from_str::<OpenRouterErrorEnvelope>(&body)
                .ok()
                .and_then(|env| env.error)
                .and_then(|detail| detail.message)
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| body.trim().to_string());
            return Err(AsrError::TaskFailed {
                code: status.as_u16().to_string(),
                message: err_msg,
            });
        }

        let parsed: OpenRouterSttResponse =
            serde_json::from_str(&body).map_err(|e| AsrError::Protocol(e.to_string()))?;

        let mut usage = ApiUsageMetrics {
            request_id: parsed.id.or(header_req_id),
            response_model: parsed.model.or_else(|| Some(self.cfg.model.clone())),
            audio_seconds: parsed
                .duration
                .filter(|v| v.is_finite() && *v >= 0.0)
                .or(if measured_secs > 0.0 {
                    Some(measured_secs)
                } else {
                    None
                }),
            ..Default::default()
        };

        if let Some(u) = parsed.usage {
            usage.prompt_tokens = u.prompt_tokens.or(u.input_tokens).unwrap_or(0);
            usage.completion_tokens = u.completion_tokens.or(u.output_tokens).unwrap_or(0);
            usage.total_tokens = u
                .total_tokens
                .unwrap_or_else(|| usage.prompt_tokens.saturating_add(usage.completion_tokens));
            if let Some(d) = u.prompt_tokens_details {
                usage.cached_tokens = d.cached_tokens.unwrap_or(0);
                usage.cache_write_tokens = d.cache_write_tokens.unwrap_or(0);
                usage.audio_tokens = d.audio_tokens.unwrap_or(0);
            }
            if let Some(d) = u.input_token_details {
                if usage.audio_tokens == 0 {
                    usage.audio_tokens = d.audio_tokens.unwrap_or(0);
                }
                if usage.cached_tokens == 0 {
                    usage.cached_tokens = d.cached_tokens.unwrap_or(0);
                }
            }
            if let Some(sec) = u
                .seconds
                .or(u.duration)
                .filter(|v| v.is_finite() && *v >= 0.0)
            {
                usage.audio_seconds = Some(sec);
            }
            usage.cost_usd = u.cost.filter(|v| v.is_finite() && *v >= 0.0);
            usage.upstream_cost_usd = u
                .cost_details
                .and_then(|d| d.upstream_inference_cost)
                .filter(|v| v.is_finite() && *v >= 0.0);
        }

        usage.precision = if usage.cost_usd.is_some()
            || usage.total_tokens > 0
            || usage.prompt_tokens > 0
            || usage.completion_tokens > 0
            || usage.audio_tokens > 0
        {
            UsagePrecision::Exact
        } else if usage.audio_seconds.is_some() {
            UsagePrecision::DurationOnly
        } else {
            UsagePrecision::Unreported
        };

        Ok(AsrResult {
            text: parsed.text.trim().to_string(),
            usage,
        })
    }
}

struct OpenRouterSttSession {
    provider: OpenRouterSttAsr,
    pcm_buffer: Vec<u8>,
    segment_rx: Option<mpsc::UnboundedReceiver<AsrSegment>>,
    segment_tx: Option<mpsc::UnboundedSender<AsrSegment>>,
    chunk_tx: Option<mpsc::UnboundedSender<Vec<u8>>>,
    worker_task: Option<tokio::task::JoinHandle<()>>,
    has_speech: bool,
    speech_bytes: usize,
    trailing_silence_bytes: usize,
    streaming_active: bool,
}

#[async_trait]
impl AsrSession for OpenRouterSttSession {
    async fn send_audio(&mut self, pcm_16k_mono: Vec<u8>) -> Result<(), AsrError> {
        if pcm_16k_mono.is_empty() {
            return Ok(());
        }
        let remaining = MAX_BUFFERED_PCM_BYTES.saturating_sub(self.pcm_buffer.len());
        if remaining == 0 {
            return Ok(());
        }
        let take = pcm_16k_mono.len().min(remaining);
        let slice = &pcm_16k_mono[..take];
        self.pcm_buffer.extend_from_slice(slice);

        if self.streaming_active {
            let rms = pcm16_rms_level(slice);
            if rms >= PCM16_SPEECH_RMS_THRESHOLD {
                self.has_speech = true;
                self.speech_bytes = self.speech_bytes.saturating_add(slice.len());
                self.trailing_silence_bytes = 0;
            } else if self.has_speech {
                self.trailing_silence_bytes =
                    self.trailing_silence_bytes.saturating_add(slice.len());
            } else if self.pcm_buffer.len() > PCM16_BYTES_PER_SEC {
                // Keep at most 0.5s of leading silence before speech starts to save upload bandwidth.
                let keep = PCM16_BYTES_PER_SEC / 2;
                let drain_len = self.pcm_buffer.len().saturating_sub(keep);
                self.pcm_buffer.drain(..drain_len);
            }

            let pause_flush = self.has_speech
                && self.speech_bytes >= OPENROUTER_MIN_SEGMENT_SPEECH_BYTES
                && self.trailing_silence_bytes >= OPENROUTER_PAUSE_SILENCE_BYTES;
            let max_len_flush = self.has_speech
                && self.speech_bytes >= OPENROUTER_MIN_SEGMENT_SPEECH_BYTES
                && self.pcm_buffer.len() >= OPENROUTER_MAX_SEGMENT_BYTES;

            if pause_flush || max_len_flush {
                let chunk = std::mem::take(&mut self.pcm_buffer);
                self.has_speech = false;
                self.speech_bytes = 0;
                self.trailing_silence_bytes = 0;
                if let Some(tx) = &self.chunk_tx {
                    let _ = tx.send(chunk);
                }
            }
        }
        Ok(())
    }

    fn take_segment_receiver(&mut self) -> Option<mpsc::UnboundedReceiver<AsrSegment>> {
        let rx = self.segment_rx.take()?;
        let Some(seg_tx) = self.segment_tx.take() else {
            return Some(rx);
        };
        let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let provider = self.provider.clone();
        let worker = tokio::spawn(async move {
            while let Some(chunk) = chunk_rx.recv().await {
                if chunk.is_empty() {
                    continue;
                }
                match provider.transcribe_pcm(&chunk).await {
                    Ok(res) if !res.text.trim().is_empty() => {
                        if seg_tx
                            .send(AsrSegment {
                                text: res.text,
                                usage: Some(res.usage),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!("OpenRouter 分段转写失败（跳过该段继续录音）: {err}");
                    }
                }
            }
        });
        self.chunk_tx = Some(chunk_tx);
        self.worker_task = Some(worker);
        self.streaming_active = true;
        Some(rx)
    }

    async fn finish(mut self: Box<Self>) -> Result<AsrResult, AsrError> {
        // Close segment submission channel and wait for in-flight segments to finish in order.
        self.chunk_tx.take();
        if let Some(worker) = self.worker_task.take() {
            let _ = worker.await;
        }
        if self.streaming_active && (!self.has_speech || self.speech_bytes < PCM16_BYTES_PER_SEC / 5) {
            return Ok(AsrResult::default());
        }
        if self.pcm_buffer.is_empty() {
            return Ok(AsrResult::default());
        }
        self.provider.transcribe_pcm(&self.pcm_buffer).await
    }

    async fn abort(mut self: Box<Self>) {
        self.chunk_tx.take();
        if let Some(worker) = self.worker_task.take() {
            worker.abort();
        }
    }
}

#[async_trait]
impl AsrProvider for OpenRouterSttAsr {
    fn provider_kind(&self) -> ApiProvider {
        ApiProvider::OpenRouter
    }

    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        let (segment_tx, segment_rx) = mpsc::unbounded_channel();
        Ok(Box::new(OpenRouterSttSession {
            provider: self.clone(),
            pcm_buffer: Vec::with_capacity(64 * 1024),
            segment_rx: Some(segment_rx),
            segment_tx: Some(segment_tx),
            chunk_tx: None,
            worker_task: None,
            has_speech: false,
            speech_bytes: 0,
            trailing_silence_bytes: 0,
            streaming_active: false,
        }))
    }

    async fn test_connection(&self) -> Result<ApiUsageMetrics, AsrError> {
        // 0.25s silent 16kHz 16-bit mono PCM (~8 KB) validates endpoint, key, and STT model.
        let probe_pcm = vec![0u8; (TARGET_SAMPLE_RATE as usize / 4) * 2];
        let res = self.transcribe_pcm(&probe_pcm).await?;
        Ok(res.usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    #[tokio::test]
    async fn full_duplex_protocol_merges_sentences_and_ignores_heartbeats() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_hdr_async(stream, |req: &Request, resp: Response| {
                let auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert_eq!(auth, "Bearer sk-test-key");
                Ok(resp)
            })
            .await
            .unwrap();

            let (mut tx, mut rx) = ws.split();
            // 1. Expect run-task
            let first = rx.next().await.unwrap().unwrap();
            let v: serde_json::Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
            assert_eq!(v["header"]["action"], "run-task");
            assert_eq!(v["payload"]["model"], "qwen-audio-3.1-asr-flash-message");
            let tid = v["header"]["task_id"].as_str().unwrap().to_string();

            // 2. Reply task-started
            tx.send(Message::Text(
                json!({ "header": { "event": "task-started", "task_id": tid } })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();

            // 3. Receive binary audio chunk
            let bin = rx.next().await.unwrap().unwrap();
            assert!(matches!(bin, Message::Binary(b) if b.len() == 3200));

            // 4. Send intermediate + heartbeat + final sentence 1 + final sentence 2
            tx.send(Message::Text(
                json!({
                    "header": { "event": "result-generated", "task_id": tid },
                    "payload": { "output": { "sentence": { "begin_time": 0, "text": "明天下午三" } } }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            tx.send(Message::Text(
                json!({
                    "header": { "event": "result-generated", "task_id": tid },
                    "payload": { "output": { "sentence": { "begin_time": 0, "text": "忽略心跳", "heartbeat": true } } }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            tx.send(Message::Text(
                json!({
                    "header": { "event": "result-generated", "task_id": tid },
                    "payload": { "output": { "sentence": { "begin_time": 0, "end_time": 1200, "text": "明天下午三点开会，" } } }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // 5. Expect finish-task
            let fin = rx.next().await.unwrap().unwrap();
            let fv: serde_json::Value = serde_json::from_str(fin.to_text().unwrap()).unwrap();
            assert_eq!(fv["header"]["action"], "finish-task");

            tx.send(Message::Text(
                json!({
                    "header": { "event": "result-generated", "task_id": tid },
                    "payload": { "output": { "sentence": { "begin_time": 1300, "end_time": 2400, "text": "不对改成四点。" } } }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            tx.send(Message::Text(
                json!({
                    "header": { "event": "task-finished", "task_id": tid },
                    "payload": { "usage": { "duration": 2.4 } }
                })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        });

        let provider = BailianRealtimeAsr::new(BailianAsrConfig::new(
            format!("ws://{}/api-ws/v1/inference", addr),
            "sk-test-key".into(),
            "qwen-audio-3.1-asr-flash-message".into(),
        ));

        let mut session = provider.open_session().await.unwrap();
        session.send_audio(vec![0u8; 3200]).await.unwrap();
        let res = session.finish().await.unwrap();
        server.await.unwrap();

        assert_eq!(res.text, "明天下午三点开会，不对改成四点。");
        assert_eq!(res.usage.precision, UsagePrecision::DurationOnly);
        assert!((res.usage.audio_seconds.unwrap() - 2.4).abs() < 1e-6);
        assert!(res.usage.request_id.is_some());
    }

    #[tokio::test]
    async fn handshake_task_failed_returns_structured_asr_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let (mut tx, mut rx) = ws.split();
            let _ = rx.next().await;
            tx.send(Message::Text(
                json!({
                    "header": {
                        "event": "task-failed",
                        "error_code": "InvalidParameter",
                        "error_message": "model not enabled"
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        });

        let provider = BailianRealtimeAsr::new(BailianAsrConfig::new(
            format!("ws://{}/api-ws/v1/inference", addr),
            "sk-bad-key".into(),
            "fun-asr-realtime".into(),
        ));

        let err = match provider.open_session().await {
            Ok(_) => panic!("expected handshake to fail"),
            Err(e) => e,
        };
        server.await.unwrap();
        assert!(
            matches!(err, AsrError::TaskFailed { ref code, .. } if code == "InvalidParameter")
        );
    }

    #[test]
    fn run_task_payload_sets_vad_model_only_for_qwen_audio_series() {
        let qwen = BailianRealtimeAsr::new(BailianAsrConfig::new(
            "wss://example.com".into(),
            "sk-1".into(),
            "qwen-audio-3.1-asr-flash-message".into(),
        ));
        let v_qwen: serde_json::Value =
            serde_json::from_str(&qwen.build_run_task_json("t1")).unwrap();
        assert_eq!(
            v_qwen["payload"]["parameters"]["vad_model"],
            "near_meeting_16k"
        );

        let fun = BailianRealtimeAsr::new(BailianAsrConfig::new(
            "wss://example.com".into(),
            "sk-1".into(),
            "fun-asr-realtime".into(),
        ));
        let v_fun: serde_json::Value =
            serde_json::from_str(&fun.build_run_task_json("t2")).unwrap();
        assert!(v_fun["payload"]["parameters"].get("vad_model").is_none());
    }

    #[test]
    fn encode_pcm16_to_wav_produces_valid_hound_readable_wav() {
        let samples: Vec<i16> = vec![0, 1200, -1200, 3400, -3400, 0];
        let mut pcm = Vec::with_capacity(samples.len() * 2);
        for s in &samples {
            pcm.extend_from_slice(&s.to_le_bytes());
        }

        let wav = encode_pcm16_to_wav(&pcm, TARGET_SAMPLE_RATE, 1);
        let mut reader = hound::WavReader::new(Cursor::new(wav)).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.sample_rate, TARGET_SAMPLE_RATE);
        assert_eq!(spec.bits_per_sample, 16);
        let decoded: Vec<i16> = reader.samples::<i16>().map(Result::unwrap).collect();
        assert_eq!(decoded, samples);
    }

    async fn read_full_http_request(sock: &mut tokio::net::TcpStream) -> String {
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        let mut expected_total: Option<usize> = None;

        loop {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            data.extend_from_slice(&buf[..n]);
            if expected_total.is_none() {
                if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
                    let cl = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    expected_total = Some(pos + 4 + cl);
                }
            }
            if let Some(total) = expected_total {
                if data.len() >= total {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&data).to_string()
    }

    #[tokio::test]
    async fn openrouter_stt_encodes_wav_and_parses_transcript() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let req = read_full_http_request(&mut sock).await;
            let lower = req.to_ascii_lowercase();
            assert!(lower.starts_with("post /api/v1/audio/transcriptions "));
            assert!(lower.contains("authorization: bearer sk-or-test-key"));
            assert!(lower.contains("x-title: voice input"));

            let (_, body_str) = req.split_once("\r\n\r\n").unwrap();
            let json_body: serde_json::Value = serde_json::from_str(body_str).unwrap();
            assert_eq!(json_body["model"], "openai/gpt-4o-mini-transcribe");
            assert_eq!(json_body["input_audio"]["format"], "wav");
            let b64 = json_body["input_audio"]["data"].as_str().unwrap();
            let wav = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
            let reader = hound::WavReader::new(Cursor::new(wav)).unwrap();
            assert_eq!(reader.spec().sample_rate, TARGET_SAMPLE_RATE);
            assert_eq!(reader.len(), 1600);

            let resp_body = r#"{"id":"gen-stt-001","model":"openai/gpt-4o-mini-transcribe","text":"你好，这是 OpenRouter 语音转文字测试。","usage":{"input_tokens":48,"output_tokens":18,"total_tokens":66,"input_token_details":{"audio_tokens":40},"seconds":2.5,"cost":0.00018,"cost_details":{"upstream_inference_cost":0.00017}}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let provider = OpenRouterSttAsr::new(OpenRouterAsrConfig::new(
            format!("http://{}/api/v1/audio/transcriptions", addr),
            "sk-or-test-key".into(),
            "openai/gpt-4o-mini-transcribe".into(),
        ))
        .unwrap();

        let mut session = provider.open_session().await.unwrap();
        session.send_audio(vec![0u8; 3200]).await.unwrap();
        let res = session.finish().await.unwrap();
        server.await.unwrap();

        assert_eq!(res.text, "你好，这是 OpenRouter 语音转文字测试。");
        assert_eq!(res.usage.precision, UsagePrecision::Exact);
        assert_eq!(res.usage.request_id.as_deref(), Some("gen-stt-001"));
        assert_eq!(res.usage.prompt_tokens, 48);
        assert_eq!(res.usage.completion_tokens, 18);
        assert_eq!(res.usage.total_tokens, 66);
        assert_eq!(res.usage.audio_tokens, 40);
        assert!((res.usage.audio_seconds.unwrap() - 2.5).abs() < 1e-6);
        assert!((res.usage.cost_usd.unwrap() - 0.00018).abs() < 1e-9);
        assert!((res.usage.upstream_cost_usd.unwrap() - 0.00017).abs() < 1e-9);
    }

    #[tokio::test]
    async fn openrouter_stt_surfaces_structured_error_and_handles_empty_audio() {
        let provider_empty = OpenRouterSttAsr::new(OpenRouterAsrConfig::new(
            "http://127.0.0.1:1/never-called".into(),
            "sk-or-empty".into(),
            "openai/whisper-1".into(),
        ))
        .unwrap();
        let empty_sess = provider_empty.open_session().await.unwrap();
        assert_eq!(empty_sess.finish().await.unwrap().text, "");

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_full_http_request(&mut sock).await;
            let body = r#"{"error":{"code":401,"message":"Invalid API key"}}"#;
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let provider_err = OpenRouterSttAsr::new(OpenRouterAsrConfig::new(
            format!("http://{}/api/v1/audio/transcriptions", addr),
            "sk-or-bad".into(),
            "openai/whisper-1".into(),
        ))
        .unwrap();
        let err = provider_err.test_connection().await.unwrap_err();
        server.await.unwrap();
        assert!(matches!(
            err,
            AsrError::TaskFailed { ref code, ref message } if code == "401" && message == "Invalid API key"
        ));
    }

    #[tokio::test]
    async fn full_duplex_streaming_emits_finalized_segments_without_duplicating_tail() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let (mut tx, mut rx) = ws.split();

            let first = rx.next().await.unwrap().unwrap();
            let v: serde_json::Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
            let tid = v["header"]["task_id"].as_str().unwrap().to_string();

            tx.send(Message::Text(
                json!({ "header": { "event": "task-started", "task_id": tid } })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();

            // Emit finalized sentence 1 while still listening
            tx.send(Message::Text(
                json!({
                    "header": { "event": "result-generated", "task_id": tid },
                    "payload": { "output": { "sentence": { "sentence_id": 1, "begin_time": 0, "end_time": 1200, "sentence_end": true, "text": "第一句话。" } } }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // Emit partial sentence 2 (not finalized yet)
            tx.send(Message::Text(
                json!({
                    "header": { "event": "result-generated", "task_id": tid },
                    "payload": { "output": { "sentence": { "sentence_id": 2, "begin_time": 1300, "text": "第二句尾稿" } } }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

            // Wait for finish-task
            while let Some(Ok(msg)) = rx.next().await {
                if let Message::Text(t) = msg {
                    if t.contains("finish-task") {
                        break;
                    }
                }
            }

            tx.send(Message::Text(
                json!({ "header": { "event": "task-finished", "task_id": tid } })
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        });

        let provider = BailianRealtimeAsr::new(BailianAsrConfig::new(
            format!("ws://{}/api-ws/v1/inference", addr),
            "sk-stream".into(),
            "qwen-audio-3.1-asr-flash-message".into(),
        ));
        let mut session = provider.open_session().await.unwrap();
        let mut seg_rx = session.take_segment_receiver().unwrap();

        let first_seg = tokio::time::timeout(Duration::from_secs(2), seg_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first_seg.text, "第一句话。");

        let tail = session.finish().await.unwrap();
        server.await.unwrap();
        // Only un-emitted tail is returned by finish(); sentence 1 is NOT duplicated.
        assert_eq!(tail.text, "第二句尾稿");
    }

    #[tokio::test]
    async fn openrouter_stt_streams_segments_on_speech_pauses() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for reply in ["第一段内容", "第二段尾句"] {
                let (mut sock, _) = listener.accept().await.unwrap();
                let _ = read_full_http_request(&mut sock).await;
                let body = format!(
                    r#"{{"id":"gen-seg","model":"openai/gpt-4o-mini-transcribe","text":"{reply}"}}"#
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let provider = OpenRouterSttAsr::new(OpenRouterAsrConfig::new(
            format!("http://{}/api/v1/audio/transcriptions", addr),
            "sk-or-seg".into(),
            "openai/gpt-4o-mini-transcribe".into(),
        ))
        .unwrap();

        let mut session = provider.open_session().await.unwrap();
        let mut seg_rx = session.take_segment_receiver().unwrap();

        // Loud 0.5s speech chunk (amplitude ~10000 -> RMS ~0.30) + 1.0s silence triggers segment 1.
        let loud_chunk: Vec<u8> = std::iter::repeat_n(10_000i16.to_le_bytes(), 8000)
            .flatten()
            .collect();
        let silent_chunk = vec![0u8; PCM16_BYTES_PER_SEC];
        session.send_audio(loud_chunk.clone()).await.unwrap();
        session.send_audio(silent_chunk).await.unwrap();

        let seg1 = tokio::time::timeout(Duration::from_secs(2), seg_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(seg1.text, "第一段内容");

        // Second utterance without pause -> flushed on finish()
        session.send_audio(loud_chunk).await.unwrap();
        let tail = session.finish().await.unwrap();
        server.await.unwrap();
        assert_eq!(tail.text, "第二段尾句");
    }
}
