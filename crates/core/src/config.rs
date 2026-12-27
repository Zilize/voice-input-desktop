use reqwest::Url;
use serde::{Deserialize, Serialize};

pub const DEFAULT_BAILIAN_BASE_URL: &str = "https://dashscope.aliyuncs.com/compatible-mode/v1";
pub const BAILIAN_SINGAPORE_BASE_URL: &str =
    "https://dashscope-intl.aliyuncs.com/compatible-mode/v1";
pub const DEFAULT_OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";

pub const DEFAULT_BAILIAN_ASR_MODEL: &str = "qwen-audio-3.1-asr-flash-message";
pub const DEFAULT_BAILIAN_POLISH_MODEL: &str = "qwen3.8-flash";

pub const DEFAULT_OPENROUTER_ASR_MODEL: &str = "openai/gpt-4o-mini-transcribe";
pub const DEFAULT_OPENROUTER_POLISH_MODEL: &str = "openai/gpt-4o-mini";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApiProvider {
    #[default]
    Bailian,
    OpenRouter,
}

impl ApiProvider {
    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Bailian => DEFAULT_BAILIAN_BASE_URL,
            Self::OpenRouter => DEFAULT_OPENROUTER_BASE_URL,
        }
    }

    pub fn default_asr_model(self) -> &'static str {
        match self {
            Self::Bailian => DEFAULT_BAILIAN_ASR_MODEL,
            Self::OpenRouter => DEFAULT_OPENROUTER_ASR_MODEL,
        }
    }

    pub fn default_polish_model(self) -> &'static str {
        match self {
            Self::Bailian => DEFAULT_BAILIAN_POLISH_MODEL,
            Self::OpenRouter => DEFAULT_OPENROUTER_POLISH_MODEL,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Bailian => "阿里云百炼",
            Self::OpenRouter => "OpenRouter",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AudioSourceConfig {
    Microphone {
        #[serde(default)]
        device_name: Option<String>,
    },
    Simulator {
        wav_path: String,
    },
}

impl Default for AudioSourceConfig {
    fn default() -> Self {
        Self::Microphone { device_name: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyPreset {
    #[default]
    AltSpace,
    RightAlt,
    RightCtrl,
    CtrlShiftSpace,
}

impl HotkeyPreset {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::AltSpace => "Alt + Space",
            Self::RightAlt => "右 Alt（短按）",
            Self::RightCtrl => "右 Ctrl（短按）",
            Self::CtrlShiftSpace => "Ctrl + Shift + Space",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub provider: ApiProvider,
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub custom_ws_url: Option<String>,
    #[serde(default = "default_asr_model")]
    pub asr_model: String,
    #[serde(default = "default_polish_model")]
    pub polish_model: String,
    #[serde(default)]
    pub hotkey: HotkeyPreset,
    #[serde(default)]
    pub audio_source: AudioSourceConfig,
    #[serde(default = "default_silence_timeout_secs")]
    pub silence_timeout_secs: u64,
    #[serde(default)]
    pub service_enabled: bool,
    #[serde(default)]
    pub settings_always_on_top: bool,
}

fn default_base_url() -> String {
    DEFAULT_BAILIAN_BASE_URL.to_string()
}

fn default_asr_model() -> String {
    DEFAULT_BAILIAN_ASR_MODEL.to_string()
}

fn default_polish_model() -> String {
    DEFAULT_BAILIAN_POLISH_MODEL.to_string()
}

fn default_silence_timeout_secs() -> u64 {
    20
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            provider: ApiProvider::Bailian,
            base_url: default_base_url(),
            api_key: String::new(),
            custom_ws_url: None,
            asr_model: default_asr_model(),
            polish_model: default_polish_model(),
            hotkey: HotkeyPreset::AltSpace,
            audio_source: AudioSourceConfig::default(),
            silence_timeout_secs: default_silence_timeout_secs(),
            service_enabled: false,
            settings_always_on_top: false,
        }
    }
}

fn parse_http_url(raw: &str) -> Option<Url> {
    let parsed = Url::parse(raw.trim()).ok()?;
    match parsed.scheme() {
        "http" | "https" if parsed.host_str().is_some() => Some(parsed),
        _ => None,
    }
}

fn parse_ws_url(raw: &str) -> Option<Url> {
    let parsed = Url::parse(raw.trim()).ok()?;
    match parsed.scheme() {
        "ws" | "wss" if parsed.host_str().is_some() => Some(parsed),
        _ => None,
    }
}

fn has_non_empty_path(url: &Url) -> bool {
    let p = url.path().trim_matches('/');
    !p.is_empty()
}

impl AppConfig {
    pub fn effective_base_url(&self) -> String {
        let trimmed = self.base_url.trim();
        if trimmed.is_empty() {
            self.provider.default_base_url().to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn is_configured(&self) -> bool {
        if self.api_key.trim().is_empty() {
            return false;
        }
        let has_asr = match self.provider {
            ApiProvider::Bailian => self.bailian_ws_url().is_some(),
            ApiProvider::OpenRouter => self.openrouter_transcriptions_url().is_some(),
        };
        has_asr && self.chat_completions_url().is_some()
    }

    pub fn can_activate(&self) -> bool {
        self.is_configured() && self.service_enabled
    }

    /// Derives the DashScope realtime WebSocket endpoint from `custom_ws_url` or `base_url`.
    /// Official DashScope convention: `wss://{base_url.host}/api-ws/v1/inference`.
    pub fn bailian_ws_url(&self) -> Option<String> {
        if let Some(custom) = self
            .custom_ws_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return parse_ws_url(custom).map(|u| u.to_string());
        }

        let base_raw = self.effective_base_url();
        let parsed = Url::parse(base_raw.trim()).ok()?;
        let host = parsed.host_str()?;
        let ws_scheme = match parsed.scheme() {
            "https" | "wss" => "wss",
            "http" | "ws" => "ws",
            _ => return None,
        };
        let authority = match parsed.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        Some(format!("{ws_scheme}://{authority}/api-ws/v1/inference"))
    }

    /// Derives the OpenRouter (or OpenAI-compatible) STT endpoint: `POST {base_url}/audio/transcriptions`.
    pub fn openrouter_transcriptions_url(&self) -> Option<String> {
        let base_raw = self.effective_base_url();
        let parsed = parse_http_url(&base_raw)?;
        let trimmed = base_raw.trim().trim_end_matches('/');

        if trimmed.ends_with("/audio/transcriptions") {
            return Some(trimmed.to_string());
        }
        if !has_non_empty_path(&parsed) {
            return Some(format!("{trimmed}/api/v1/audio/transcriptions"));
        }
        Some(format!("{trimmed}/audio/transcriptions"))
    }

    /// Derives the OpenRouter API key usage/quota inspection endpoint: `GET {base_url}/key`.
    pub fn openrouter_key_url(&self) -> Option<String> {
        let base_raw = self.effective_base_url();
        let parsed = parse_http_url(&base_raw)?;
        let trimmed = base_raw.trim().trim_end_matches('/');

        if trimmed.ends_with("/key") {
            return Some(trimmed.to_string());
        }
        if !has_non_empty_path(&parsed) {
            return Some(format!("{trimmed}/api/v1/key"));
        }
        Some(format!("{trimmed}/key"))
    }

    /// Derives the OpenAI-compatible chat completions endpoint for polishing.
    pub fn chat_completions_url(&self) -> Option<String> {
        let base_raw = self.effective_base_url();
        let parsed = parse_http_url(&base_raw)?;
        let trimmed = base_raw.trim().trim_end_matches('/');

        if trimmed.ends_with("/chat/completions") {
            return Some(trimmed.to_string());
        }

        match self.provider {
            ApiProvider::Bailian => {
                if !has_non_empty_path(&parsed) {
                    return Some(format!("{trimmed}/compatible-mode/v1/chat/completions"));
                }
                if let Some(root) = trimmed.strip_suffix("/api/v1") {
                    return Some(format!("{root}/compatible-mode/v1/chat/completions"));
                }
                Some(format!("{trimmed}/chat/completions"))
            }
            ApiProvider::OpenRouter => {
                if !has_non_empty_path(&parsed) {
                    return Some(format!("{trimmed}/api/v1/chat/completions"));
                }
                Some(format!("{trimmed}/chat/completions"))
            }
        }
    }

    pub fn masked_api_key(&self) -> String {
        mask_secret(&self.api_key)
    }
}

pub fn mask_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "*".repeat(chars.len());
    }
    let prefix: String = chars[..4].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{}••••{}", prefix, suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_default_bailian_urls_from_base_url_without_workspace_id() {
        let cfg = AppConfig {
            provider: ApiProvider::Bailian,
            base_url: DEFAULT_BAILIAN_BASE_URL.into(),
            api_key: "sk-1234567890abcdef".into(),
            service_enabled: true,
            ..Default::default()
        };
        assert!(cfg.is_configured());
        assert!(cfg.can_activate());
        assert_eq!(
            cfg.bailian_ws_url().as_deref(),
            Some("wss://dashscope.aliyuncs.com/api-ws/v1/inference")
        );
        assert_eq!(
            cfg.chat_completions_url().as_deref(),
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions")
        );
        assert_eq!(cfg.masked_api_key(), "sk-1••••cdef");
    }

    #[test]
    fn supports_bailian_dedicated_domain_singapore_and_native_api_v1_base_url() {
        let dedicated = AppConfig {
            provider: ApiProvider::Bailian,
            base_url: "https://llm-abc123.cn-beijing.maas.aliyuncs.com/compatible-mode/v1/".into(),
            api_key: "sk-test-key-001".into(),
            ..Default::default()
        };
        assert_eq!(
            dedicated.bailian_ws_url().as_deref(),
            Some("wss://llm-abc123.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference")
        );
        assert_eq!(
            dedicated.chat_completions_url().as_deref(),
            Some("https://llm-abc123.cn-beijing.maas.aliyuncs.com/compatible-mode/v1/chat/completions")
        );

        let native_base = AppConfig {
            provider: ApiProvider::Bailian,
            base_url: "https://dashscope-intl.aliyuncs.com/api/v1".into(),
            api_key: "sk-short".into(),
            ..Default::default()
        };
        assert_eq!(
            native_base.bailian_ws_url().as_deref(),
            Some("wss://dashscope-intl.aliyuncs.com/api-ws/v1/inference")
        );
        assert_eq!(
            native_base.chat_completions_url().as_deref(),
            Some("https://dashscope-intl.aliyuncs.com/compatible-mode/v1/chat/completions")
        );
        assert_eq!(native_base.masked_api_key(), "********");

        let bare_host = AppConfig {
            provider: ApiProvider::Bailian,
            base_url: "https://dashscope.aliyuncs.com".into(),
            api_key: "sk-bare-host-key".into(),
            ..Default::default()
        };
        assert_eq!(
            bare_host.chat_completions_url().as_deref(),
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions")
        );
    }

    #[test]
    fn builds_openrouter_stt_and_chat_urls() {
        let cfg = AppConfig {
            provider: ApiProvider::OpenRouter,
            base_url: DEFAULT_OPENROUTER_BASE_URL.into(),
            api_key: "sk-or-v1-1234567890abcd".into(),
            asr_model: DEFAULT_OPENROUTER_ASR_MODEL.into(),
            polish_model: DEFAULT_OPENROUTER_POLISH_MODEL.into(),
            service_enabled: true,
            ..Default::default()
        };
        assert!(cfg.is_configured());
        assert_eq!(
            cfg.openrouter_transcriptions_url().as_deref(),
            Some("https://openrouter.ai/api/v1/audio/transcriptions")
        );
        assert_eq!(
            cfg.chat_completions_url().as_deref(),
            Some("https://openrouter.ai/api/v1/chat/completions")
        );
        assert_eq!(
            cfg.openrouter_key_url().as_deref(),
            Some("https://openrouter.ai/api/v1/key")
        );

        let bare = AppConfig {
            provider: ApiProvider::OpenRouter,
            base_url: "https://openrouter.ai".into(),
            api_key: "sk-or-v1-test".into(),
            ..Default::default()
        };
        assert_eq!(
            bare.openrouter_transcriptions_url().as_deref(),
            Some("https://openrouter.ai/api/v1/audio/transcriptions")
        );
        assert_eq!(
            bare.chat_completions_url().as_deref(),
            Some("https://openrouter.ai/api/v1/chat/completions")
        );
        assert_eq!(
            bare.openrouter_key_url().as_deref(),
            Some("https://openrouter.ai/api/v1/key")
        );
    }

    #[test]
    fn unconfigured_or_invalid_url_cannot_activate() {
        let no_key = AppConfig {
            service_enabled: true,
            ..Default::default()
        };
        assert!(!no_key.is_configured());
        assert!(!no_key.can_activate());

        let bad_url = AppConfig {
            provider: ApiProvider::OpenRouter,
            base_url: "not-a-valid-url".into(),
            api_key: "sk-or-v1-12345678".into(),
            service_enabled: true,
            ..Default::default()
        };
        assert!(!bad_url.is_configured());
        assert!(!bad_url.can_activate());
    }

    #[test]
    fn supports_local_http_and_custom_ws_override() {
        let custom = AppConfig {
            provider: ApiProvider::Bailian,
            base_url: "http://127.0.0.1:9000/v1/".into(),
            api_key: "sk-1234567890".into(),
            custom_ws_url: Some("ws://127.0.0.1:9001/ws".into()),
            ..Default::default()
        };
        assert!(custom.is_configured());
        assert_eq!(
            custom.bailian_ws_url().as_deref(),
            Some("ws://127.0.0.1:9001/ws")
        );
        assert_eq!(
            custom.chat_completions_url().as_deref(),
            Some("http://127.0.0.1:9000/v1/chat/completions")
        );
    }
}
