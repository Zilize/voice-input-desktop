import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  ApiProvider,
  AppStatusPayload,
  AuditQuery,
  AuditReport,
  ConnectionTestResult,
  ModelAuditSummary,
  OpenRouterKeyUsage,
  OrbUiEvent,
  PublicConfigView,
  SaveConfigPayload,
  TokenAuditEntry,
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
    : { asr: "qwen-audio-3.1-asr-flash-message", polish: "qwen3.8-flash" };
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
  polish_model: "qwen3.8-flash",
  hotkey: "alt_space",
  audio_source: {
    mode: "simulator",
    wav_path: "samples/demo_speech_16k_mono.wav",
  },
  silence_timeout_secs: 20,
  service_enabled: false,
  is_configured: false,
  settings_always_on_top: false,
  default_demo_wav: "samples/demo_speech_16k_mono.wav",
};

function createInitialMockAuditEntries(): TokenAuditEntry[] {
  const now = Date.now();
  const min = 60_000;
  const hour = 60 * min;
  return [
    {
      id: "mock-or-polish-1",
      session_id: "sess-or-001",
      timestamp_ms: now - 12 * min,
      provider: "open_router",
      model: "openai/gpt-4o-mini",
      requested_model: "openai/gpt-4o-mini",
      stage: "polish",
      trigger: "voice_input",
      status: "success",
      latency_ms: 312,
      prompt_tokens: 342,
      completion_tokens: 58,
      total_tokens: 400,
      cached_tokens: 128,
      cache_write_tokens: 0,
      reasoning_tokens: 0,
      audio_tokens: 0,
      audio_seconds: null,
      cost_usd: 0.000086,
      upstream_cost_usd: null,
      request_id: "gen-1735280102-a9f3",
      precision: "exact",
      error_message: null,
    },
    {
      id: "mock-or-asr-1",
      session_id: "sess-or-001",
      timestamp_ms: now - 12 * min - 600,
      provider: "open_router",
      model: "openai/gpt-4o-mini-transcribe",
      requested_model: "openai/gpt-4o-mini-transcribe",
      stage: "asr",
      trigger: "voice_input",
      status: "success",
      latency_ms: 486,
      prompt_tokens: 164,
      completion_tokens: 44,
      total_tokens: 208,
      cached_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: 0,
      audio_tokens: 156,
      audio_seconds: 8.4,
      cost_usd: 0.00042,
      upstream_cost_usd: null,
      request_id: "gen-1735280101-k1d2",
      precision: "exact",
      error_message: null,
    },
    {
      id: "mock-or-polish-2",
      session_id: "sess-or-002",
      timestamp_ms: now - 3 * hour,
      provider: "open_router",
      model: "google/gemini-2.5-flash-lite",
      requested_model: "google/gemini-2.5-flash-lite",
      stage: "polish",
      trigger: "voice_input",
      status: "success",
      latency_ms: 265,
      prompt_tokens: 410,
      completion_tokens: 72,
      total_tokens: 482,
      cached_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: 0,
      audio_tokens: 0,
      audio_seconds: null,
      cost_usd: 0.00007,
      upstream_cost_usd: null,
      request_id: "gen-1735269800-m4e8",
      precision: "exact",
      error_message: null,
    },
    {
      id: "mock-bailian-polish-1",
      session_id: "sess-bl-001",
      timestamp_ms: now - 26 * hour,
      provider: "bailian",
      model: "qwen-turbo",
      requested_model: "qwen-turbo",
      stage: "polish",
      trigger: "voice_input",
      status: "success",
      latency_ms: 238,
      prompt_tokens: 290,
      completion_tokens: 49,
      total_tokens: 339,
      cached_tokens: 64,
      cache_write_tokens: 0,
      reasoning_tokens: 0,
      audio_tokens: 0,
      audio_seconds: null,
      cost_usd: null,
      upstream_cost_usd: null,
      request_id: "chatcmpl-9c8a4f2b",
      precision: "exact",
      error_message: null,
    },
    {
      id: "mock-bailian-asr-1",
      session_id: "sess-bl-001",
      timestamp_ms: now - 26 * hour - 500,
      provider: "bailian",
      model: "qwen-audio-3.1-asr-flash-message",
      requested_model: "qwen-audio-3.1-asr-flash-message",
      stage: "asr",
      trigger: "voice_input",
      status: "success",
      latency_ms: 195,
      prompt_tokens: 0,
      completion_tokens: 0,
      total_tokens: 0,
      cached_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: 0,
      audio_tokens: 0,
      audio_seconds: 6.2,
      cost_usd: null,
      upstream_cost_usd: null,
      request_id: "task-7f21a9bc01e3",
      precision: "duration_only",
      error_message: null,
    },
  ];
}

