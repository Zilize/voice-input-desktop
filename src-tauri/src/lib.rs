mod mic;
mod platform;
mod storage;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tokio::sync::{mpsc, Mutex};
use voice_input_core::asr::{
    AsrProvider, BailianAsrConfig, BailianRealtimeAsr, OpenRouterAsrConfig, OpenRouterSttAsr,
};
use voice_input_core::audio::{AudioSource, WavSimulatorSource};
use voice_input_core::audit::{
    fetch_openrouter_key_usage, new_session_id, ApiUsageMetrics, AuditQuery, AuditReport,
    AuditStage, AuditStatus, AuditTrigger, OpenRouterKeyUsage, TokenAuditEntry, TokenAuditLedger,
};
use voice_input_core::config::{ApiProvider, AppConfig, AudioSourceConfig, HotkeyPreset};
use voice_input_core::polisher::{OpenAiCompatiblePolisher, OpenAiPolishConfig, TextPolisher};
use voice_input_core::state_machine::{
    OrbUiEvent, RuntimeDeps, SessionCoordinator, SessionState, TranscriptRecord,
};

use crate::mic::{list_input_devices, MicrophoneAudioSource};
use crate::platform::{
    configure_orb_window, create_platform_injector, get_foreground_window, hide_orb_window,
    show_orb_no_activate, start_hotkey_hook, HotkeyEvent, HotkeyHandle,
};

