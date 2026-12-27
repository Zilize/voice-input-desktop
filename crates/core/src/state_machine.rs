use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch, Mutex};
use tracing::{info, warn};
use uuid::Uuid;

use crate::asr::{AsrProvider, AsrResult, AsrSession};
use crate::audio::{AudioFrame, AudioSource};
use crate::audit::{
    ApiUsageMetrics, AuditStage, AuditStatus, AuditTrigger, TokenAuditEntry,
};
use crate::injector::{InjectOutcome, TextInjector, WindowHandle};
use crate::polisher::{PolishResult, TextPolisher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Unconfigured,
    Idle,
    Listening,
    Finalizing,
    Polishing,
    Injecting,
    Feedback,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrbUiEvent {
    Show,
    Listening,
    AudioLevel { level: f32 },
    Polishing,
    Done,
    Fallback { message: String },
    Error { message: String },
    Hide,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptRecord {
    pub raw_text: String,
    pub polished_text: String,
    pub outcome: InjectOutcome,
}

pub struct RuntimeDeps {
    pub audio_source: Arc<dyn AudioSource>,
    pub asr_provider: Arc<dyn AsrProvider>,
    pub polisher: Arc<dyn TextPolisher>,
    pub injector: Arc<dyn TextInjector>,
    pub silence_timeout: Duration,
}

struct ActiveSession {
    session_id: String,
    asr_provider_kind: crate::config::ApiProvider,
    asr_model: String,
    target_hwnd: WindowHandle,
    stop_audio_tx: watch::Sender<bool>,
    audio_task: tokio::task::JoinHandle<()>,
    segment_task: Option<tokio::task::JoinHandle<()>>,
    asr_session: Option<Box<dyn AsrSession>>,
    aborted: Arc<AtomicBool>,
    force_clipboard: Arc<AtomicBool>,
    streamed_segments: Arc<AtomicUsize>,
}

pub struct SessionCoordinator {
    state: Arc<Mutex<SessionState>>,
    listening_flag: Arc<AtomicBool>,
    enabled_flag: Arc<AtomicBool>,
    configured_flag: Arc<AtomicBool>,
    deps: Arc<Mutex<Option<RuntimeDeps>>>,
    active: Arc<Mutex<Option<ActiveSession>>>,
    ui_tx: mpsc::UnboundedSender<OrbUiEvent>,
    on_state_change: Arc<dyn Fn(SessionState) + Send + Sync>,
    on_record: Arc<dyn Fn(TranscriptRecord) + Send + Sync>,
    on_audit: Arc<dyn Fn(TokenAuditEntry) + Send + Sync>,
}

impl SessionCoordinator {
    pub fn new(
        ui_tx: mpsc::UnboundedSender<OrbUiEvent>,
        on_state_change: Arc<dyn Fn(SessionState) + Send + Sync>,
        on_record: Arc<dyn Fn(TranscriptRecord) + Send + Sync>,
    ) -> Arc<Self> {
        Self::new_with_audit(ui_tx, on_state_change, on_record, Arc::new(|_| {}))
    }

    pub fn new_with_audit(
        ui_tx: mpsc::UnboundedSender<OrbUiEvent>,
        on_state_change: Arc<dyn Fn(SessionState) + Send + Sync>,
        on_record: Arc<dyn Fn(TranscriptRecord) + Send + Sync>,
        on_audit: Arc<dyn Fn(TokenAuditEntry) + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Arc::new(Mutex::new(SessionState::Unconfigured)),
            listening_flag: Arc::new(AtomicBool::new(false)),
            enabled_flag: Arc::new(AtomicBool::new(false)),
            configured_flag: Arc::new(AtomicBool::new(false)),
            deps: Arc::new(Mutex::new(None)),
            active: Arc::new(Mutex::new(None)),
            ui_tx,
            on_state_change,
            on_record,
            on_audit,
        })
    }

    /// Lock-free atomic flag read by Windows WH_KEYBOARD_LL callback to decide
    /// whether Enter / Esc should be intercepted without blocking the OS hook.
    pub fn is_listening_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.listening_flag)
    }

    pub fn is_ready_to_activate(&self) -> bool {
        self.configured_flag.load(Ordering::Acquire) && self.enabled_flag.load(Ordering::Acquire)
    }

    pub async fn current_state(&self) -> SessionState {
        *self.state.lock().await
    }

    async fn set_state(&self, next: SessionState) {
        self.listening_flag
            .store(next == SessionState::Listening, Ordering::Release);
        {
            let mut guard = self.state.lock().await;
            *guard = next;
        }
        (self.on_state_change)(next);
    }

    pub async fn configure(&self, deps: Option<RuntimeDeps>, enabled: bool) {
        let is_configured = deps.is_some();
        *self.deps.lock().await = deps;
        self.configured_flag.store(is_configured, Ordering::Release);
        self.enabled_flag.store(enabled && is_configured, Ordering::Release);

        let cur = self.current_state().await;
        if cur == SessionState::Unconfigured || cur == SessionState::Idle {
            if is_configured {
                self.set_state(SessionState::Idle).await;
            } else {
                self.set_state(SessionState::Unconfigured).await;
            }
        }
    }

    pub async fn set_enabled(&self, enabled: bool) {
        let is_configured = self.configured_flag.load(Ordering::Acquire);
        self.enabled_flag.store(enabled && is_configured, Ordering::Release);
    }

    /// Handles activation hotkey press-and-release.
    /// - In `Idle`: starts listening bound to `target_hwnd`.
    /// - In `Listening`: acts as secondary confirm exit (same as pressing Enter).
    pub async fn on_activate_hotkey(self: &Arc<Self>, target_hwnd: WindowHandle) {
        let cur = self.current_state().await;
        match cur {
            SessionState::Listening => {
                self.confirm_and_finish(false).await;
            }
            SessionState::Idle => {
                if !self.is_ready_to_activate() {
                    return;
                }
                self.start_listening(target_hwnd).await;
            }
            _ => {}
        }
    }

    pub async fn on_confirm_enter(self: &Arc<Self>) {
        if self.current_state().await == SessionState::Listening {
            self.confirm_and_finish(false).await;
        }
    }

    pub async fn on_cancel_esc(self: &Arc<Self>) {
        if self.current_state().await != SessionState::Listening {
            return;
        }
        info!("语音输入已通过 Esc 取消");
        self.listening_flag.store(false, Ordering::Release);
        if let Some(mut sess) = self.active.lock().await.take() {
            sess.aborted.store(true, Ordering::Release);
            let _ = sess.stop_audio_tx.send(true);
            sess.audio_task.abort();
            if let Some(seg_task) = sess.segment_task.take() {
                seg_task.abort();
            }
            if let Some(asr) = sess.asr_session.take() {
                asr.abort().await;
            }
        }
        let _ = self.ui_tx.send(OrbUiEvent::Hide);
        self.set_state(SessionState::Idle).await;
    }

    /// Protects against accidental pasting into another window when the user switches focus mid-speech.
    pub async fn on_foreground_window_changed(self: &Arc<Self>, current_hwnd: WindowHandle) {
        if self.current_state().await != SessionState::Listening {
            return;
        }
        let switched = {
            let guard = self.active.lock().await;
            match guard.as_ref() {
                Some(sess) if sess.target_hwnd.is_valid() && current_hwnd.is_valid() => {
                    sess.target_hwnd != current_hwnd
                }
                _ => false,
            }
        };
        if switched {
            info!("检测到前台窗口切换，自动停止录音并改存剪贴板");
            self.confirm_and_finish(true).await;
        }
    }

    async fn start_listening(self: &Arc<Self>, target_hwnd: WindowHandle) {
        let deps_snapshot = {
            let guard = self.deps.lock().await;
            let Some(d) = guard.as_ref() else {
                return;
            };
            RuntimeDeps {
                audio_source: Arc::clone(&d.audio_source),
                asr_provider: Arc::clone(&d.asr_provider),
                polisher: Arc::clone(&d.polisher),
                injector: Arc::clone(&d.injector),
                silence_timeout: d.silence_timeout,
            }
        };

        self.set_state(SessionState::Listening).await;
        let _ = self.ui_tx.send(OrbUiEvent::Show);
        let _ = self.ui_tx.send(OrbUiEvent::Listening);

        let session_id = Uuid::new_v4().to_string();
        let asr_provider_kind = deps_snapshot.asr_provider.provider_kind();
        let asr_model = deps_snapshot.asr_provider.model_name().to_string();
        let open_started = Instant::now();
        let mut asr_session = match deps_snapshot.asr_provider.open_session().await {
            Ok(s) => s,
            Err(err) => {
                warn!("打开流式 ASR 失败: {err}");
                (self.on_audit)(TokenAuditEntry::from_call(
                    session_id,
                    asr_provider_kind,
                    asr_model,
                    AuditStage::Asr,
                    AuditTrigger::VoiceInput,
                    AuditStatus::Error,
                    open_started.elapsed().as_millis() as u64,
                    ApiUsageMetrics::default(),
                    Some(err.to_string()),
                ));
                let _ = self.ui_tx.send(OrbUiEvent::Error {
                    message: format!("连接识别服务失败：{err}"),
                });
                let _ = self.ui_tx.send(OrbUiEvent::Hide);
                self.set_state(SessionState::Idle).await;
                return;
            }
        };

        let aborted_flag = Arc::new(AtomicBool::new(false));
        let force_clipboard_flag = Arc::new(AtomicBool::new(false));
        let streamed_segments = Arc::new(AtomicUsize::new(0));

        // Spawn ordered FIFO streaming pipeline: as soon as ASR finalizes a phrase/sentence,
        // polish and inject it immediately without waiting for Enter.
        let segment_task = asr_session.take_segment_receiver().map(|mut seg_rx| {
            let polisher = Arc::clone(&deps_snapshot.polisher);
            let injector = Arc::clone(&deps_snapshot.injector);
            let ui_tx = self.ui_tx.clone();
            let on_record = Arc::clone(&self.on_record);
            let on_audit = Arc::clone(&self.on_audit);
            let aborted = Arc::clone(&aborted_flag);
            let force_clip = Arc::clone(&force_clipboard_flag);
            let streamed = Arc::clone(&streamed_segments);
            let sid = session_id.clone();
            let asr_kind = asr_provider_kind;
            let asr_model_name = asr_model.clone();

            tokio::spawn(async move {
                while let Some(seg) = seg_rx.recv().await {
                    if aborted.load(Ordering::Acquire) {
                        break;
                    }
                    let raw_text = seg.text.trim().to_string();
                    if raw_text.is_empty() {
                        continue;
                    }

                    if let Some(usage) = seg.usage {
                        (on_audit)(TokenAuditEntry::from_call(
                            sid.clone(),
                            asr_kind,
                            asr_model_name.clone(),
                            AuditStage::Asr,
                            AuditTrigger::VoiceInput,
                            AuditStatus::Success,
                            0,
                            usage,
                            None,
                        ));
                    }

                    let polish_started = Instant::now();
                    let polished_text = match polisher.polish(&raw_text).await {
                        Ok(PolishResult { text, usage }) => {
                            (on_audit)(TokenAuditEntry::from_call(
                                sid.clone(),
                                polisher.provider_kind(),
                                polisher.model_name().to_string(),
                                AuditStage::Polish,
                                AuditTrigger::VoiceInput,
                                AuditStatus::Success,
                                polish_started.elapsed().as_millis() as u64,
                                usage,
                                None,
                            ));
                            let trimmed = text.trim();
                            if trimmed.is_empty() {
                                raw_text.clone()
                            } else {
                                trimmed.to_string()
                            }
                        }
                        Err(err) => {
                            warn!("分段润色降级为 ASR 原文: {err}");
                            (on_audit)(TokenAuditEntry::from_call(
                                sid.clone(),
                                polisher.provider_kind(),
                                polisher.model_name().to_string(),
                                AuditStage::Polish,
                                AuditTrigger::VoiceInput,
                                AuditStatus::Error,
                                polish_started.elapsed().as_millis() as u64,
                                ApiUsageMetrics::default(),
                                Some(err.to_string()),
                            ));
                            raw_text.clone()
                        }
                    };

                    if aborted.load(Ordering::Acquire) {
                        break;
                    }

                    let outcome = if force_clip.load(Ordering::Acquire) {
                        match injector.copy_to_clipboard(&polished_text).await {
                            Ok(()) => InjectOutcome::CopiedFallback {
                                reason: "已切换窗口，文本已复制到剪贴板".into(),
                            },
                            Err(e) => {
                                warn!("分段剪贴板兜底失败: {e}");
                                continue;
                            }
                        }
                    } else {
                        match injector.inject(target_hwnd, &polished_text).await {
                            Ok(out) => out,
                            Err(e) => {
                                warn!("分段上屏异常，尝试兜底复制到剪贴板: {e}");
                                let _ = injector.copy_to_clipboard(&polished_text).await;
                                InjectOutcome::CopiedFallback {
                                    reason: "已复制到剪贴板，可按 Ctrl+V 粘贴".into(),
                                }
                            }
                        }
                    };

                    streamed.fetch_add(1, Ordering::AcqRel);
                    (on_record)(TranscriptRecord {
                        raw_text,
                        polished_text,
                        outcome: outcome.clone(),
                    });

                    if let InjectOutcome::CopiedFallback { reason } = outcome {
                        let _ = ui_tx.send(OrbUiEvent::Fallback { message: reason });
                    }
                }
            })
        });

        let (frame_tx, mut frame_rx) = mpsc::channel::<AudioFrame>(64);
        let (stop_tx, stop_rx) = watch::channel(false);

        let audio_src = Arc::clone(&deps_snapshot.audio_source);
        let ui_tx_err = self.ui_tx.clone();
        let src_task = tokio::spawn(async move {
            if let Err(e) = audio_src.stream(frame_tx, stop_rx).await {
                warn!("音频源推流异常: {e}");
                let _ = ui_tx_err.send(OrbUiEvent::Error {
                    message: format!("音频采集异常：{e}"),
                });
            }
        });

        let active_holder = Arc::clone(&self.active);
        let ui_tx_frames = self.ui_tx.clone();
        let silence_limit = deps_snapshot.silence_timeout;
        let coord_weak = Arc::downgrade(self);

        let pump_task = tokio::spawn(async move {
            let mut last_speech = Instant::now();
            while let Some(frame) = frame_rx.recv().await {
                let _ = ui_tx_frames.send(OrbUiEvent::AudioLevel {
                    level: frame.rms_level,
                });

                if frame.is_speech {
                    last_speech = Instant::now();
                } else if silence_limit > Duration::ZERO && last_speech.elapsed() >= silence_limit {
                    info!("连续静音达到阈值，自动结束语音输入");
                    if let Some(coord) = coord_weak.upgrade() {
                        tokio::spawn(async move {
                            coord.confirm_and_finish(false).await;
                        });
                    }
                    break;
                }

                // Take ASR session briefly to send binary chunk while keeping abort/finish coordinated.
                let send_err = {
                    let mut guard = active_holder.lock().await;
                    if let Some(sess) = guard.as_mut() {
                        if let Some(asr) = sess.asr_session.as_mut() {
                            asr.send_audio(frame.pcm_16k_mono).await.err()
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                };

                if let Some(e) = send_err {
                    warn!("向百炼发送音频帧失败: {e}");
                    break;
                }
            }
            src_task.abort();
        });

        *self.active.lock().await = Some(ActiveSession {
            session_id,
            asr_provider_kind,
            asr_model,
            target_hwnd,
            stop_audio_tx: stop_tx,
            audio_task: pump_task,
            segment_task,
            asr_session: Some(asr_session),
            aborted: aborted_flag,
            force_clipboard: force_clipboard_flag,
            streamed_segments,
        });
    }

    async fn confirm_and_finish(self: &Arc<Self>, force_clipboard_fallback: bool) {
        let Some(mut sess) = self.active.lock().await.take() else {
            return;
        };
        if sess.aborted.load(Ordering::Acquire) {
            return;
        }
        if force_clipboard_fallback {
            sess.force_clipboard.store(true, Ordering::Release);
        }

        self.set_state(SessionState::Finalizing).await;
        let _ = sess.stop_audio_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_millis(250), &mut sess.audio_task).await;
        sess.audio_task.abort();

        let _ = self.ui_tx.send(OrbUiEvent::Polishing);

        let asr_started = Instant::now();
        let raw_text = match sess.asr_session.take() {
            Some(asr) => match asr.finish().await {
                Ok(AsrResult { text, usage }) => {
                    // Record session-level ASR audit when non-empty usage or non-empty text exists
                    // (or when no prior segment audits were emitted).
                    let had_streamed = sess.streamed_segments.load(Ordering::Acquire) > 0;
                    let has_usage = usage.total_tokens > 0
                        || usage.prompt_tokens > 0
                        || usage.completion_tokens > 0
                        || usage.audio_seconds.is_some()
                        || usage.cost_usd.is_some();
                    if !had_streamed || has_usage || !text.trim().is_empty() {
                        (self.on_audit)(TokenAuditEntry::from_call(
                            sess.session_id.clone(),
                            sess.asr_provider_kind,
                            sess.asr_model.clone(),
                            AuditStage::Asr,
                            AuditTrigger::VoiceInput,
                            AuditStatus::Success,
                            asr_started.elapsed().as_millis() as u64,
                            usage,
                            None,
                        ));
                    }
                    text.trim().to_string()
                }
                Err(err) => {
                    warn!("等待 ASR 终稿失败: {err}");
                    (self.on_audit)(TokenAuditEntry::from_call(
                        sess.session_id.clone(),
                        sess.asr_provider_kind,
                        sess.asr_model.clone(),
                        AuditStage::Asr,
                        AuditTrigger::VoiceInput,
                        AuditStatus::Error,
                        asr_started.elapsed().as_millis() as u64,
                        ApiUsageMetrics::default(),
                        Some(err.to_string()),
                    ));
                    self.emit_feedback_and_reset(OrbUiEvent::Error {
                        message: format!("识别失败：{err}"),
                    })
                    .await;
                    return;
                }
            },
            None => String::new(),
        };

        // Drain any already-emitted streaming segments before injecting the trailing text so order is exact.
        if let Some(seg_task) = sess.segment_task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(12), seg_task).await;
        }

        if raw_text.is_empty() {
            if sess.streamed_segments.load(Ordering::Acquire) > 0 {
                self.emit_feedback_and_reset(OrbUiEvent::Done).await;
            } else {
                let _ = self.ui_tx.send(OrbUiEvent::Hide);
                self.set_state(SessionState::Idle).await;
            }
            return;
        }

        let (polisher, injector) = {
            let guard = self.deps.lock().await;
            let Some(d) = guard.as_ref() else {
                let _ = self.ui_tx.send(OrbUiEvent::Hide);
                self.set_state(SessionState::Unconfigured).await;
                return;
            };
            (Arc::clone(&d.polisher), Arc::clone(&d.injector))
        };

        self.set_state(SessionState::Polishing).await;
        // Graceful fallback to raw ASR output if polishing times out or fails.
        let polish_started = Instant::now();
        let polished_text = match polisher.polish(&raw_text).await {
            Ok(PolishResult { text, usage }) => {
                (self.on_audit)(TokenAuditEntry::from_call(
                    sess.session_id.clone(),
                    polisher.provider_kind(),
                    polisher.model_name().to_string(),
                    AuditStage::Polish,
                    AuditTrigger::VoiceInput,
                    AuditStatus::Success,
                    polish_started.elapsed().as_millis() as u64,
                    usage,
                    None,
                ));
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    raw_text.clone()
                } else {
                    trimmed.to_string()
                }
            }
            Err(err) => {
                warn!("书面语润色降级为 ASR 原文: {err}");
                (self.on_audit)(TokenAuditEntry::from_call(
                    sess.session_id.clone(),
                    polisher.provider_kind(),
                    polisher.model_name().to_string(),
                    AuditStage::Polish,
                    AuditTrigger::VoiceInput,
                    AuditStatus::Error,
                    polish_started.elapsed().as_millis() as u64,
                    ApiUsageMetrics::default(),
                    Some(err.to_string()),
                ));
                raw_text.clone()
            }
        };

        self.set_state(SessionState::Injecting).await;
        let outcome = if force_clipboard_fallback {
            match injector.copy_to_clipboard(&polished_text).await {
                Ok(()) => InjectOutcome::CopiedFallback {
                    reason: "已切换窗口，文本已复制到剪贴板".into(),
                },
                Err(e) => {
                    self.emit_feedback_and_reset(OrbUiEvent::Error {
                        message: format!("复制失败：{e}"),
                    })
                    .await;
                    return;
                }
            }
        } else {
            match injector.inject(sess.target_hwnd, &polished_text).await {
                Ok(out) => out,
                Err(e) => {
                    warn!("上屏异常，尝试兜底复制到剪贴板: {e}");
                    let _ = injector.copy_to_clipboard(&polished_text).await;
                    InjectOutcome::CopiedFallback {
                        reason: "已复制到剪贴板，可按 Ctrl+V 粘贴".into(),
                    }
                }
            }
        };

        (self.on_record)(TranscriptRecord {
            raw_text,
            polished_text,
            outcome: outcome.clone(),
        });

        match outcome {
            InjectOutcome::Injected => {
                self.emit_feedback_and_reset(OrbUiEvent::Done).await;
            }
            InjectOutcome::CopiedFallback { reason } => {
                self.emit_feedback_and_reset(OrbUiEvent::Fallback { message: reason })
                    .await;
            }
        }
    }

    async fn emit_feedback_and_reset(&self, evt: OrbUiEvent) {
        self.set_state(SessionState::Feedback).await;
        let _ = self.ui_tx.send(evt);
        let _ = self.ui_tx.send(OrbUiEvent::Hide);
        self.set_state(SessionState::Idle).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::AsrError;
    use crate::audio::AudioError;
    use crate::injector::InjectError;
    use crate::polisher::PolishError;
    use async_trait::async_trait;

    struct FakeAudio {
        frames: Vec<AudioFrame>,
    }

    #[async_trait]
    impl AudioSource for FakeAudio {
        async fn stream(
            &self,
            tx: mpsc::Sender<AudioFrame>,
            mut stop_rx: watch::Receiver<bool>,
        ) -> Result<(), AudioError> {
            for f in &self.frames {
                if *stop_rx.borrow() {
                    break;
                }
                if tx.send(f.clone()).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let _ = stop_rx.changed().await;
            Ok(())
        }
    }

    struct FakeAsrSession {
        output: String,
    }

    #[async_trait]
    impl AsrSession for FakeAsrSession {
        async fn send_audio(&mut self, _pcm: Vec<u8>) -> Result<(), AsrError> {
            Ok(())
        }
        async fn finish(self: Box<Self>) -> Result<AsrResult, AsrError> {
            Ok(AsrResult {
                text: self.output,
                usage: ApiUsageMetrics {
                    prompt_tokens: 80,
                    completion_tokens: 20,
                    total_tokens: 100,
                    audio_seconds: Some(3.5),
                    cost_usd: Some(0.00025),
                    precision: crate::audit::UsagePrecision::Exact,
                    ..Default::default()
                },
            })
        }
        async fn abort(self: Box<Self>) {}
    }

    struct FakeAsrProvider {
        output: String,
    }

    #[async_trait]
    impl AsrProvider for FakeAsrProvider {
        fn provider_kind(&self) -> crate::config::ApiProvider {
            crate::config::ApiProvider::OpenRouter
        }
        fn model_name(&self) -> &str {
            "openai/gpt-4o-mini-transcribe"
        }
        async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
            Ok(Box::new(FakeAsrSession {
                output: self.output.clone(),
            }))
        }
        async fn test_connection(&self) -> Result<ApiUsageMetrics, AsrError> {
            Ok(ApiUsageMetrics::default())
        }
    }

    struct FakePolisher {
        result: Result<String, String>,
    }

    #[async_trait]
    impl TextPolisher for FakePolisher {
        fn provider_kind(&self) -> crate::config::ApiProvider {
            crate::config::ApiProvider::OpenRouter
        }
        fn model_name(&self) -> &str {
            "openai/gpt-4o-mini"
        }
        async fn polish(&self, _raw: &str) -> Result<PolishResult, PolishError> {
            self.result.clone().map_err(PolishError::Http).map(|text| PolishResult {
                text,
                usage: ApiUsageMetrics {
                    prompt_tokens: 200,
                    completion_tokens: 30,
                    total_tokens: 230,
                    cost_usd: Some(0.00005),
                    precision: crate::audit::UsagePrecision::Exact,
                    ..Default::default()
                },
            })
        }
        async fn test_connection(&self) -> Result<ApiUsageMetrics, PolishError> {
            Ok(ApiUsageMetrics::default())
        }
    }

    struct RecordingInjector {
        injected: Arc<Mutex<Vec<(WindowHandle, String)>>>,
        copied: Arc<Mutex<Vec<String>>>,
        outcome: InjectOutcome,
    }

    #[async_trait]
    impl TextInjector for RecordingInjector {
        async fn inject(
            &self,
            target_hwnd: WindowHandle,
            text: &str,
        ) -> Result<InjectOutcome, InjectError> {
            self.injected.lock().await.push((target_hwnd, text.to_string()));
            Ok(self.outcome.clone())
        }
        async fn copy_to_clipboard(&self, text: &str) -> Result<(), InjectError> {
            self.copied.lock().await.push(text.to_string());
            Ok(())
        }
    }

    fn speech_frame(level: f32) -> AudioFrame {
        AudioFrame {
            pcm_16k_mono: vec![1u8; 3200],
            rms_level: level,
            is_speech: level > 0.05,
        }
    }

    #[tokio::test]
    async fn happy_path_activate_enter_polish_and_inject() {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));

        let injected = Arc::new(Mutex::new(Vec::new()));
        let copied = Arc::new(Mutex::new(Vec::new()));
        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.6), speech_frame(0.8)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "嗯明天下午三点不对四点开会".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("明天下午四点开会。".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::clone(&copied),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        assert_eq!(coord.current_state().await, SessionState::Idle);
        coord.on_activate_hotkey(WindowHandle(42)).await;
        assert_eq!(coord.current_state().await, SessionState::Listening);
        assert!(coord.is_listening_flag().load(Ordering::Acquire));

        tokio::time::sleep(Duration::from_millis(25)).await;
        coord.on_confirm_enter().await;

        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert!(!coord.is_listening_flag().load(Ordering::Acquire));
        assert_eq!(
            *injected.lock().await,
            vec![(WindowHandle(42), "明天下午四点开会。".to_string())]
        );

        let mut events = Vec::new();
        while let Ok(e) = ui_rx.try_recv() {
            events.push(e);
        }
        assert!(events.contains(&OrbUiEvent::Show));
        assert!(events.contains(&OrbUiEvent::Polishing));
        assert!(events.contains(&OrbUiEvent::Done));
        assert!(events.contains(&OrbUiEvent::Hide));
    }

    #[tokio::test]
    async fn esc_cancels_without_injecting() {
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));

        let injected = Arc::new(Mutex::new(Vec::new()));
        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.5)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "不应该上屏".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("不应该上屏".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(7)).await;
        coord.on_cancel_esc().await;
        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert!(injected.lock().await.is_empty());
    }

    #[tokio::test]
    async fn window_switch_stops_and_saves_to_clipboard_instead_of_pasting() {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));

        let injected = Arc::new(Mutex::new(Vec::new()));
        let copied = Arc::new(Mutex::new(Vec::new()));
        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.5)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "切窗保护测试".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("切窗保护测试。".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::clone(&copied),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(100)).await;
        coord.on_foreground_window_changed(WindowHandle(200)).await;

        assert!(injected.lock().await.is_empty());
        assert_eq!(*copied.lock().await, vec!["切窗保护测试。".to_string()]);
        let mut saw_fallback = false;
        while let Ok(e) = ui_rx.try_recv() {
            if matches!(e, OrbUiEvent::Fallback { .. }) {
                saw_fallback = true;
            }
        }
        assert!(saw_fallback);
    }

    #[tokio::test]
    async fn polisher_failure_falls_back_to_raw_asr_text() {
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));

        let injected = Arc::new(Mutex::new(Vec::new()));
        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.7)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "这是原始识别稿".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Err("timeout".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(9)).await;
        coord.on_confirm_enter().await;
        assert_eq!(
            *injected.lock().await,
            vec![(WindowHandle(9), "这是原始识别稿".to_string())]
        );
    }

    struct FailingAsrProvider;

    #[async_trait]
    impl AsrProvider for FailingAsrProvider {
        fn provider_kind(&self) -> crate::config::ApiProvider {
            crate::config::ApiProvider::Bailian
        }
        fn model_name(&self) -> &str {
            "qwen-audio-3.1-asr-flash-message"
        }
        async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
            Err(AsrError::TaskFailed {
                code: "InvalidApiKey".into(),
                message: "401 Unauthorized".into(),
            })
        }
        async fn test_connection(&self) -> Result<ApiUsageMetrics, AsrError> {
            Err(AsrError::Connect("401".into()))
        }
    }

    struct FailingInjectInjector {
        copied: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl TextInjector for FailingInjectInjector {
        async fn inject(
            &self,
            _target_hwnd: WindowHandle,
            _text: &str,
        ) -> Result<InjectOutcome, InjectError> {
            Err(InjectError::SendInput("UIPI blocked".into()))
        }
        async fn copy_to_clipboard(&self, text: &str) -> Result<(), InjectError> {
            self.copied.lock().await.push(text.to_string());
            Ok(())
        }
    }

    #[tokio::test]
    async fn unconfigured_or_paused_ignores_activation_hotkey() {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));

        // Unconfigured state rejects hotkey silently.
        coord.on_activate_hotkey(WindowHandle(1)).await;
        assert_eq!(coord.current_state().await, SessionState::Unconfigured);
        assert!(ui_rx.try_recv().is_err());

        // Configured but paused (service_enabled = false) stays Idle.
        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio { frames: vec![] }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "忽略".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("忽略".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::new(Mutex::new(Vec::new())),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                false,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(1)).await;
        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert!(ui_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn second_hotkey_press_in_listening_acts_as_confirm() {
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));
        let injected = Arc::new(Mutex::new(Vec::new()));

        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.5)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "二次热键确认".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("二次热键确认。".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(88)).await;
        assert_eq!(coord.current_state().await, SessionState::Listening);
        // Pressing activation hotkey again finishes and injects.
        coord.on_activate_hotkey(WindowHandle(88)).await;
        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert_eq!(
            *injected.lock().await,
            vec![(WindowHandle(88), "二次热键确认。".to_string())]
        );
    }

    #[tokio::test]
    async fn silence_timeout_auto_finishes_and_injects() {
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));
        let injected = Arc::new(Mutex::new(Vec::new()));

        // 25 silent frames spaced 5ms apart (~125ms) easily exceeds 40ms silence timeout.
        let silent_frames = vec![speech_frame(0.0); 25];
        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: silent_frames,
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "静音自动结束".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("静音自动结束。".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_millis(40),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(55)).await;
        // Wait up to 1s for automatic silence timeout finish.
        for _ in 0..50 {
            if coord.current_state().await == SessionState::Idle {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert_eq!(
            *injected.lock().await,
            vec![(WindowHandle(55), "静音自动结束。".to_string())]
        );
    }

    #[tokio::test]
    async fn asr_handshake_failure_emits_error_and_recovers_to_idle() {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));

        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio { frames: vec![] }),
                    asr_provider: Arc::new(FailingAsrProvider),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("unused".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::new(Mutex::new(Vec::new())),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(12)).await;
        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert!(!coord.is_listening_flag().load(Ordering::Acquire));

        let mut saw_error = false;
        let mut saw_hide = false;
        while let Ok(evt) = ui_rx.try_recv() {
            if matches!(evt, OrbUiEvent::Error { .. }) {
                saw_error = true;
            }
            if evt == OrbUiEvent::Hide {
                saw_hide = true;
            }
        }
        assert!(saw_error && saw_hide);
    }

    #[tokio::test]
    async fn empty_asr_transcript_skips_polish_and_inject() {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));
        let injected = Arc::new(Mutex::new(Vec::new()));

        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.0)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "   ".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("不应被调用".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(33)).await;
        coord.on_confirm_enter().await;

        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert!(injected.lock().await.is_empty());
        let mut events = Vec::new();
        while let Ok(e) = ui_rx.try_recv() {
            events.push(e);
        }
        assert!(events.contains(&OrbUiEvent::Hide));
        assert!(!events.contains(&OrbUiEvent::Done));
    }

    struct StreamingFakeAsrProvider {
        segments: Vec<String>,
        tail: String,
    }

    struct StreamingFakeAsrSession {
        rx: Option<mpsc::UnboundedReceiver<crate::asr::AsrSegment>>,
        tail: String,
    }

    #[async_trait]
    impl AsrSession for StreamingFakeAsrSession {
        async fn send_audio(&mut self, _pcm_16k_mono: Vec<u8>) -> Result<(), AsrError> {
            Ok(())
        }

        fn take_segment_receiver(&mut self) -> Option<mpsc::UnboundedReceiver<crate::asr::AsrSegment>> {
            self.rx.take()
        }

        async fn finish(self: Box<Self>) -> Result<AsrResult, AsrError> {
            Ok(AsrResult {
                text: self.tail,
                usage: ApiUsageMetrics::default(),
            })
        }

        async fn abort(self: Box<Self>) {}
    }

    #[async_trait]
    impl AsrProvider for StreamingFakeAsrProvider {
        fn provider_kind(&self) -> crate::config::ApiProvider {
            crate::config::ApiProvider::Bailian
        }

        fn model_name(&self) -> &str {
            "qwen-audio-3.1-asr-flash-message"
        }

        async fn open_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
            let (tx, rx) = mpsc::unbounded_channel();
            for seg in &self.segments {
                let _ = tx.send(crate::asr::AsrSegment {
                    text: seg.clone(),
                    usage: None,
                });
            }
            Ok(Box::new(StreamingFakeAsrSession {
                rx: Some(rx),
                tail: self.tail.clone(),
            }))
        }

        async fn test_connection(&self) -> Result<ApiUsageMetrics, AsrError> {
            Ok(ApiUsageMetrics::default())
        }
    }

    struct PrefixPolisher;

    #[async_trait]
    impl TextPolisher for PrefixPolisher {
        fn provider_kind(&self) -> crate::config::ApiProvider {
            crate::config::ApiProvider::Bailian
        }

        fn model_name(&self) -> &str {
            "qwen3.8-flash"
        }

        async fn polish(&self, raw_text: &str) -> Result<PolishResult, PolishError> {
            Ok(PolishResult {
                text: format!("{raw_text}。"),
                usage: ApiUsageMetrics::default(),
            })
        }

        async fn test_connection(&self) -> Result<ApiUsageMetrics, PolishError> {
            Ok(ApiUsageMetrics::default())
        }
    }

    #[tokio::test]
    async fn segmented_streaming_injects_each_phrase_before_enter_and_flushes_tail() {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));
        let injected = Arc::new(Mutex::new(Vec::new()));

        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.5); 5],
                    }),
                    asr_provider: Arc::new(StreamingFakeAsrProvider {
                        segments: vec!["第一句先上屏".into(), "第二句紧接着上屏".into()],
                        tail: "最后尾句".into(),
                    }),
                    polisher: Arc::new(PrefixPolisher),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::clone(&injected),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(77)).await;
        assert_eq!(coord.current_state().await, SessionState::Listening);

        // Wait briefly while still in Listening (WITHOUT pressing Enter!) — segments 1 & 2 must already be injected!
        for _ in 0..40 {
            if injected.lock().await.len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(
            *injected.lock().await,
            vec![
                (WindowHandle(77), "第一句先上屏。".to_string()),
                (WindowHandle(77), "第二句紧接着上屏。".to_string()),
            ]
        );
        assert_eq!(coord.current_state().await, SessionState::Listening);

        // Finishing flushes only the trailing phrase in exact order.
        coord.on_confirm_enter().await;
        assert_eq!(coord.current_state().await, SessionState::Idle);
        assert_eq!(
            *injected.lock().await,
            vec![
                (WindowHandle(77), "第一句先上屏。".to_string()),
                (WindowHandle(77), "第二句紧接着上屏。".to_string()),
                (WindowHandle(77), "最后尾句。".to_string()),
            ]
        );

        let mut events = Vec::new();
        while let Ok(e) = ui_rx.try_recv() {
            events.push(e);
        }
        assert!(events.contains(&OrbUiEvent::Done));
    }

    #[tokio::test]
    async fn injector_error_falls_back_to_clipboard_copy() {
        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let coord = SessionCoordinator::new(ui_tx, Arc::new(|_| {}), Arc::new(|_| {}));
        let copied = Arc::new(Mutex::new(Vec::new()));

        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.6)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "权限隔离兜底".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("权限隔离兜底。".into()),
                    }),
                    injector: Arc::new(FailingInjectInjector {
                        copied: Arc::clone(&copied),
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(77)).await;
        coord.on_confirm_enter().await;

        assert_eq!(*copied.lock().await, vec!["权限隔离兜底。".to_string()]);
        let mut saw_fallback = false;
        while let Ok(e) = ui_rx.try_recv() {
            if matches!(e, OrbUiEvent::Fallback { .. }) {
                saw_fallback = true;
            }
        }
        assert!(saw_fallback);
    }

    #[tokio::test]
    async fn voice_session_emits_linked_asr_and_polish_audit_entries() {
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let audited = Arc::new(std::sync::Mutex::new(Vec::<TokenAuditEntry>::new()));
        let audited_cb = Arc::clone(&audited);

        let coord = SessionCoordinator::new_with_audit(
            ui_tx,
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            Arc::new(move |entry| {
                audited_cb.lock().unwrap().push(entry);
            }),
        );

        coord
            .configure(
                Some(RuntimeDeps {
                    audio_source: Arc::new(FakeAudio {
                        frames: vec![speech_frame(0.7)],
                    }),
                    asr_provider: Arc::new(FakeAsrProvider {
                        output: "测试精确审计".into(),
                    }),
                    polisher: Arc::new(FakePolisher {
                        result: Ok("测试精确审计。".into()),
                    }),
                    injector: Arc::new(RecordingInjector {
                        injected: Arc::new(Mutex::new(Vec::new())),
                        copied: Arc::new(Mutex::new(Vec::new())),
                        outcome: InjectOutcome::Injected,
                    }),
                    silence_timeout: Duration::from_secs(20),
                }),
                true,
            )
            .await;

        coord.on_activate_hotkey(WindowHandle(99)).await;
        coord.on_confirm_enter().await;

        let entries = audited.lock().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].stage, AuditStage::Asr);
        assert_eq!(entries[0].model, "openai/gpt-4o-mini-transcribe");
        assert_eq!(entries[0].total_tokens, 100);
        assert_eq!(entries[1].stage, AuditStage::Polish);
        assert_eq!(entries[1].model, "openai/gpt-4o-mini");
        assert_eq!(entries[1].total_tokens, 230);
        assert_eq!(entries[0].session_id, entries[1].session_id);
    }
}