let browserMockAuditEntries: TokenAuditEntry[] = createInitialMockAuditEntries();
const browserAuditListeners: Array<() => void> = [];

function notifyBrowserAuditListeners(): void {
  for (const fn of browserAuditListeners) {
    fn();
  }
}

function buildMockAuditReport(query?: AuditQuery): AuditReport {
  const includeTests = query?.include_tests ?? true;
  const sinceMs = query?.since_ms ?? null;
  const provider = query?.provider ?? null;
  const stage = query?.stage ?? null;
  const modelFilter = query?.model?.trim() || null;
  const limit = query?.limit === undefined ? 100 : query.limit;

  const availableSet = new Set<string>();
  for (const e of browserMockAuditEntries) {
    if (sinceMs !== null && e.timestamp_ms < sinceMs) continue;
    if (provider !== null && e.provider !== provider) continue;
    if (!includeTests && e.trigger === "connection_test") continue;
    availableSet.add(e.model);
  }

  const matched = browserMockAuditEntries
    .filter((e) => {
      if (sinceMs !== null && e.timestamp_ms < sinceMs) return false;
      if (provider !== null && e.provider !== provider) return false;
      if (stage !== null && e.stage !== stage) return false;
      if (!includeTests && e.trigger === "connection_test") return false;
      if (modelFilter !== null && e.model !== modelFilter) return false;
      return true;
    })
    .sort((a, b) => b.timestamp_ms - a.timestamp_ms || b.id.localeCompare(a.id));

  const totals = {
    request_count: 0,
    success_count: 0,
    error_count: 0,
    prompt_tokens: 0,
    completion_tokens: 0,
    total_tokens: 0,
    cached_tokens: 0,
    cache_write_tokens: 0,
    reasoning_tokens: 0,
    audio_tokens: 0,
    audio_seconds: 0,
    exact_cost_usd: 0,
    exact_cost_requests: 0,
    upstream_cost_usd: 0,
    avg_latency_ms: 0,
  };
  let totalLatency = 0;

  const grouped = new Map<
    string,
    { summary: ModelAuditSummary; totalLatency: number }
  >();

  for (const e of matched) {
    totals.request_count += 1;
    if (e.status === "success") totals.success_count += 1;
    else totals.error_count += 1;
    totals.prompt_tokens += e.prompt_tokens;
    totals.completion_tokens += e.completion_tokens;
    totals.total_tokens += e.total_tokens;
    totals.cached_tokens += e.cached_tokens;
    totals.cache_write_tokens += e.cache_write_tokens;
    totals.reasoning_tokens += e.reasoning_tokens;
    totals.audio_tokens += e.audio_tokens;
    if (e.audio_seconds !== null) totals.audio_seconds += e.audio_seconds;
    if (e.cost_usd !== null) {
      totals.exact_cost_usd += e.cost_usd;
      totals.exact_cost_requests += 1;
    }
    if (e.upstream_cost_usd !== null) {
      totals.upstream_cost_usd += e.upstream_cost_usd;
    }
    totalLatency += e.latency_ms;

    const key = `${e.provider}::${e.model}::${e.stage}`;
    let bucket = grouped.get(key);
    if (!bucket) {
      bucket = {
        totalLatency: 0,
        summary: {
          provider: e.provider,
          model: e.model,
          stage: e.stage,
          request_count: 0,
          success_count: 0,
          error_count: 0,
          prompt_tokens: 0,
          completion_tokens: 0,
          total_tokens: 0,
          cached_tokens: 0,
          cache_write_tokens: 0,
          reasoning_tokens: 0,
          audio_tokens: 0,
          audio_seconds: 0,
          exact_cost_usd: 0,
          exact_cost_requests: 0,
          upstream_cost_usd: 0,
          avg_latency_ms: 0,
          last_used_ms: 0,
        },
      };
      grouped.set(key, bucket);
    }
    const s = bucket.summary;
    s.request_count += 1;
    if (e.status === "success") s.success_count += 1;
    else s.error_count += 1;
    s.prompt_tokens += e.prompt_tokens;
    s.completion_tokens += e.completion_tokens;
    s.total_tokens += e.total_tokens;
    s.cached_tokens += e.cached_tokens;
    s.cache_write_tokens += e.cache_write_tokens;
    s.reasoning_tokens += e.reasoning_tokens;
    s.audio_tokens += e.audio_tokens;
    if (e.audio_seconds !== null) s.audio_seconds += e.audio_seconds;
    if (e.cost_usd !== null) {
      s.exact_cost_usd += e.cost_usd;
      s.exact_cost_requests += 1;
    }
    if (e.upstream_cost_usd !== null) {
      s.upstream_cost_usd += e.upstream_cost_usd;
    }
    bucket.totalLatency += e.latency_ms;
    if (e.timestamp_ms > s.last_used_ms) s.last_used_ms = e.timestamp_ms;
  }

  totals.avg_latency_ms =
    totals.request_count > 0
      ? Math.floor(totalLatency / totals.request_count)
      : 0;

  const by_model = Array.from(grouped.values())
    .map((b) => ({
      ...b.summary,
      avg_latency_ms:
        b.summary.request_count > 0
          ? Math.floor(b.totalLatency / b.summary.request_count)
          : 0,
    }))
    .sort(
      (a, b) =>
        b.total_tokens - a.total_tokens ||
        b.exact_cost_usd - a.exact_cost_usd ||
        b.audio_seconds - a.audio_seconds ||
        b.request_count - a.request_count ||
        a.model.localeCompare(b.model),
    );

  const entries = limit === null ? matched : matched.slice(0, limit);
  return {
    totals,
    by_model,
    entries,
    total_entries_matched: matched.length,
    available_models: Array.from(availableSet).sort(),
  };
}

