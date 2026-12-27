use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const OPENROUTER_REFERER: &str = "https://github.com/Zilize/voice-input-desktop";
const OPENROUTER_APP_TITLE: &str = "Voice Input";

pub const POLISH_SYSTEM_PROMPT: &str = "\
你是一个桌面语音输入法的书面语整理助手。你的任务是将用户的口语语音转写文本整理为清晰、自然、可直接发送或写入文档的书面表达。
严格遵守以下规则：
1. 删除“嗯、啊、那个、就是、然后呢”等无意义口语填充词与重复词。
2. 识别并合并说话人的中途自我纠正（例如“明天三点，不对四点开会”整理为“明天四点开会”）。
3. 补全准确的标点符号，长段内容合理分段；规范常见英文术语大小写（如 API、GitHub、Windows）及中英文间距。
4. 绝对忠实于原意：严禁回答用户的话、严禁扩写或编造原话没有的信息。
5. 只输出整理后的最终文本，不要包含任何解释、引号或前缀。";

#[derive(Debug, Error)]
pub enum PolishError {
    #[error("润色请求失败: {0}")]
    Http(String),
    #[error("润色接口返回异常 ({status}): {body}")]
    ApiStatus { status: u16, body: String },
    #[error("润色接口响应解析失败: {0}")]
    InvalidResponse(String),
}

#[async_trait]
pub trait TextPolisher: Send + Sync {
    async fn polish(&self, raw_text: &str) -> Result<String, PolishError>;
    async fn test_connection(&self) -> Result<(), PolishError>;
}

#[derive(Debug, Clone)]
pub struct OpenAiPolishConfig {
    pub endpoint_url: String,
    pub api_key: String,
    pub model: String,
    pub timeout: Duration,
    pub send_openrouter_headers: bool,
}

impl OpenAiPolishConfig {
    pub fn new(endpoint_url: String, api_key: String, model: String) -> Self {
        Self {
            endpoint_url,
            api_key,
            model,
            timeout: Duration::from_secs(8),
            send_openrouter_headers: false,
        }
    }

    pub fn with_openrouter_headers(mut self, enabled: bool) -> Self {
        self.send_openrouter_headers = enabled;
        self
    }
}

pub type BailianPolishConfig = OpenAiPolishConfig;

#[derive(Debug, Clone)]
pub struct OpenAiCompatiblePolisher {
    cfg: OpenAiPolishConfig,
    client: reqwest::Client,
}

pub type BailianQwenPolisher = OpenAiCompatiblePolisher;

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    temperature: f32,
    max_tokens: u32,
    messages: [ChatMessage<'a>; 2],
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatChoiceMessage,
}

#[derive(Deserialize)]
struct ChatChoiceMessage {
    #[serde(default)]
    content: Option<String>,
}

impl OpenAiCompatiblePolisher {
    pub fn new(cfg: OpenAiPolishConfig) -> Result<Self, PolishError> {
        crate::init_tls_provider();
        let client = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .build()
            .map_err(|e| PolishError::Http(e.to_string()))?;
        Ok(Self { cfg, client })
    }

    fn build_post(&self) -> reqwest::RequestBuilder {
        let mut req = self
            .client
            .post(&self.cfg.endpoint_url)
            .bearer_auth(self.cfg.api_key.trim());
        if self.cfg.send_openrouter_headers {
            req = req
                .header("HTTP-Referer", OPENROUTER_REFERER)
                .header("X-Title", OPENROUTER_APP_TITLE);
        }
        req
    }
}

#[async_trait]
impl TextPolisher for OpenAiCompatiblePolisher {
    async fn polish(&self, raw_text: &str) -> Result<String, PolishError> {
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }

        let payload = ChatRequest {
            model: &self.cfg.model,
            temperature: 0.1,
            max_tokens: 1024,
            messages: [
                ChatMessage {
                    role: "system",
                    content: POLISH_SYSTEM_PROMPT,
                },
                ChatMessage {
                    role: "user",
                    content: trimmed,
                },
            ],
        };

        let resp = self
            .build_post()
            .json(&payload)
            .send()
            .await
            .map_err(|e| PolishError::Http(e.to_string()))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| PolishError::Http(e.to_string()))?;

        if !status.is_success() {
            return Err(PolishError::ApiStatus {
                status: status.as_u16(),
                body,
            });
        }

        let parsed: ChatResponse = serde_json::from_str(&body)
            .map_err(|e| PolishError::InvalidResponse(e.to_string()))?;
        let text = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| PolishError::InvalidResponse("模型返回内容为空".into()))?;

        Ok(text)
    }

    async fn test_connection(&self) -> Result<(), PolishError> {
        let payload = ChatRequest {
            model: &self.cfg.model,
            temperature: 0.0,
            max_tokens: 8,
            messages: [
                ChatMessage {
                    role: "system",
                    content: "Reply OK.",
                },
                ChatMessage {
                    role: "user",
                    content: "ping",
                },
            ],
        };

        let resp = self
            .build_post()
            .json(&payload)
            .send()
            .await
            .map_err(|e| PolishError::Http(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(PolishError::ApiStatus {
                status: status.as_u16(),
                body,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn polishes_spoken_text_via_openai_compatible_endpoint() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-test-key"));
            assert!(req.contains("qwen-turbo"));

            let body = r#"{"choices":[{"message":{"content":"明天下午四点开会。"}}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let polisher = OpenAiCompatiblePolisher::new(OpenAiPolishConfig::new(
            format!("http://{}/compatible-mode/v1/chat/completions", addr),
            "sk-test-key".into(),
            "qwen-turbo".into(),
        ))
        .unwrap();

        let out = polisher.polish("嗯那个明天下午三点不对四点开会").await.unwrap();
        server.await.unwrap();
        assert_eq!(out, "明天下午四点开会。");
    }

    #[tokio::test]
    async fn openrouter_mode_attaches_attribution_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            assert!(req.contains("x-title: voice input"));
            assert!(req.contains("http-referer: https://github.com/zilize/voice-input-desktop"));

            let body = r#"{"choices":[{"message":{"content":"OK"}}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let polisher = OpenAiCompatiblePolisher::new(
            OpenAiPolishConfig::new(
                format!("http://{}/api/v1/chat/completions", addr),
                "sk-or-test".into(),
                "openai/gpt-4o-mini".into(),
            )
            .with_openrouter_headers(true),
        )
        .unwrap();

        polisher.test_connection().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn empty_text_short_circuits_without_network() {
        let polisher = OpenAiCompatiblePolisher::new(OpenAiPolishConfig::new(
            "http://127.0.0.1:1/never-called".into(),
            "sk-test".into(),
            "qwen-turbo".into(),
        ))
        .unwrap();
        assert_eq!(polisher.polish("   ").await.unwrap(), "");
    }

    #[tokio::test]
    async fn non_2xx_response_returns_api_status_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = r#"{"error":{"message":"invalid_api_key"}}"#;
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let polisher = OpenAiCompatiblePolisher::new(OpenAiPolishConfig::new(
            format!("http://{}/compatible-mode/v1/chat/completions", addr),
            "sk-invalid".into(),
            "qwen-turbo".into(),
        ))
        .unwrap();

        let err = polisher.polish("测试润色").await.unwrap_err();
        server.await.unwrap();
        assert!(matches!(err, PolishError::ApiStatus { status: 401, .. }));
    }
}
