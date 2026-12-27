import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppStatusPayload,
  ConnectionTestResult,
  OrbUiEvent,
  PublicConfigView,
  SaveConfigPayload,
} from "../types/ipc";

export interface VoiceInputTestBridge {
  stateListeners: Array<(payload: OrbUiEvent) => void>;
  levelListeners: Array<(level: number) => void>;
  fadeOutDoneCount: number;
  previewCalls: number;
  emitOrbState: (payload: OrbUiEvent) => void;
  emitAudioLevel: (level: number) => void;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
    __VOICE_INPUT_TEST_BRIDGE__?: VoiceInputTestBridge;
  }
}

function hasNativeTauri(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

function testBridge(): VoiceInputTestBridge | undefined {
  return typeof window !== "undefined" ? window.__VOICE_INPUT_TEST_BRIDGE__ : undefined;
}

export function isTauriRuntime(): boolean {
  return hasNativeTauri() || Boolean(testBridge());
}

let browserMockConfig: PublicConfigView = {
  region: "beijing",
  workspace_id: "",
  api_key_masked: "",
  has_api_key: false,
  custom_ws_url: null,
  custom_llm_base_url: null,
  asr_model: "qwen-audio-3.1-asr-flash-message",
  polish_model: "qwen-turbo",
  hotkey: "alt_space",
  audio_source: { mode: "simulator", wav_path: "samples/demo_speech_16k_mono.wav" },
  silence_timeout_secs: 20,
  service_enabled: false,
  is_configured: false,
  default_demo_wav: "samples/demo_speech_16k_mono.wav",
};

export async function getConfig(): Promise<PublicConfigView> {
  if (!hasNativeTauri()) {
    return { ...browserMockConfig };
  }
  return invoke<PublicConfigView>("get_config");
}

export async function saveConfig(payload: SaveConfigPayload): Promise<PublicConfigView> {
  if (!hasNativeTauri()) {
    const hasKey = Boolean(payload.api_key.trim()) || browserMockConfig.has_api_key;
    const isConfigured = hasKey && Boolean(payload.workspace_id.trim());
    browserMockConfig = {
      ...browserMockConfig,
      region: payload.region,
      workspace_id: payload.workspace_id.trim(),
      has_api_key: hasKey,
      api_key_masked: payload.api_key.trim()
        ? `${payload.api_key.trim().slice(0, 4)}••••${payload.api_key.trim().slice(-4)}`
        : browserMockConfig.api_key_masked,
      custom_ws_url: payload.custom_ws_url,
      custom_llm_base_url: payload.custom_llm_base_url,
      asr_model: payload.asr_model,
      polish_model: payload.polish_model,
      hotkey: payload.hotkey,
      audio_source: payload.audio_source,
      silence_timeout_secs: payload.silence_timeout_secs,
      is_configured: isConfigured,
      service_enabled: isConfigured && payload.service_enabled,
    };
    return { ...browserMockConfig };
  }
  return invoke<PublicConfigView>("save_config", { payload });
}

export async function testBailianConnection(
  payload: SaveConfigPayload,
): Promise<ConnectionTestResult> {
  if (!hasNativeTauri()) {
    if (!payload.workspace_id.trim() || (!payload.api_key.trim() && !browserMockConfig.has_api_key)) {
      return { ok: false, message: "请先填写阿里云百炼 API Key 与 Workspace ID" };
    }
    return { ok: true, message: "浏览器预览模式：表单参数格式校验通过" };
  }
  return invoke<ConnectionTestResult>("test_bailian_connection", { payload });
}

export async function listAudioDevices(): Promise<string[]> {
  if (!hasNativeTauri()) {
    return [];
  }
  return invoke<string[]>("list_audio_devices");
}

export async function setServiceEnabled(enabled: boolean): Promise<PublicConfigView> {
  if (!hasNativeTauri()) {
    if (enabled && !browserMockConfig.is_configured) {
      throw new Error("请先配置阿里云百炼 API Key 和 Workspace ID 后再启用");
    }
    browserMockConfig = { ...browserMockConfig, service_enabled: enabled };
    return { ...browserMockConfig };
  }
  return invoke<PublicConfigView>("set_service_enabled", { enabled });
}

export async function previewOrbUi(): Promise<void> {
  if (!hasNativeTauri()) {
    const bridge = testBridge();
    if (bridge) {
      bridge.previewCalls += 1;
    }
    return;
  }
  await invoke("preview_orb_ui");
}

export async function notifyOrbFadeOutDone(): Promise<void> {
  if (!hasNativeTauri()) {
    const bridge = testBridge();
    if (bridge) {
      bridge.fadeOutDoneCount += 1;
    }
    return;
  }
  await invoke("orb_fade_out_done");
}

export async function listenConfigStatus(
  handler: (payload: AppStatusPayload) => void,
): Promise<UnlistenFn> {
  if (!hasNativeTauri()) {
    return () => {};
  }
  return listen<AppStatusPayload>("app:config-status", (evt) => handler(evt.payload));
}

export async function listenOrbState(
  handler: (payload: OrbUiEvent) => void,
): Promise<UnlistenFn> {
  if (!hasNativeTauri()) {
    const bridge = testBridge();
    if (!bridge) {
      return () => {};
    }
    bridge.stateListeners.push(handler);
    return () => {
      bridge.stateListeners = bridge.stateListeners.filter((fn) => fn !== handler);
    };
  }
  return listen<OrbUiEvent>("orb:state", (evt) => handler(evt.payload));
}

export async function listenOrbAudioLevel(
  handler: (level: number) => void,
): Promise<UnlistenFn> {
  if (!hasNativeTauri()) {
    const bridge = testBridge();
    if (!bridge) {
      return () => {};
    }
    bridge.levelListeners.push(handler);
    return () => {
      bridge.levelListeners = bridge.levelListeners.filter((fn) => fn !== handler);
    };
  }
  return listen<{ level: number }>("orb:audio-level", (evt) => handler(evt.payload.level));
}
