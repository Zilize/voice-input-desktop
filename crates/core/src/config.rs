use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BailianRegion {
    #[default]
    Beijing,
    Singapore,
}

impl BailianRegion {
    pub fn host_suffix(self) -> &'static str {
        match self {
            Self::Beijing => "cn-beijing.maas.aliyuncs.com",
            Self::Singapore => "ap-southeast-1.maas.aliyuncs.com",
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
    pub region: BailianRegion,
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub custom_ws_url: Option<String>,
    #[serde(default)]
    pub custom_llm_base_url: Option<String>,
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
}

fn default_asr_model() -> String {
    "qwen-audio-3.1-asr-flash-message".to_string()
}

fn default_polish_model() -> String {
    "qwen-turbo".to_string()
}

fn default_silence_timeout_secs() -> u64 {
    20
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            region: BailianRegion::Beijing,
            workspace_id: String::new(),
            api_key: String::new(),
            custom_ws_url: None,
            custom_llm_base_url: None,
            asr_model: default_asr_model(),
            polish_model: default_polish_model(),
            hotkey: HotkeyPreset::AltSpace,
            audio_source: AudioSourceConfig::default(),
            silence_timeout_secs: default_silence_timeout_secs(),
            service_enabled: false,
        }
    }
}

impl AppConfig {
    pub fn is_configured(&self) -> bool {
        let has_key = !self.api_key.trim().is_empty();
        let has_endpoint = !self.workspace_id.trim().is_empty()
            || (self
                .custom_ws_url
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
                && self
                    .custom_llm_base_url
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false));
        has_key && has_endpoint
    }

    pub fn can_activate(&self) -> bool {
        self.is_configured() && self.service_enabled
    }

    pub fn ws_url(&self) -> Option<String> {
        if let Some(url) = self.custom_ws_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(url.to_string());
        }
        let ws_id = self.workspace_id.trim();
        if ws_id.is_empty() {
            return None;
        }
        Some(format!(
            "wss://{}.{}/api-ws/v1/inference",
            ws_id,
            self.region.host_suffix()
        ))
    }

    pub fn llm_chat_completions_url(&self) -> Option<String> {
        if let Some(base) = self
            .custom_llm_base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let trimmed = base.trim_end_matches('/');
            if trimmed.ends_with("/chat/completions") {
                return Some(trimmed.to_string());
            }
            return Some(format!("{}/chat/completions", trimmed));
        }
        let ws_id = self.workspace_id.trim();
        if ws_id.is_empty() {
            return None;
        }
        Some(format!(
            "https://{}.{}/compatible-mode/v1/chat/completions",
            ws_id,
            self.region.host_suffix()
        ))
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
    fn builds_official_bailian_urls() {
        let cfg = AppConfig {
            region: BailianRegion::Beijing,
            workspace_id: "llm-abc123".into(),
            api_key: "sk-1234567890abcdef".into(),
            service_enabled: true,
            ..Default::default()
        };
        assert!(cfg.is_configured());
        assert!(cfg.can_activate());
        assert_eq!(
            cfg.ws_url().as_deref(),
            Some("wss://llm-abc123.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference")
        );
        assert_eq!(
            cfg.llm_chat_completions_url().as_deref(),
            Some("https://llm-abc123.cn-beijing.maas.aliyuncs.com/compatible-mode/v1/chat/completions")
        );
        assert_eq!(cfg.masked_api_key(), "sk-1••••cdef");
    }

    #[test]
    fn unconfigured_cannot_activate() {
        let cfg = AppConfig {
            service_enabled: true,
            ..Default::default()
        };
        assert!(!cfg.is_configured());
        assert!(!cfg.can_activate());
    }

    #[test]
    fn builds_singapore_and_custom_override_urls() {
        let sg = AppConfig {
            region: BailianRegion::Singapore,
            workspace_id: "llm-sg999".into(),
            api_key: "sk-short".into(),
            ..Default::default()
        };
        assert_eq!(
            sg.ws_url().as_deref(),
            Some("wss://llm-sg999.ap-southeast-1.maas.aliyuncs.com/api-ws/v1/inference")
        );
        assert_eq!(sg.masked_api_key(), "********");

        let custom = AppConfig {
            api_key: "sk-1234567890".into(),
            custom_ws_url: Some("ws://127.0.0.1:9000/ws".into()),
            custom_llm_base_url: Some("http://127.0.0.1:9000/v1/".into()),
            ..Default::default()
        };
        assert!(custom.is_configured());
        assert_eq!(custom.ws_url().as_deref(), Some("ws://127.0.0.1:9000/ws"));
        assert_eq!(
            custom.llm_chat_completions_url().as_deref(),
            Some("http://127.0.0.1:9000/v1/chat/completions")
        );
    }
}