function csvEscape(val: string): string {
  if (/[,"\n\r]/.test(val)) {
    return `"${val.replace(/"/g, '""')}"`;
  }
  return val;
}

function renderMockCsv(entries: TokenAuditEntry[]): string {
  const header =
    "\uFEFFtimestamp_ms,session_id,provider,stage,trigger,status,model,requested_model,prompt_tokens,completion_tokens,total_tokens,cached_tokens,cache_write_tokens,reasoning_tokens,audio_tokens,audio_seconds,cost_usd,upstream_cost_usd,latency_ms,precision,request_id,error_message\n";
  const rows = entries.map((e) =>
    [
      String(e.timestamp_ms),
      csvEscape(e.session_id),
      csvEscape(e.provider === "open_router" ? "OpenRouter" : "阿里云百炼"),
      csvEscape(e.stage === "asr" ? "语音识别" : "书面润色"),
      csvEscape(e.trigger === "voice_input" ? "语音输入" : "连接测试"),
      e.status,
      csvEscape(e.model),
      csvEscape(e.requested_model),
      String(e.prompt_tokens),
      String(e.completion_tokens),
      String(e.total_tokens),
      String(e.cached_tokens),
      String(e.cache_write_tokens),
      String(e.reasoning_tokens),
      String(e.audio_tokens),
      e.audio_seconds !== null ? e.audio_seconds.toFixed(3) : "",
      e.cost_usd !== null ? e.cost_usd.toFixed(8) : "",
      e.upstream_cost_usd !== null ? e.upstream_cost_usd.toFixed(8) : "",
      String(e.latency_ms),
      e.precision,
      csvEscape(e.request_id ?? ""),
      csvEscape(e.error_message ?? ""),
    ].join(","),
  );
  return header + rows.join("\n") + (rows.length > 0 ? "\n" : "");
}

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
      settings_always_on_top:
        payload.settings_always_on_top ??
        browserMockConfig.settings_always_on_top,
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

    const now = Date.now();
    const defaults = defaultModelsFor(payload.provider);
    const asrModel = payload.asr_model.trim() || defaults.asr;
    const polishModel = payload.polish_model.trim() || defaults.polish;
    const sessId = `test-${now}`;
    browserMockAuditEntries.unshift(
      {
        id: `mock-test-polish-${now}`,
        session_id: sessId,
        timestamp_ms: now,
        provider: payload.provider,
        model: polishModel,
        requested_model: polishModel,
        stage: "polish",
        trigger: "connection_test",
        status: "success",
        latency_ms: 215,
        prompt_tokens: 14,
        completion_tokens: 2,
        total_tokens: 16,
        cached_tokens: 0,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        audio_tokens: 0,
        audio_seconds: null,
        cost_usd: payload.provider === "open_router" ? 0.0000042 : null,
        upstream_cost_usd: null,
        request_id: `probe-llm-${now.toString(36)}`,
        precision: "exact",
        error_message: null,
      },
      {
        id: `mock-test-asr-${now}`,
        session_id: sessId,
        timestamp_ms: now - 120,
        provider: payload.provider,
        model: asrModel,
        requested_model: asrModel,
        stage: "asr",
        trigger: "connection_test",
        status: "success",
        latency_ms: 180,
        prompt_tokens: payload.provider === "open_router" ? 12 : 0,
        completion_tokens: 0,
        total_tokens: payload.provider === "open_router" ? 12 : 0,
        cached_tokens: 0,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        audio_tokens: payload.provider === "open_router" ? 12 : 0,
        audio_seconds: payload.provider === "open_router" ? 0.25 : null,
        cost_usd: payload.provider === "open_router" ? 0.000012 : null,
        upstream_cost_usd: null,
        request_id: `probe-asr-${now.toString(36)}`,
        precision: payload.provider === "open_router" ? "exact" : "unreported",
        error_message: null,
      },
    );
    notifyBrowserAuditListeners();

    return {
      ok: true,
      message: `连接正常：${label} 识别与润色参数校验通过`,
    };
  }
  return invoke<ConnectionTestResult>("test_api_connection", { payload });
}

