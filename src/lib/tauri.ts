import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  ApiProvider,
  AppStatusPayload,
  ConnectionTestResult,
  OrbUiEvent,
  PublicConfigView,
  SaveConfigPayload,
} from "../types/ipc";

export const DEFAULT_BAILIAN_BASE_URL =
  "https://dashscope.aliyuncs.com/compatible-mode/v1";
export const BAILIAN_SINGAPORE_BASE_URL =
  "https://dashscope-intl.aliyuncs.com/compatible-mode/v1";
export const DEFAULT_OPENROUTER_BASE_URL = "https://openrouter.ai/api/v1";

export function defaultBaseUrlFor(provider: ApiProvider): string {
  return provider === "open_router"
    ? DEFAULT_OPENROUTER_BASE_URL
    : DEFAULT_BAILIAN_BASE_URL;
}

export function defaultModelsFor(provider: ApiProvider): {
  asr: string;
  polish: string;
} {
  return provider === "open_router"
    ? { asr: "openai/gpt-4o-mini-transcribe", polish: "openai/gpt-4o-mini" }
    : { asr: "qwen-audio-3.1-asr-flash-message", polish: "qwen-turbo" };
}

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

export function hasNativeTauri(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

function testBridge(): VoiceInputTestBridge | undefined {
  return typeof window !== "undefined"
    ? window.__VOICE_INPUT_TEST_BRIDGE__
    : undefined;
}

export function isTauriRuntime(): boolean {
  return hasNativeTauri() || Boolean(testBridge());
}

function isValidHttpUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw.trim());
    return (parsed.protocol === "http:" || parsed.protocol === "https:") && Boolean(parsed.hostname);
  } catch {
    return false;
  }
}

function maskKey(secret: string): string {
  const trimmed = secret.trim();
  if (!trimmed) return "";
  if (trimmed.length <= 8) return "*".repeat(trimmed.length);
  return `${trimmed.slice(0, 4)}••••${trimmed.slice(-4)}`;
}

let browserMockConfig: PublicConfigView = {
  provider: "bailian",
  base_url: DEFAULT_BAILIAN_BASE_URL,
  api_key_masked: "",
  has_api_key: false,
  custom_ws_url: null,
  asr_model: "qwen-audio-3.1-asr-flash-message",
  polish_model: "qwen-turbo",
  hotkey: "alt_space",
  audio_source: {
    mode: "simulator",
    wav_path: "samples/demo_speech_16k_mono.wav",
  },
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

export async function saveConfig(
  payload: SaveConfigPayload,
): Promise<PublicConfigView> {
  if (!hasNativeTauri()) {
    const providerChanged = browserMockConfig.provider !== payload.provider;
    const effectiveBase =
      payload.base_url.trim() || defaultBaseUrlFor(payload.provider);
    const hasIncoming = Boolean(payload.api_key.trim());
    const hasKey = hasIncoming || (!providerChanged && browserMockConfig.has_api_key);
    const isConfigured = hasKey && isValidHttpUrl(effectiveBase);
    const models = defaultModelsFor(payload.provider);

    browserMockConfig = {
      ...browserMockConfig,
      provider: payload.provider,
      base_url: effectiveBase,
      has_api_key: hasKey,
      api_key_masked: hasIncoming
        ? maskKey(payload.api_key)
        : providerChanged
          ? ""
          : browserMockConfig.api_key_masked,
      custom_ws_url:
        payload.provider === "bailian" ? payload.custom_ws_url : null,
      asr_model: payload.asr_model.trim() || models.asr,
      polish_model: payload.polish_model.trim() || models.polish,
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

export async function testApiConnection(
  payload: SaveConfigPayload,
): Promise<ConnectionTestResult> {
  if (!hasNativeTauri()) {
    const providerChanged = browserMockConfig.provider !== payload.provider;
    const hasKey =
      Boolean(payload.api_key.trim()) ||
      (!providerChanged && browserMockConfig.has_api_key);
    const effectiveBase =
      payload.base_url.trim() || defaultBaseUrlFor(payload.provider);
    const label = payload.provider === "open_router" ? "OpenRouter" : "阿里云百炼";

    if (!hasKey) {
      return { ok: false, message: `请先填写 ${label} API Key` };
    }
    if (!isValidHttpUrl(effectiveBase)) {
      return { ok: false, message: "Base URL 格式无效" };
    }
    return {
      ok: true,
      message: `连接正常：${label} 识别与润色参数校验通过`,
    };
  }
  return invoke<ConnectionTestResult>("test_api_connection", { payload });
}

export async function listAudioDevices(): Promise<string[]> {
  if (!hasNativeTauri()) {
    return [];
  }
  return invoke<string[]>("list_audio_devices");
}

export async function setServiceEnabled(
  enabled: boolean,
): Promise<PublicConfigView> {
  if (!hasNativeTauri()) {
    if (enabled && !browserMockConfig.is_configured) {
      throw new Error("请先配置 API Key 后再启用");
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

export async function startSettingsWindowDrag(): Promise<void> {
  if (!hasNativeTauri()) return;
  try {
    await getCurrentWindow().startDragging();
  } catch {
    // Ignore drag errors outside native window context.
  }
}

export async function minimizeSettingsWindow(): Promise<void> {
  if (!hasNativeTauri()) return;
  try {
    await getCurrentWindow().minimize();
  } catch {
    // Ignore outside native window context.
  }
}

export async function closeSettingsWindow(): Promise<void> {
  if (!hasNativeTauri()) return;
  try {
    await getCurrentWindow().close();
  } catch {
    // Ignore outside native window context.
  }
}

export async function listenConfigStatus(
  handler: (payload: AppStatusPayload) => void,
): Promise<UnlistenFn> {
  if (!hasNativeTauri()) {
    return () => {};
  }
  return listen<AppStatusPayload>("app:config-status", (evt) =>
    handler(evt.payload),
  );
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
      bridge.stateListeners = bridge.stateListeners.filter(
        (fn) => fn !== handler,
      );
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
      bridge.levelListeners = bridge.levelListeners.filter(
        (fn) => fn !== handler,
      );
    };
  }
  return listen<{ level: number }>("orb:audio-level", (evt) =>
    handler(evt.payload.level),
  );
}
