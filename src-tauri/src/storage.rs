use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use voice_input_core::config::{ApiProvider, AppConfig, DEFAULT_BAILIAN_POLISH_MODEL};

#[derive(Debug, Serialize, Deserialize)]
struct PersistedConfig {
    #[serde(flatten)]
    config: AppConfig,
    #[serde(default)]
    api_key_dpapi: Option<String>,
}

pub fn config_file_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "voiceinput", "VoiceInput") {
        dirs.config_dir().join("config.json")
    } else {
        PathBuf::from("voice-input-config.json")
    }
}

pub fn audit_file_path() -> PathBuf {
    if let Some(dirs) = ProjectDirs::from("com", "voiceinput", "VoiceInput") {
        dirs.config_dir().join("token_audit.jsonl")
    } else {
        PathBuf::from("voice-input-token-audit.jsonl")
    }
}

pub fn load_config() -> AppConfig {
    load_config_from_path(&config_file_path())
}

pub fn load_config_from_path(path: &Path) -> AppConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return AppConfig::default();
    };
    let Ok(mut persisted) = serde_json::from_str::<PersistedConfig>(&raw) else {
        return AppConfig::default();
    };

    if persisted.config.api_key.is_empty() {
        if let Some(encoded) = persisted.api_key_dpapi.as_deref() {
            if let Some(plain) = unprotect_secret(encoded) {
                persisted.config.api_key = plain;
            }
        }
    }
    if persisted.config.base_url.trim().is_empty() {
        persisted.config.base_url = persisted.config.provider.default_base_url().to_string();
    }
    // Smoothly migrate retired legacy polish model IDs (e.g. Bailian retired qwen-turbo on 2026-10-10).
    let polish_lower = persisted.config.polish_model.trim().to_ascii_lowercase();
    match persisted.config.provider {
        ApiProvider::Bailian if polish_lower == "qwen-turbo" || polish_lower == "qwen-turbo-latest" => {
            persisted.config.polish_model = DEFAULT_BAILIAN_POLISH_MODEL.to_string();
        }
        ApiProvider::OpenRouter if polish_lower == "qwen/qwen-turbo" => {
            persisted.config.polish_model = "qwen/qwen3.8-flash".to_string();
        }
        _ => {}
    }
    persisted.config
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    save_config_to_path(&config_file_path(), cfg)
}

pub fn save_config_to_path(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }

    let mut clean = cfg.clone();
    let protected = if !clean.api_key.trim().is_empty() {
        protect_secret(clean.api_key.trim())
    } else {
        None
    };

    // Never leave plaintext API key on disk when DPAPI encryption succeeds.
    if protected.is_some() {
        clean.api_key.clear();
    }

    let persisted = PersistedConfig {
        config: clean,
        api_key_dpapi: protected,
    };

    let json = serde_json::to_string_pretty(&persisted)
        .map_err(|e| format!("序列化配置失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("写入配置文件失败: {e}"))
}

#[cfg(target_os = "windows")]
fn protect_secret(plain: &str) -> Option<String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut input = plain.as_bytes().to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok.is_err() || out_blob.pbData.is_null() {
        return None;
    }

    let cipher = unsafe {
        std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
    };
    unsafe {
        let _ = LocalFree(HLOCAL(out_blob.pbData.cast()));
    }
    Some(base64::engine::general_purpose::STANDARD.encode(cipher))
}

#[cfg(target_os = "windows")]
fn unprotect_secret(encoded: &str) -> Option<String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut cipher = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok.is_err() || out_blob.pbData.is_null() {
        return None;
    }

    let plain = unsafe {
        std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
    };
    unsafe {
        let _ = LocalFree(HLOCAL(out_blob.pbData.cast()));
    }
    String::from_utf8(plain).ok()
}

#[cfg(not(target_os = "windows"))]
fn protect_secret(plain: &str) -> Option<String> {
    Some(base64::engine::general_purpose::STANDARD.encode(plain.as_bytes()))
}

#[cfg(not(target_os = "windows"))]
fn unprotect_secret(encoded: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use voice_input_core::config::{ApiProvider, DEFAULT_BAILIAN_BASE_URL, DEFAULT_OPENROUTER_BASE_URL};

    #[test]
    fn save_and_load_encrypts_api_key_without_plaintext_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");

        let secret = "sk-dpapi-roundtrip-secret-key-2026";
        let original = AppConfig {
            provider: ApiProvider::OpenRouter,
            base_url: DEFAULT_OPENROUTER_BASE_URL.into(),
            api_key: secret.into(),
            service_enabled: true,
            ..Default::default()
        };

        save_config_to_path(&cfg_path, &original).unwrap();

        let raw_on_disk = fs::read_to_string(&cfg_path).unwrap();
        assert!(
            !raw_on_disk.contains(secret),
            "配置文件落盘内容不应包含明文 API Key"
        );
        let parsed: serde_json::Value = serde_json::from_str(&raw_on_disk).unwrap();
        assert_eq!(parsed["api_key"], "");
        let dpapi_blob = parsed["api_key_dpapi"].as_str().unwrap();
        assert!(!dpapi_blob.is_empty());

        #[cfg(target_os = "windows")]
        {
            let plain_b64 = base64::engine::general_purpose::STANDARD.encode(secret.as_bytes());
            assert_ne!(
                dpapi_blob, plain_b64,
                "Windows 下必须使用 DPAPI CryptProtectData 加密而非明文 Base64"
            );
        }

        let loaded = load_config_from_path(&cfg_path);
        assert_eq!(loaded.api_key, secret);
        assert_eq!(loaded.provider, ApiProvider::OpenRouter);
        assert_eq!(loaded.base_url, DEFAULT_OPENROUTER_BASE_URL);
        assert!(loaded.service_enabled);
    }

    #[test]
    fn corrupted_dpapi_ciphertext_recovers_safely() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("broken.json");
        fs::write(
            &cfg_path,
            r#"{"provider":"bailian","base_url":"https://dashscope.aliyuncs.com/compatible-mode/v1","api_key":"","api_key_dpapi":"!!!not-valid-dpapi!!!"}"#,
        )
        .unwrap();

        let loaded = load_config_from_path(&cfg_path);
        assert_eq!(loaded.provider, ApiProvider::Bailian);
        assert_eq!(loaded.base_url, DEFAULT_BAILIAN_BASE_URL);
        assert!(loaded.api_key.is_empty());
    }

    #[test]
    fn legacy_workspace_id_config_migrates_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("legacy.json");
        fs::write(
            &cfg_path,
            r#"{"region":"beijing","workspace_id":"llm-legacy","api_key":"","service_enabled":true}"#,
        )
        .unwrap();

        let loaded = load_config_from_path(&cfg_path);
        assert_eq!(loaded.provider, ApiProvider::Bailian);
        assert_eq!(loaded.base_url, DEFAULT_BAILIAN_BASE_URL);
        assert!(loaded.service_enabled);
    }
}