export async function getTokenAuditReport(
  query?: AuditQuery,
): Promise<AuditReport> {
  if (!hasNativeTauri()) {
    return buildMockAuditReport(query);
  }
  return invoke<AuditReport>("get_token_audit_report", {
    query: query ?? null,
  });
}

export async function exportTokenAudit(
  format: "csv" | "json",
  query?: AuditQuery,
): Promise<string> {
  if (!hasNativeTauri()) {
    const report = buildMockAuditReport({ ...(query ?? {}), limit: null });
    return format === "csv"
      ? renderMockCsv(report.entries)
      : JSON.stringify(report, null, 2);
  }
  return invoke<string>("export_token_audit", {
    query: query ?? null,
    format,
  });
}

export async function clearTokenAudit(): Promise<void> {
  if (!hasNativeTauri()) {
    browserMockAuditEntries = [];
    notifyBrowserAuditListeners();
    return;
  }
  await invoke("clear_token_audit");
}

export async function getOpenRouterKeyUsage(): Promise<OpenRouterKeyUsage> {
  if (!hasNativeTauri()) {
    if (browserMockConfig.provider !== "open_router") {
      throw new Error("当前服务商不是 OpenRouter，无法查询 OpenRouter Key 额度");
    }
    if (!browserMockConfig.has_api_key) {
      throw new Error("请先配置 OpenRouter API Key");
    }
    return {
      label: browserMockConfig.api_key_masked || "sk-or-v1-••••",
      usage_usd: 1.248,
      usage_daily_usd: 0.042,
      usage_weekly_usd: 0.318,
      usage_monthly_usd: 1.248,
      byok_usage_usd: 0,
      limit_usd: 20,
      limit_remaining_usd: 18.752,
      limit_reset: "monthly",
      is_free_tier: false,
    };
  }
  return invoke<OpenRouterKeyUsage>("get_openrouter_key_usage");
}

export async function listenAuditUpdated(
  handler: () => void,
): Promise<UnlistenFn> {
  if (!hasNativeTauri()) {
    browserAuditListeners.push(handler);
    return () => {
      const idx = browserAuditListeners.indexOf(handler);
      if (idx >= 0) browserAuditListeners.splice(idx, 1);
    };
  }
  return listen("app:audit-updated", () => handler());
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

export async function setSettingsAlwaysOnTop(
  enabled: boolean,
): Promise<PublicConfigView> {
  if (!hasNativeTauri()) {
    browserMockConfig = {
      ...browserMockConfig,
      settings_always_on_top: enabled,
    };
    return { ...browserMockConfig };
  }
  return invoke<PublicConfigView>("set_settings_always_on_top", { enabled });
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
