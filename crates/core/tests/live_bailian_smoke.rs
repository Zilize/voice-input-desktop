use std::path::PathBuf;

use tokio::sync::{mpsc, watch};
use voice_input_core::asr::{AsrProvider, BailianAsrConfig, BailianRealtimeAsr};
use voice_input_core::audio::{AudioSource, WavSimulatorSource};
use voice_input_core::config::{
    ApiProvider, AppConfig, BAILIAN_SINGAPORE_BASE_URL, DEFAULT_BAILIAN_BASE_URL,
};
use voice_input_core::polisher::{OpenAiCompatiblePolisher, OpenAiPolishConfig, TextPolisher};

fn load_live_config() -> AppConfig {
    let api_key = std::env::var("BAILIAN_API_KEY")
        .expect("请配置环境变量或 GitHub Secret: BAILIAN_API_KEY");

    let base_url = std::env::var("BAILIAN_BASE_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            match std::env::var("BAILIAN_REGION")
                .unwrap_or_else(|_| "beijing".into())
                .to_ascii_lowercase()
                .as_str()
            {
                "singapore" => BAILIAN_SINGAPORE_BASE_URL.to_string(),
                _ => DEFAULT_BAILIAN_BASE_URL.to_string(),
            }
        });

    let mut cfg = AppConfig {
        provider: ApiProvider::Bailian,
        base_url,
        api_key,
        ..Default::default()
    };
    if let Ok(asr_model) = std::env::var("BAILIAN_ASR_MODEL") {
        if !asr_model.trim().is_empty() {
            cfg.asr_model = asr_model.trim().to_string();
        }
    }
    if let Ok(polish_model) = std::env::var("BAILIAN_POLISH_MODEL") {
        if !polish_model.trim().is_empty() {
            cfg.polish_model = polish_model.trim().to_string();
        }
    }
    cfg
}

#[tokio::test]
#[ignore = "需要真实阿里云百炼凭证，仅通过 live-bailian-smoke 工作流手动触发"]
async fn live_bailian_asr_websocket_and_qwen_polish_smoke() {
    let cfg = load_live_config();
    let ws_url = cfg.bailian_ws_url().expect("有效 ws_url");
    let llm_url = cfg.chat_completions_url().expect("有效 llm_url");

    // 1. Real Bailian WebSocket handshake + WAV simulated streaming
    let asr = BailianRealtimeAsr::new(BailianAsrConfig::new(
        ws_url,
        cfg.api_key.clone(),
        cfg.asr_model.clone(),
    ));
    asr.test_connection()
        .await
        .expect("百炼流式 ASR WebSocket 握手应成功");

    let wav_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/demo_speech_16k_mono.wav");
    assert!(
        wav_path.exists(),
        "未找到内置模拟音频样本: {}",
        wav_path.display()
    );

    let sim = WavSimulatorSource {
        path: wav_path,
        pace_factor: 0.25,
        pad_silence_after_eof: false,
    };
    let (tx, mut rx) = mpsc::channel(64);
    let (_stop_tx, stop_rx) = watch::channel(false);
    let stream_handle = tokio::spawn(async move { sim.stream(tx, stop_rx).await });

    let mut session = asr.open_session().await.expect("开启百炼流式会话应成功");
    let mut frames_sent = 0usize;
    while let Some(frame) = rx.recv().await {
        session
            .send_audio(frame.pcm_16k_mono)
            .await
            .expect("推送音频帧应成功");
        frames_sent += 1;
    }
    stream_handle.await.unwrap().expect("WAV 模拟器推流应无错误");
    assert!(frames_sent > 0, "至少应推送 1 帧 PCM 音频");

    let asr_res = session.finish().await.expect("结束百炼流式会话应成功");
    println!(
        "[live-smoke] ASR sent {frames_sent} frames, transcript = {:?}, usage = {:?}",
        asr_res.text, asr_res.usage
    );

    // 2. Real Qwen written-expression polishing contract check
    let polisher = OpenAiCompatiblePolisher::new(OpenAiPolishConfig::new(
        llm_url,
        cfg.api_key.clone(),
        cfg.polish_model.clone(),
    ))
    .expect("初始化 Qwen 润色客户端应成功");

    polisher
        .test_connection()
        .await
        .expect("百炼 Qwen 接口连通性校验应成功");

    let spoken = "嗯那个明天下午三点，不对四点，我们在三楼会议室讨论一下 tauri 和 api key 的接入方案";
    let polish_res = polisher.polish(spoken).await.expect("Qwen 润色请求应成功");
    let polished = polish_res.text;
    println!(
        "[live-smoke] Polished output = {polished:?}, usage = {:?}",
        polish_res.usage
    );

    assert!(!polished.trim().is_empty(), "润色结果不应为空");
    assert!(
        polished.contains("四点") || polished.contains("4点") || polished.contains("4 点"),
        "应保留说话人自我纠正后的最终时间（四点），实际输出: {polished}"
    );
    assert!(
        !polished.contains("嗯那个"),
        "应去除口头禅“嗯那个”，实际输出: {polished}"
    );
}
