use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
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

#[derive(Debug, Error)]
pub enum AsrError {
    #[error("百炼流式接口地址无效: {0}")]
    InvalidEndpoint(String),
    #[error("WebSocket 连接失败: {0}")]
    Connect(String),
    #[error("鉴权或协议错误: {0}")]
    Protocol(String),
    #[error("服务端识别失败 ({code}): {message}")]
    TaskFailed { code: String, message: String },
    #[error("等待百炼流式响应超时")]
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