#[derive(Debug, Clone, Serialize)]
pub struct PublicConfigView {
    pub provider: ApiProvider,
    pub base_url: String,
    pub api_key_masked: String,
    pub has_api_key: bool,
    pub custom_ws_url: Option<String>,
    pub asr_model: String,
    pub polish_model: String,
    pub hotkey: HotkeyPreset,
    pub audio_source: AudioSourceConfig,
    pub silence_timeout_secs: u64,
    pub service_enabled: bool,
    pub is_configured: bool,
    pub settings_always_on_top: bool,
    pub default_demo_wav: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveConfigPayload {
    pub provider: ApiProvider,
    pub base_url: String,
    /// Empty string keeps the existing saved API key unchanged when provider stays the same.
    pub api_key: String,
    pub custom_ws_url: Option<String>,
    pub asr_model: String,
    pub polish_model: String,
    pub hotkey: HotkeyPreset,
    pub audio_source: AudioSourceConfig,
    pub silence_timeout_secs: u64,
    pub service_enabled: bool,
    #[serde(default)]
    pub settings_always_on_top: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppStatusPayload {
    pub state: SessionState,
    pub is_configured: bool,
    pub service_enabled: bool,
}

struct AppRuntime {
    config: Mutex<AppConfig>,
    coordinator: Arc<SessionCoordinator>,
    hotkey_handle: StdMutex<Option<HotkeyHandle>>,
    orb_hiding_token: Arc<AtomicBool>,
    default_demo_wav: String,
    recent_records: Arc<StdMutex<Vec<TranscriptRecord>>>,
    audit_ledger: Arc<TokenAuditLedger>,
}

fn record_audit_entry(ledger: &TokenAuditLedger, app: &AppHandle, entry: TokenAuditEntry) {
    if let Err(err) = ledger.record(entry.clone()) {
        tracing::warn!("写入 Token 审计记录失败: {err}");
    }
    let _ = app.emit("app:audit-updated", &entry);
}

fn resolve_default_demo_wav(app: &AppHandle) -> String {
    if let Ok(res_dir) = app.path().resource_dir() {
        let candidate = res_dir.join("demo_speech_16k_mono.wav");
        if candidate.exists() {
            return candidate.to_string_lossy().to_string();
        }
        let nested = res_dir.join("samples").join("demo_speech_16k_mono.wav");
        if nested.exists() {
            return nested.to_string_lossy().to_string();
        }
    }
    let dev_candidate = PathBuf::from("samples").join("demo_speech_16k_mono.wav");
    if dev_candidate.exists() {
        return dev_candidate.to_string_lossy().to_string();
    }
    let parent_candidate = PathBuf::from("../samples").join("demo_speech_16k_mono.wav");
    if parent_candidate.exists() {
        return parent_candidate.to_string_lossy().to_string();
    }
    "samples/demo_speech_16k_mono.wav".to_string()
}

fn to_public_view(cfg: &AppConfig, default_demo_wav: &str) -> PublicConfigView {
    PublicConfigView {
        provider: cfg.provider,
        base_url: cfg.effective_base_url(),
        api_key_masked: cfg.masked_api_key(),
        has_api_key: !cfg.api_key.trim().is_empty(),
        custom_ws_url: cfg.custom_ws_url.clone(),
        asr_model: cfg.asr_model.clone(),
        polish_model: cfg.polish_model.clone(),
        hotkey: cfg.hotkey,
        audio_source: cfg.audio_source.clone(),
        silence_timeout_secs: cfg.silence_timeout_secs,
        service_enabled: cfg.service_enabled,
        is_configured: cfg.is_configured(),
        settings_always_on_top: cfg.settings_always_on_top,
        default_demo_wav: default_demo_wav.to_string(),
    }
}

fn normalized_base_url(provider: ApiProvider, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        provider.default_base_url().to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalized_model(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn build_asr_provider(cfg: &AppConfig) -> Option<Arc<dyn AsrProvider>> {
    match cfg.provider {
        ApiProvider::Bailian => {
            let ws_url = cfg.bailian_ws_url()?;
            Some(Arc::new(BailianRealtimeAsr::new(BailianAsrConfig::new(
                ws_url,
                cfg.api_key.clone(),
                cfg.asr_model.clone(),
            ))))
        }
        ApiProvider::OpenRouter => {
            let stt_url = cfg.openrouter_transcriptions_url()?;
            let provider = OpenRouterSttAsr::new(OpenRouterAsrConfig::new(
                stt_url,
                cfg.api_key.clone(),
                cfg.asr_model.clone(),
            ))
            .ok()?;
            Some(Arc::new(provider))
        }
    }
}

fn build_polisher(cfg: &AppConfig) -> Option<Arc<dyn TextPolisher>> {
    let llm_url = cfg.chat_completions_url()?;
    let polish_cfg =
        OpenAiPolishConfig::new(llm_url, cfg.api_key.clone(), cfg.polish_model.clone())
            .with_provider(cfg.provider)
            .with_openrouter_headers(cfg.provider == ApiProvider::OpenRouter);
    let polisher = OpenAiCompatiblePolisher::new(polish_cfg).ok()?;
    Some(Arc::new(polisher))
}

fn build_runtime_deps(cfg: &AppConfig, default_demo_wav: &str) -> Option<RuntimeDeps> {
    if !cfg.is_configured() {
        return None;
    }

    let audio_source: Arc<dyn AudioSource> = match &cfg.audio_source {
        AudioSourceConfig::Microphone { device_name } => {
            Arc::new(MicrophoneAudioSource::new(device_name.clone()))
        }
        AudioSourceConfig::Simulator { wav_path } => {
            let effective = if wav_path.trim().is_empty() {
                default_demo_wav.to_string()
            } else {
                wav_path.clone()
            };
            Arc::new(WavSimulatorSource::new(effective))
        }
    };

    let asr_provider = build_asr_provider(cfg)?;
    let polisher = build_polisher(cfg)?;

    Some(RuntimeDeps {
        audio_source,
        asr_provider,
        polisher,
        injector: create_platform_injector(),
        silence_timeout: Duration::from_secs(cfg.silence_timeout_secs.max(5)),
    })
}

async fn apply_config_to_runtime(runtime: &AppRuntime, app: &AppHandle, cfg: &AppConfig) {
    let deps = build_runtime_deps(cfg, &runtime.default_demo_wav);
    runtime.coordinator.configure(deps, cfg.service_enabled).await;
    if let Ok(guard) = runtime.hotkey_handle.lock() {
        if let Some(handle) = guard.as_ref() {
            handle.set_preset(cfg.hotkey);
        }
    }
    let state = runtime.coordinator.current_state().await;
    let _ = app.emit(
        "app:config-status",
        AppStatusPayload {
            state,
            is_configured: cfg.is_configured(),
            service_enabled: cfg.service_enabled,
        },
    );
}

#[tauri::command]
async fn get_config(state: State<'_, Arc<AppRuntime>>) -> Result<PublicConfigView, String> {
    let cfg = state.config.lock().await;
    Ok(to_public_view(&cfg, &state.default_demo_wav))
}

#[tauri::command]
async fn save_config(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    payload: SaveConfigPayload,
) -> Result<PublicConfigView, String> {
    let mut cfg = state.config.lock().await;
    let provider_changed = cfg.provider != payload.provider;
    cfg.provider = payload.provider;
    cfg.base_url = normalized_base_url(payload.provider, &payload.base_url);

    let incoming_key = payload.api_key.trim();
    if !incoming_key.is_empty() {
        cfg.api_key = incoming_key.to_string();
    } else if provider_changed {
        // Prevent silently reusing another provider's API key after switching providers.
        cfg.api_key.clear();
    }

    cfg.custom_ws_url = match payload.provider {
        ApiProvider::Bailian => payload
            .custom_ws_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        ApiProvider::OpenRouter => None,
    };
    cfg.asr_model = normalized_model(&payload.asr_model, payload.provider.default_asr_model());
    cfg.polish_model = normalized_model(
        &payload.polish_model,
        payload.provider.default_polish_model(),
    );
    cfg.hotkey = payload.hotkey;
    cfg.audio_source = payload.audio_source;
    cfg.silence_timeout_secs = payload.silence_timeout_secs.clamp(5, 120);
    // Do not allow enabling service until required credentials are configured.
    cfg.service_enabled = payload.service_enabled && cfg.is_configured();
    if let Some(always_on_top) = payload.settings_always_on_top {
        cfg.settings_always_on_top = always_on_top;
        if let Some(win) = app.get_webview_window("settings") {
            let _ = win.set_always_on_top(always_on_top);
        }
    }

    storage::save_config(&cfg)?;
    apply_config_to_runtime(&state, &app, &cfg).await;
    Ok(to_public_view(&cfg, &state.default_demo_wav))
}

#[tauri::command]
async fn test_api_connection(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    payload: SaveConfigPayload,
) -> Result<ConnectionTestResult, String> {
    let (existing_provider, existing_key) = {
        let guard = state.config.lock().await;
        (guard.provider, guard.api_key.clone())
    };
    let effective_key = if !payload.api_key.trim().is_empty() {
        payload.api_key.trim().to_string()
    } else if existing_provider == payload.provider {
        existing_key
    } else {
        String::new()
    };

    let candidate = AppConfig {
        provider: payload.provider,
        base_url: normalized_base_url(payload.provider, &payload.base_url),
        api_key: effective_key,
        custom_ws_url: match payload.provider {
            ApiProvider::Bailian => payload
                .custom_ws_url
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            ApiProvider::OpenRouter => None,
        },
        asr_model: normalized_model(&payload.asr_model, payload.provider.default_asr_model()),
        polish_model: normalized_model(
            &payload.polish_model,
            payload.provider.default_polish_model(),
        ),
        hotkey: payload.hotkey,
        audio_source: payload.audio_source,
        silence_timeout_secs: payload.silence_timeout_secs,
        service_enabled: false,
        settings_always_on_top: false,
    };

    if candidate.api_key.trim().is_empty() {
        return Ok(ConnectionTestResult {
            ok: false,
            message: format!("请先填写 {} API Key", candidate.provider.display_name()),
        });
    }

    if !candidate.is_configured() {
        return Ok(ConnectionTestResult {
            ok: false,
            message: "Base URL 或自定义 WebSocket 地址格式无效".into(),
        });
    }

    let Some(asr) = build_asr_provider(&candidate) else {
        return Ok(ConnectionTestResult {
            ok: false,
            message: "语音识别接口地址无效".into(),
        });
    };
    let test_session_id = new_session_id();
    let asr_started = Instant::now();
    match asr.test_connection().await {
        Ok(usage) => {
            record_audit_entry(
                &state.audit_ledger,
                &app,
                TokenAuditEntry::from_call(
                    test_session_id.clone(),
                    asr.provider_kind(),
                    asr.model_name().to_string(),
                    AuditStage::Asr,
                    AuditTrigger::ConnectionTest,
                    AuditStatus::Success,
                    asr_started.elapsed().as_millis() as u64,
                    usage,
                    None,
                ),
            );
        }
        Err(e) => {
            record_audit_entry(
                &state.audit_ledger,
                &app,
                TokenAuditEntry::from_call(
                    test_session_id,
                    asr.provider_kind(),
                    asr.model_name().to_string(),
                    AuditStage::Asr,
                    AuditTrigger::ConnectionTest,
                    AuditStatus::Error,
                    asr_started.elapsed().as_millis() as u64,
                    ApiUsageMetrics::default(),
                    Some(e.to_string()),
                ),
            );
            return Ok(ConnectionTestResult {
                ok: false,
                message: format!("{} 语音识别连接失败：{e}", candidate.provider.display_name()),
            });
        }
    }

    let Some(polisher) = build_polisher(&candidate) else {
        return Ok(ConnectionTestResult {
            ok: false,
            message: "润色接口地址无效".into(),
        });
    };
    let polish_started = Instant::now();
    match polisher.test_connection().await {
        Ok(usage) => {
            record_audit_entry(
                &state.audit_ledger,
                &app,
                TokenAuditEntry::from_call(
                    test_session_id,
                    polisher.provider_kind(),
                    polisher.model_name().to_string(),
                    AuditStage::Polish,
                    AuditTrigger::ConnectionTest,
                    AuditStatus::Success,
                    polish_started.elapsed().as_millis() as u64,
                    usage,
                    None,
                ),
            );
        }
        Err(e) => {
            record_audit_entry(
                &state.audit_ledger,
                &app,
                TokenAuditEntry::from_call(
                    test_session_id,
                    polisher.provider_kind(),
                    polisher.model_name().to_string(),
                    AuditStage::Polish,
                    AuditTrigger::ConnectionTest,
                    AuditStatus::Error,
                    polish_started.elapsed().as_millis() as u64,
                    ApiUsageMetrics::default(),
                    Some(e.to_string()),
                ),
            );
            return Ok(ConnectionTestResult {
                ok: false,
                message: format!("语音识别已通，但润色接口校验失败：{e}"),
            });
        }
    }

    Ok(ConnectionTestResult {
        ok: true,
        message: format!(
            "连接正常：{} 识别与润色接口均已就绪",
            candidate.provider.display_name()
        ),
    })
}

#[tauri::command]
async fn list_audio_devices() -> Result<Vec<String>, String> {
    Ok(list_input_devices())
}

#[tauri::command]
async fn get_app_status(state: State<'_, Arc<AppRuntime>>) -> Result<AppStatusPayload, String> {
    let cfg = state.config.lock().await;
    let s = state.coordinator.current_state().await;
    Ok(AppStatusPayload {
        state: s,
        is_configured: cfg.is_configured(),
        service_enabled: cfg.service_enabled,
    })
}

#[tauri::command]
async fn set_service_enabled(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    enabled: bool,
) -> Result<PublicConfigView, String> {
    let mut cfg = state.config.lock().await;
    if enabled && !cfg.is_configured() {
        return Err("请先配置 API Key 后再启用".into());
    }
    cfg.service_enabled = enabled;
    storage::save_config(&cfg)?;
    state.coordinator.set_enabled(enabled).await;
    let s = state.coordinator.current_state().await;
    let _ = app.emit(
        "app:config-status",
        AppStatusPayload {
            state: s,
            is_configured: cfg.is_configured(),
            service_enabled: cfg.service_enabled,
        },
    );
    Ok(to_public_view(&cfg, &state.default_demo_wav))
}

#[tauri::command]
async fn set_settings_always_on_top(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    enabled: bool,
) -> Result<PublicConfigView, String> {
    let mut cfg = state.config.lock().await;
    cfg.settings_always_on_top = enabled;
    if let Some(win) = app.get_webview_window("settings") {
        win.set_always_on_top(enabled)
            .map_err(|e| format!("设置窗口置顶失败：{e}"))?;
    }
    storage::save_config(&cfg)?;
    Ok(to_public_view(&cfg, &state.default_demo_wav))
}

#[tauri::command]
async fn get_recent_records(
    state: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<TranscriptRecord>, String> {
    let guard = state
        .recent_records
        .lock()
        .map_err(|_| "读取记录失败".to_string())?;
    Ok(guard.clone())
}

#[tauri::command]
async fn get_token_audit_report(
    state: State<'_, Arc<AppRuntime>>,
    query: Option<AuditQuery>,
) -> Result<AuditReport, String> {
    state.audit_ledger.query(&query.unwrap_or_default())
}

#[tauri::command]
async fn export_token_audit(
    state: State<'_, Arc<AppRuntime>>,
    query: Option<AuditQuery>,
    format: String,
) -> Result<String, String> {
    let q = query.unwrap_or_default();
    match format.trim().to_ascii_lowercase().as_str() {
        "csv" => state.audit_ledger.export_csv(&q),
        "json" => state.audit_ledger.export_json(&q),
        other => Err(format!("不支持的导出格式: {other}")),
    }
}

#[tauri::command]
async fn clear_token_audit(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
) -> Result<(), String> {
    state.audit_ledger.clear()?;
    let _ = app.emit("app:audit-updated", serde_json::json!({ "cleared": true }));
    Ok(())
}

#[tauri::command]
async fn get_openrouter_key_usage(
    state: State<'_, Arc<AppRuntime>>,
) -> Result<OpenRouterKeyUsage, String> {
    let (provider, api_key, key_url) = {
        let cfg = state.config.lock().await;
        (cfg.provider, cfg.api_key.clone(), cfg.openrouter_key_url())
    };
    if provider != ApiProvider::OpenRouter {
        return Err("当前服务商不是 OpenRouter，无法查询 OpenRouter Key 额度".into());
    }
    if api_key.trim().is_empty() {
        return Err("请先配置 OpenRouter API Key".into());
    }
    let Some(url) = key_url else {
        return Err("OpenRouter Base URL 格式无效".into());
    };
    fetch_openrouter_key_usage(&url, &api_key).await
}

/// Called by the Orb frontend once its CSS fade-out transition finishes so the native window
/// never disappears abruptly mid-animation.
#[tauri::command]
async fn orb_fade_out_done(app: AppHandle, state: State<'_, Arc<AppRuntime>>) -> Result<(), String> {
    if state.orb_hiding_token.swap(false, Ordering::AcqRel) {
        if let Some(orb) = app.get_webview_window("orb") {
            hide_orb_window(&orb);
        }
    }
    Ok(())
}

/// Helper command to preview the Orb fade-in, ripple animation, and fade-out directly from Settings.
#[tauri::command]
async fn preview_orb_ui(app: AppHandle, state: State<'_, Arc<AppRuntime>>) -> Result<(), String> {
    let Some(orb) = app.get_webview_window("orb") else {
        return Ok(());
    };
    state.orb_hiding_token.store(false, Ordering::Release);
    show_orb_no_activate(&orb);
    let _ = orb.emit("orb:state", OrbUiEvent::Show);
    let _ = orb.emit("orb:state", OrbUiEvent::Listening);

    let orb_clone = orb.clone();
    let hiding_flag = Arc::clone(&state.orb_hiding_token);
    tokio::spawn(async move {
        let wave = [0.15f32, 0.38, 0.72, 0.92, 0.65, 0.30, 0.55, 0.85, 0.48, 0.18];
        for level in wave {
            let _ = orb_clone.emit("orb:audio-level", serde_json::json!({ "level": level }));
            tokio::time::sleep(Duration::from_millis(140)).await;
        }
        let _ = orb_clone.emit("orb:state", OrbUiEvent::Polishing);
        tokio::time::sleep(Duration::from_millis(550)).await;
        let _ = orb_clone.emit("orb:state", OrbUiEvent::Done);
        tokio::time::sleep(Duration::from_millis(320)).await;
        hiding_flag.store(true, Ordering::Release);
        let _ = orb_clone.emit("orb:state", OrbUiEvent::Hide);
        tokio::time::sleep(Duration::from_millis(450)).await;
        if hiding_flag.swap(false, Ordering::AcqRel) {
            hide_orb_window(&orb_clone);
        }
    });

    Ok(())
}

fn show_settings_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "voice_input_core=info,voice_input_app=info".into()),
        )
        .init();

    voice_input_core::init_tls_provider();

    tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            let default_demo_wav = resolve_default_demo_wav(&handle);
            let mut initial_cfg = storage::load_config();
            if let AudioSourceConfig::Simulator { ref mut wav_path } = initial_cfg.audio_source {
                if wav_path.trim().is_empty() {
                    *wav_path = default_demo_wav.clone();
                }
            }

            if let Some(orb) = app.get_webview_window("orb") {
                configure_orb_window(&orb);
                hide_orb_window(&orb);
            }
            if let Some(settings_win) = app.get_webview_window("settings") {
                let _ = settings_win.set_always_on_top(initial_cfg.settings_always_on_top);
            }

            let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<OrbUiEvent>();
            let recent_records = Arc::new(StdMutex::new(Vec::<TranscriptRecord>::new()));
            let records_cb = Arc::clone(&recent_records);
            let audit_ledger = Arc::new(TokenAuditLedger::open(storage::audit_file_path()));
            let ledger_cb = Arc::clone(&audit_ledger);
            let handle_audit = handle.clone();

            let handle_state = handle.clone();
            let coordinator = SessionCoordinator::new_with_audit(
                ui_tx,
                Arc::new(move |next_state| {
                    let _ = handle_state.emit(
                        "app:session-state",
                        serde_json::json!({ "state": next_state }),
                    );
                }),
                Arc::new(move |record| {
                    if let Ok(mut list) = records_cb.lock() {
                        list.insert(0, record);
                        list.truncate(20);
                    }
                }),
                Arc::new(move |entry| {
                    record_audit_entry(&ledger_cb, &handle_audit, entry);
                }),
            );

            let orb_hiding_token = Arc::new(AtomicBool::new(false));
            let runtime = Arc::new(AppRuntime {
                config: Mutex::new(initial_cfg.clone()),
                coordinator: Arc::clone(&coordinator),
                hotkey_handle: StdMutex::new(None),
                orb_hiding_token: Arc::clone(&orb_hiding_token),
                default_demo_wav,
                recent_records,
                audit_ledger,
            });

            // Configure initial runtime dependencies.
            let rt_init = Arc::clone(&runtime);
            let app_init = handle.clone();
            let cfg_init = initial_cfg.clone();
            tauri::async_runtime::spawn(async move {
                apply_config_to_runtime(&rt_init, &app_init, &cfg_init).await;
            });

            // Start Windows low-level global keyboard hook & dispatch channel.
            let (hk_tx, mut hk_rx) = mpsc::unbounded_channel::<HotkeyEvent>();
            let hk_handle = start_hotkey_hook(
                initial_cfg.hotkey,
                coordinator.is_listening_flag(),
                hk_tx,
            );
            if let Ok(mut guard) = runtime.hotkey_handle.lock() {
                *guard = Some(hk_handle);
            }

            let coord_hk = Arc::clone(&coordinator);
            tauri::async_runtime::spawn(async move {
                while let Some(evt) = hk_rx.recv().await {
                    match evt {
                        HotkeyEvent::Activate(hwnd) => {
                            coord_hk.on_activate_hotkey(hwnd).await;
                        }
                        HotkeyEvent::ConfirmEnter => {
                            coord_hk.on_confirm_enter().await;
                        }
                        HotkeyEvent::CancelEsc => {
                            coord_hk.on_cancel_esc().await;
                        }
                    }
                }
            });

            // Background foreground window watcher (active only while Listening).
            let coord_focus = Arc::clone(&coordinator);
            let listening_flag = coordinator.is_listening_flag();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    if listening_flag.load(Ordering::Acquire) {
                        let cur = get_foreground_window();
                        coord_focus.on_foreground_window_changed(cur).await;
                    }
                }
            });

            // Bridge OrbUiEvent -> Orb WebviewWindow with coordinated fade-in / fade-out timing.
            let app_orb = handle.clone();
            let hiding_token_loop = Arc::clone(&orb_hiding_token);
            tauri::async_runtime::spawn(async move {
                let mut hold_before_hide = Duration::ZERO;
                while let Some(evt) = ui_rx.recv().await {
                    let Some(orb) = app_orb.get_webview_window("orb") else {
                        continue;
                    };
                    match evt {
                        OrbUiEvent::Show => {
                            hold_before_hide = Duration::ZERO;
                            hiding_token_loop.store(false, Ordering::Release);
                            show_orb_no_activate(&orb);
                            let _ = orb.emit("orb:state", OrbUiEvent::Show);
                        }
                        OrbUiEvent::AudioLevel { level } => {
                            let _ = orb.emit("orb:audio-level", serde_json::json!({ "level": level }));
                        }
                        OrbUiEvent::Done => {
                            hold_before_hide = Duration::from_millis(320);
                            let _ = orb.emit("orb:state", OrbUiEvent::Done);
                        }
                        OrbUiEvent::Fallback { ref message } | OrbUiEvent::Error { ref message } => {
                            let _ = message;
                            hold_before_hide = Duration::from_millis(1400);
                            let _ = orb.emit("orb:state", evt);
                        }
                        OrbUiEvent::Hide => {
                            if !hold_before_hide.is_zero() {
                                tokio::time::sleep(hold_before_hide).await;
                                hold_before_hide = Duration::ZERO;
                            }
                            hiding_token_loop.store(true, Ordering::Release);
                            let _ = orb.emit("orb:state", OrbUiEvent::Hide);
                            // Safety net in case frontend callback is delayed.
                            let orb_safe = orb.clone();
                            let flag_safe = Arc::clone(&hiding_token_loop);
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(450)).await;
                                if flag_safe.swap(false, Ordering::AcqRel) {
                                    hide_orb_window(&orb_safe);
                                }
                            });
                        }
                        other => {
                            let _ = orb.emit("orb:state", other);
                        }
                    }
                }
            });

            // Build Windows system tray menu.
            let open_item = MenuItem::with_id(app, "open_settings", "打开设置", true, None::<&str>)?;
            let toggle_item =
                MenuItem::with_id(app, "toggle_enabled", "暂停 / 恢复语音输入", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出 Voice Input", true, None::<&str>)?;
            let tray_menu = Menu::with_items(app, &[&open_item, &toggle_item, &quit_item])?;

            let rt_tray = Arc::clone(&runtime);
            let mut tray_builder = TrayIconBuilder::new()
                .menu(&tray_menu)
                .tooltip("Voice Input · 后台语音输入")
                .on_menu_event(move |app_handle, event| match event.id().as_ref() {
                    "open_settings" => show_settings_window(app_handle),
                    "toggle_enabled" => {
                        let rt = Arc::clone(&rt_tray);
                        let ah = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let mut cfg = rt.config.lock().await;
                            if cfg.is_configured() {
                                cfg.service_enabled = !cfg.service_enabled;
                                let _ = storage::save_config(&cfg);
                                rt.coordinator.set_enabled(cfg.service_enabled).await;
                                let s = rt.coordinator.current_state().await;
                                let _ = ah.emit(
                                    "app:config-status",
                                    AppStatusPayload {
                                        state: s,
                                        is_configured: cfg.is_configured(),
                                        service_enabled: cfg.service_enabled,
                                    },
                                );
                            } else {
                                show_settings_window(&ah);
                            }
                        });
                    }
                    "quit" => {
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_settings_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            tray_builder.build(app)?;

            app.manage(runtime);
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "settings" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    let runtime = window.state::<Arc<AppRuntime>>();
                    if runtime.coordinator.is_ready_to_activate() {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            test_api_connection,
            list_audio_devices,
            get_app_status,
            set_service_enabled,
            set_settings_always_on_top,
            get_recent_records,
            get_token_audit_report,
            export_token_audit,
            clear_token_audit,
            get_openrouter_key_usage,
            orb_fade_out_done,
            preview_orb_ui,
        ])
        .run(tauri::generate_context!())
        .expect("运行 Voice Input 桌面应用失败");
}
