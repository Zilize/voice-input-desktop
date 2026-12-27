use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::audit::{ApiUsageMetrics, UsagePrecision};
use crate::config::ApiProvider;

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

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PolishResult {
    pub text: String,
    pub usage: ApiUsageMetrics,
}

#[async_trait]
pub trait TextPolisher: Send + Sync {
    fn provider_kind(&self) -> ApiProvider;
    fn model_name(&self) -> &str;
    async fn polish(&self, raw_text: &str) -> Result<PolishResult, PolishError>;
    async fn test_connection(&self) -> Result<ApiUsageMetrics, PolishError>;
}

#[derive(Debug, Clone)]
pub struct OpenAiPolishConfig {
    pub provider: ApiProvider,
    pub endpoint_url: String,
    pub api_key: String,
    pub model: String,
    pub timeout: Duration,
    pub send_openrouter_headers: bool,
}

impl OpenAiPolishConfig {
    pub fn new(endpoint_url: String, api_key: String, model: String) -> Self {
        let inferred_provider = if endpoint_url.to_ascii_lowercase().contains("openrouter.ai") {
            ApiProvider::OpenRouter
        } else {
            ApiProvider::Bailian
        };
        Self {
            provider: inferred_provider,
            endpoint_url,
            api_key,
            model,
            timeout: Duration::from_secs(8),
            send_openrouter_headers: inferred_provider == ApiProvider::OpenRouter,
        }
    }

    pub fn with_provider(mut self, provider: ApiProvider) -> Self {
        self.provider = provider;
        if provider == ApiProvider::OpenRouter {
            self.send_openrouter_headers = true;
        }
        self
    }

    pub fn with_openrouter_headers(mut self, enabled: bool) -> Self {
        self.send_openrouter_headers = enabled;
        if enabled {
            self.provider = ApiProvider::OpenRouter;
        }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<ChatUsageOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable_thinking: Option<bool>,
}

#[derive(Serialize)]
struct ChatUsageOption {
    include: bool,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatResponse {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: Option<ChatUsage>,
}

#[derive(Deserialize)]
struct ChatUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens_details: Option<ChatPromptTokensDetails>,
    #[serde(default)]
    completion_tokens_details: Option<ChatCompletionTokensDetails>,
    #[serde(default)]
    cost: Option<f64>,
    #[serde(default)]
    cost_details: Option<ChatCostDetails>,
}

#[derive(Deserialize)]
struct ChatPromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
    #[serde(default)]
    cache_write_tokens: Option<u64>,
    #[serde(default)]
    audio_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct ChatCompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct ChatCostDetails {
    #[serde(default)]
    upstream_inference_cost: Option<f64>,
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

    fn usage_request_option(&self) -> Option<ChatUsageOption> {
        if self.cfg.send_openrouter_headers {
            Some(ChatUsageOption { include: true })
        } else {
            None
        }
    }

    fn enable_thinking_option(&self) -> Option<bool> {
        if self.cfg.provider == ApiProvider::Bailian
            && self
                .cfg
                .model
                .to_ascii_lowercase()
                .starts_with("qwen3")
        {
            Some(false)
        } else {
            None
        }
    }

    fn extract_usage(
        &self,
        parsed: &ChatResponse,
        header_req_id: Option<String>,
    ) -> ApiUsageMetrics {
        let mut usage = ApiUsageMetrics {
            request_id: parsed.id.clone().or(header_req_id),
            response_model: parsed
                .model
                .clone()
                .or_else(|| Some(self.cfg.model.clone())),
            ..Default::default()
        };

        if let Some(u) = &parsed.usage {
            usage.prompt_tokens = u.prompt_tokens.unwrap_or(0);
            usage.completion_tokens = u.completion_tokens.unwrap_or(0);
            usage.total_tokens = u
                .total_tokens
                .unwrap_or_else(|| usage.prompt_tokens.saturating_add(usage.completion_tokens));
            if let Some(d) = &u.prompt_tokens_details {
                usage.cached_tokens = d.cached_tokens.unwrap_or(0);
                usage.cache_write_tokens = d.cache_write_tokens.unwrap_or(0);
                usage.audio_tokens = d.audio_tokens.unwrap_or(0);
            }
            if let Some(d) = &u.completion_tokens_details {
                usage.reasoning_tokens = d.reasoning_tokens.unwrap_or(0);
            }
            usage.cost_usd = u.cost.filter(|v| v.is_finite() && *v >= 0.0);
            usage.upstream_cost_usd = u
                .cost_details
                .as_ref()
                .and_then(|d| d.upstream_inference_cost)
                .filter(|v| v.is_finite() && *v >= 0.0);
        }

        usage.precision = if usage.cost_usd.is_some()
            || usage.total_tokens > 0
            || usage.prompt_tokens > 0
            || usage.completion_tokens > 0
        {
            UsagePrecision::Exact
        } else {
            UsagePrecision::Unreported
        };

        usage
    }
}

#[async_trait]
impl TextPolisher for OpenAiCompatiblePolisher {
    fn provider_kind(&self) -> ApiProvider {
        self.cfg.provider
    }

    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    async fn polish(&self, raw_text: &str) -> Result<PolishResult, PolishError> {
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return Ok(PolishResult::default());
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
            usage: self.usage_request_option(),
            enable_thinking: self.enable_thinking_option(),
        };

