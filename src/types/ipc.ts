export type ApiProvider = "bailian" | "open_router";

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
  provider: ApiProvider;
  base_url: string;
  api_key_masked: string;
  has_api_key: boolean;
  custom_ws_url: string | null;
  asr_model: string;
  polish_model: string;
  hotkey: HotkeyPreset;
  audio_source: AudioSourceConfig;
  silence_timeout_secs: number;
  service_enabled: boolean;
  is_configured: boolean;
  settings_always_on_top: boolean;
  default_demo_wav: string;
}

export interface SaveConfigPayload {
  provider: ApiProvider;
  base_url: string;
  api_key: string;
  custom_ws_url: string | null;
  asr_model: string;
  polish_model: string;
  hotkey: HotkeyPreset;
  audio_source: AudioSourceConfig;
  silence_timeout_secs: number;
  service_enabled: boolean;
  settings_always_on_top?: boolean;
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

export type AuditStage = "asr" | "polish";

export type AuditTrigger = "voice_input" | "connection_test";

export type AuditStatus = "success" | "error";

export type UsagePrecision = "exact" | "duration_only" | "unreported";

export interface TokenAuditEntry {
  id: string;
  session_id: string;
  timestamp_ms: number;
  provider: ApiProvider;
  model: string;
  requested_model: string;
  stage: AuditStage;
  trigger: AuditTrigger;
  status: AuditStatus;
  latency_ms: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  cached_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  audio_tokens: number;
  audio_seconds: number | null;
  cost_usd: number | null;
  upstream_cost_usd: number | null;
  request_id: string | null;
  precision: UsagePrecision;
  error_message: string | null;
}

export interface AuditQuery {
  since_ms?: number | null;
  provider?: ApiProvider | null;
  model?: string | null;
  stage?: AuditStage | null;
  include_tests?: boolean;
  limit?: number | null;
}

export interface AuditTotals {
  request_count: number;
  success_count: number;
  error_count: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  cached_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  audio_tokens: number;
  audio_seconds: number;
  exact_cost_usd: number;
  exact_cost_requests: number;
  upstream_cost_usd: number;
  avg_latency_ms: number;
}

export interface ModelAuditSummary {
  provider: ApiProvider;
  model: string;
  stage: AuditStage;
  request_count: number;
  success_count: number;
  error_count: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  cached_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  audio_tokens: number;
  audio_seconds: number;
  exact_cost_usd: number;
  exact_cost_requests: number;
  upstream_cost_usd: number;
  avg_latency_ms: number;
  last_used_ms: number;
}

export interface AuditReport {
  totals: AuditTotals;
  by_model: ModelAuditSummary[];
  entries: TokenAuditEntry[];
  total_entries_matched: number;
  available_models: string[];
}

export interface OpenRouterKeyUsage {
  label: string;
  usage_usd: number;
  usage_daily_usd: number;
  usage_weekly_usd: number;
  usage_monthly_usd: number;
  byok_usage_usd: number;
  limit_usd: number | null;
  limit_remaining_usd: number | null;
  limit_reset: string | null;
  is_free_tier: boolean;
}
