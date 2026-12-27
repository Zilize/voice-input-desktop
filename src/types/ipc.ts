export type BailianRegion = "beijing" | "singapore";

export type HotkeyPreset =
  | "alt_space"
  | "right_alt"
  | "right_ctrl"
  | "ctrl_shift_space";

export type AudioSourceConfig =
  | { mode: "microphone"; device_name: string | null }
  | { mode: "simulator"; wav_path: string };

export type SessionState =
  | "unconfigured"
  | "idle"
  | "listening"
  | "finalizing"
  | "polishing"
  | "injecting"
  | "feedback";

export interface PublicConfigView {
  region: BailianRegion;
  workspace_id: string;
  api_key_masked: string;
  has_api_key: boolean;
  custom_ws_url: string | null;
  custom_llm_base_url: string | null;
  asr_model: string;
  polish_model: string;
  hotkey: HotkeyPreset;
  audio_source: AudioSourceConfig;
  silence_timeout_secs: number;
  service_enabled: boolean;
  is_configured: boolean;
  default_demo_wav: string;
}

export interface SaveConfigPayload {
  region: BailianRegion;
  workspace_id: string;
  api_key: string;
  custom_ws_url: string | null;
  custom_llm_base_url: string | null;
  asr_model: string;
  polish_model: string;
  hotkey: HotkeyPreset;
  audio_source: AudioSourceConfig;
  silence_timeout_secs: number;
  service_enabled: boolean;
}

export interface ConnectionTestResult {
  ok: boolean;
  message: string;
}

export interface AppStatusPayload {
  state: SessionState;
  is_configured: boolean;
  service_enabled: boolean;
}

export type OrbUiEvent =
  | { kind: "show" }
  | { kind: "listening" }
  | { kind: "audio_level"; level: number }
  | { kind: "polishing" }
  | { kind: "done" }
  | { kind: "fallback"; message: string }
  | { kind: "error"; message: string }
  | { kind: "hide" };