        let resp = self
            .build_post()
            .json(&payload)
            .send()
            .await
            .map_err(|e| PolishError::Http(e.to_string()))?;

        let status = resp.status();
        let header_req_id = resp
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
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
        let usage = self.extract_usage(&parsed, header_req_id);
        let text = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| PolishError::InvalidResponse("模型返回内容为空".into()))?;

        Ok(PolishResult { text, usage })
    }

    async fn test_connection(&self) -> Result<ApiUsageMetrics, PolishError> {
        let payload = ChatRequest {
            model: &self.cfg.model,
            temperature: 0.0,
            max_tokens: 16,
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
            usage: self.usage_request_option(),
            enable_thinking: self.enable_thinking_option(),
        };

        let resp = self
            .build_post()
            .json(&payload)
            .send()
            .await
            .map_err(|e| PolishError::Http(e.to_string()))?;

        let status = resp.status();
        let header_req_id = resp
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(PolishError::ApiStatus {
                status: status.as_u16(),
                body,
            });
        }
        let usage = match serde_json::from_str::<ChatResponse>(&body) {
            Ok(parsed) => self.extract_usage(&parsed, header_req_id),
            Err(_) => ApiUsageMetrics {
                request_id: header_req_id,
                response_model: Some(self.cfg.model.clone()),
                ..Default::default()
            },
        };
        Ok(usage)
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
            assert!(req.contains("qwen3.8-flash"));
            assert!(req.contains("\"enable_thinking\":false"));

            let body = r#"{"id":"chatcmpl-bailian-1","model":"qwen3.8-flash","choices":[{"message":{"content":"明天下午四点开会。"}}],"usage":{"prompt_tokens":185,"completion_tokens":12,"total_tokens":197,"prompt_tokens_details":{"cached_tokens":64}}}"#;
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
            "qwen3.8-flash".into(),
        ))
        .unwrap();

        let out = polisher.polish("嗯那个明天下午三点不对四点开会").await.unwrap();
        server.await.unwrap();
        assert_eq!(out.text, "明天下午四点开会。");
        assert_eq!(out.usage.precision, UsagePrecision::Exact);
        assert_eq!(out.usage.prompt_tokens, 185);
        assert_eq!(out.usage.completion_tokens, 12);
        assert_eq!(out.usage.total_tokens, 197);
        assert_eq!(out.usage.cached_tokens, 64);
        assert_eq!(out.usage.request_id.as_deref(), Some("chatcmpl-bailian-1"));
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
            assert!(req.contains("\"usage\":{\"include\":true}"));

            let body = r#"{"id":"gen-or-99","model":"openai/gpt-4o-mini-2024-07-18","choices":[{"message":{"content":"OK"}}],"usage":{"prompt_tokens":14,"completion_tokens":2,"total_tokens":16,"completion_tokens_details":{"reasoning_tokens":0},"cost":0.0000042,"cost_details":{"upstream_inference_cost":0.000004}}}"#;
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

        let usage = polisher.test_connection().await.unwrap();
        server.await.unwrap();
        assert_eq!(usage.precision, UsagePrecision::Exact);
        assert_eq!(usage.total_tokens, 16);
        assert_eq!(
            usage.response_model.as_deref(),
            Some("openai/gpt-4o-mini-2024-07-18")
        );
        assert!((usage.cost_usd.unwrap() - 0.0000042).abs() < 1e-10);
        assert!((usage.upstream_cost_usd.unwrap() - 0.000004).abs() < 1e-10);
    }

    #[tokio::test]
    async fn empty_text_short_circuits_without_network() {
        let polisher = OpenAiCompatiblePolisher::new(OpenAiPolishConfig::new(
            "http://127.0.0.1:1/never-called".into(),
            "sk-test".into(),
            "qwen-turbo".into(),
        ))
        .unwrap();
        assert_eq!(polisher.polish("   ").await.unwrap().text, "");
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
