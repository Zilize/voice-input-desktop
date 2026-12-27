use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use thiserror::Error;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::audio::TARGET_SAMPLE_RATE;

/// Upper bound for buffered PCM audio in batch STT sessions (~10 min @ 16kHz 16-bit mono).
const MAX_BUFFERED_PCM_BYTES: usize = 20 * 1024 * 1024;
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

#[async_trait]
pub trait AsrSession: Send + Sync {
    async fn send_audio(&mut self, pcm_16k_mono: Vec<u8>) -> Result<(), AsrError>;
    async fn finish(self: Box<Self>) -> Result<String, AsrError>;
    async fn abort(self: Box<Self>);
}

#[async_trait]
pub trait AsrProvider: Send + Sync {
    async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError>;
    async fn test_connection(&self) -> Result<(), AsrError>;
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
    result_rx: oneshot::Receiver<Result<String, AsrError>>,
    finish_timeout: Duration,
}

#[async_trait]
impl AsrSession for BailianAsrSession {
    async fn send_audio(&mut self, pcm_16k_mono: Vec<u8>) -> Result<(), AsrError> {
        if pcm_16k_mono.is_empty() {
            return Ok(());
        }
        self.sink
            .send(Message::Binary(pcm_16k_mono.into()))
            .await
            .map_err(|e| AsrError::Connect(e.to_string()))
    }

    async fn finish(mut self: Box<Self>) -> Result<String, AsrError> {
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
        result
    }

    async fn abort(mut self: Box<Self>) {
        let _ = self.sink.send(Message::Close(None)).await;
    }
}

#[async_trait]
impl AsrProvider for BailianRealtimeAsr {
    async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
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
        tokio::spawn(async move {
            let mut sentences: BTreeMap<i64, String> = BTreeMap::new();
            let mut fallback_idx: i64 = 0;

            while let Some(item) = stream.next().await {
                match item {
                    Ok(Message::Text(text)) => {
                        let Ok(evt) = serde_json::from_str::<ServerEvent>(&text) else {
                            continue;
                        };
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
                                        // Deduplicate intermediate updates for the same sentence.
                                        let key = sentence
                                            .sentence_id
                                            .or(sentence.begin_time)
                                            .unwrap_or_else(|| {
                                                if sentence.end_time.is_some() {
                                                    let k = fallback_idx;
                                                    fallback_idx += 1;
                                                    k
                                                } else {
                                                    fallback_idx
                                                }
                                            });
                                        sentences.insert(key, trimmed.to_string());
                                    }
                                }
                            }
                            "task-finished" => {
                                let merged = sentences
                                    .into_values()
                                    .collect::<Vec<_>>()
                                    .join("");
                                let _ = result_tx.send(Ok(merged));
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

            let merged = sentences.into_values().collect::<Vec<_>>().join("");
            let _ = result_tx.send(Ok(merged));
        });

        Ok(Box::new(BailianAsrSession {
            task_id,
            sink,
            result_rx,
            finish_timeout: self.cfg.finish_timeout,
        }))
    }

    async fn test_connection(&self) -> Result<(), AsrError> {
        let session = self.open_session().await?;
        session.abort().await;
        Ok(())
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
    text: String,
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

    async fn transcribe_pcm(&self, pcm_16k_mono: &[u8]) -> Result<String, AsrError> {
        let wav_bytes = encode_pcm16_to_wav(pcm_16k_mono, TARGET_SAMPLE_RATE, 1);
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
        Ok(parsed.text.trim().to_string())
    }
}

struct OpenRouterSttSession {
    provider: OpenRouterSttAsr,
    pcm_buffer: Vec<u8>,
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
        self.pcm_buffer.extend_from_slice(&pcm_16k_mono[..take]);
        Ok(())
    }

    async fn finish(self: Box<Self>) -> Result<String, AsrError> {
        if self.pcm_buffer.is_empty() {
            return Ok(String::new());
        }
        self.provider.transcribe_pcm(&self.pcm_buffer).await
    }

    async fn abort(self: Box<Self>) {
        // Drop local PCM buffer without performing any network request.
    }
}

#[async_trait]
impl AsrProvider for OpenRouterSttAsr {
    async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        Ok(Box::new(OpenRouterSttSession {
            provider: self.clone(),
            pcm_buffer: Vec::with_capacity(64 * 1024),
        }))
    }

    async fn test_connection(&self) -> Result<(), AsrError> {
        // 0.25s silent 16kHz 16-bit mono PCM (~8 KB) validates endpoint, key, and STT model.
        let probe_pcm = vec![0u8; (TARGET_SAMPLE_RATE as usize / 4) * 2];
        let _ = self.transcribe_pcm(&probe_pcm).await?;
        Ok(())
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
                json!({ "header": { "event": "task-finished", "task_id": tid } })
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
        let text = session.finish().await.unwrap();
        server.await.unwrap();

        assert_eq!(text, "明天下午三点开会，不对改成四点。");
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

            let resp_body = r#"{"text":"你好，这是 OpenRouter 语音转文字测试。"}"#;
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
        let text = session.finish().await.unwrap();
        server.await.unwrap();

        assert_eq!(text, "你好，这是 OpenRouter 语音转文字测试。");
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
        assert_eq!(empty_sess.finish().await.unwrap(), "");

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
}
