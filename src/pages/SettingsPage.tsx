import { useEffect, useState } from "react";
import {
  AlertCircle,
  BarChart3,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Eye,
  EyeOff,
  HelpCircle,
  Mic,
  Minus,
  Pin,
  Play,
  SlidersHorizontal,
  Sparkles,
  X,
} from "lucide-react";
import { InfoTooltip } from "../components/InfoTooltip";
import { TokenAuditPanel } from "../components/TokenAuditPanel";
import {
  BAILIAN_SINGAPORE_BASE_URL,
  DEFAULT_BAILIAN_BASE_URL,
  closeSettingsWindow,
  defaultBaseUrlFor,
  defaultModelsFor,
  getConfig,
  hasNativeTauri,
  isTauriRuntime,
  listAudioDevices,
  listenConfigStatus,
  minimizeSettingsWindow,
  previewOrbUi,
  saveConfig,
  setServiceEnabled,
  setSettingsAlwaysOnTop,
  startSettingsWindowDrag,
  testApiConnection,
} from "../lib/tauri";
import type {
  ApiProvider,
  AudioSourceConfig,
  HotkeyPreset,
  PublicConfigView,
  SaveConfigPayload,
} from "../types/ipc";

const HOTKEY_OPTIONS: Array<{ value: HotkeyPreset; label: string }> = [
  { value: "alt_space", label: "Alt + Space" },
  { value: "right_alt", label: "右 Alt" },
  { value: "right_ctrl", label: "右 Ctrl" },
  { value: "ctrl_shift_space", label: "Ctrl + Shift + Space" },
];

const ASR_PRESETS: Record<ApiProvider, string[]> = {
  bailian: [
    "qwen-audio-3.1-asr-flash-message",
    "fun-asr-realtime",
    "qwen-audio-3.1-asr-flash-streaming",
    "paraformer-realtime-v2",
  ],
  open_router: [
    "openai/gpt-4o-mini-transcribe",
    "openai/whisper-large-v3-turbo",
    "openai/whisper-1",
    "qwen/qwen-audio-3.1-asr-flash",
  ],
};

const POLISH_PRESETS: Record<ApiProvider, string[]> = {
  bailian: ["qwen3.8-flash", "qwen3.7-flash", "qwen3.6-flash", "qwen3.7-plus"],
  open_router: [
    "openai/gpt-4o-mini",
    "google/gemini-2.5-flash-lite",
    "qwen/qwen3.8-flash",
  ],
};

export function SettingsPage() {
  const [config, setConfig] = useState<PublicConfigView | null>(null);
  const [devices, setDevices] = useState<string[]>([]);
  const [activeTab, setActiveTab] = useState<"config" | "audit">("config");

  // Form state
  const [provider, setProvider] = useState<ApiProvider>("bailian");
  const [baseUrl, setBaseUrl] = useState(DEFAULT_BAILIAN_BASE_URL);
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [hotkey, setHotkey] = useState<HotkeyPreset>("alt_space");
  const [audioMode, setAudioMode] = useState<"microphone" | "simulator">("microphone");
  const [micDevice, setMicDevice] = useState<string>("");
  const [simWavPath, setSimWavPath] = useState<string>("samples/demo_speech_16k_mono.wav");
  const [asrModel, setAsrModel] = useState("qwen-audio-3.1-asr-flash-message");
  const [polishModel, setPolishModel] = useState("qwen3.8-flash");
  const [silenceTimeout, setSilenceTimeout] = useState(20);
  const [customWsUrl, setCustomWsUrl] = useState("");
  const [alwaysOnTop, setAlwaysOnTop] = useState(false);

  const [showAdvanced, setShowAdvanced] = useState(false);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [feedback, setFeedback] = useState<{ ok: boolean; text: string } | null>(null);

  // Enable transparent frameless document background in native Tauri window.
  useEffect(() => {
    if (hasNativeTauri()) {
      document.documentElement.classList.add("settings-frameless");
    }
    return () => {
      document.documentElement.classList.remove("settings-frameless");
    };
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      const [cfg, devs] = await Promise.all([getConfig(), listAudioDevices()]);
      setDevices(devs);
      hydrateForm(cfg, devs);
      unlisten = await listenConfigStatus((status) => {
        setConfig((prev) =>
          prev
            ? {
                ...prev,
                is_configured: status.is_configured,
                service_enabled: status.service_enabled,
              }
            : prev,
        );
      });
    })();
    return () => {
      unlisten?.();
    };
  }, []);

  function hydrateForm(cfg: PublicConfigView, availableDevs: string[]) {
    setConfig(cfg);
    setProvider(cfg.provider);
    setBaseUrl(cfg.base_url || defaultBaseUrlFor(cfg.provider));
    setApiKeyInput("");
    setHotkey(cfg.hotkey);
    setAsrModel(cfg.asr_model);
    setPolishModel(cfg.polish_model);
    setSilenceTimeout(cfg.silence_timeout_secs);
    setCustomWsUrl(cfg.custom_ws_url ?? "");
    setAlwaysOnTop(Boolean(cfg.settings_always_on_top));

    if (cfg.audio_source.mode === "simulator") {
      setAudioMode("simulator");
      setSimWavPath(cfg.audio_source.wav_path || cfg.default_demo_wav);
    } else if (availableDevs.length === 0 && !cfg.is_configured) {
      setAudioMode("simulator");
      setSimWavPath(cfg.default_demo_wav);
    } else {
      setAudioMode("microphone");
      setMicDevice(cfg.audio_source.device_name ?? "");
      setSimWavPath(cfg.default_demo_wav);
    }
  }

  function handleProviderChange(next: ApiProvider) {
    if (next === provider) return;
    setProvider(next);
    setFeedback(null);
    setApiKeyInput("");

    if (config && config.provider === next) {
      setBaseUrl(config.base_url || defaultBaseUrlFor(next));
      setAsrModel(config.asr_model);
      setPolishModel(config.polish_model);
      setCustomWsUrl(config.custom_ws_url ?? "");
    } else {
      const defaults = defaultModelsFor(next);
      setBaseUrl(defaultBaseUrlFor(next));
      setAsrModel(defaults.asr);
      setPolishModel(defaults.polish);
      setCustomWsUrl("");
    }
  }

  function buildPayload(enableAfterSave: boolean): SaveConfigPayload {
    const audio_source: AudioSourceConfig =
      audioMode === "simulator"
        ? {
            mode: "simulator",
            wav_path:
              simWavPath.trim() ||
              config?.default_demo_wav ||
              "samples/demo_speech_16k_mono.wav",
          }
        : { mode: "microphone", device_name: micDevice.trim() || null };

    return {
      provider,
      base_url: baseUrl.trim() || defaultBaseUrlFor(provider),
      api_key: apiKeyInput.trim(),
      custom_ws_url: provider === "bailian" ? customWsUrl.trim() || null : null,
      asr_model: asrModel.trim() || defaultModelsFor(provider).asr,
      polish_model: polishModel.trim() || defaultModelsFor(provider).polish,
      hotkey,
      audio_source,
      silence_timeout_secs: silenceTimeout,
      service_enabled: enableAfterSave,
      settings_always_on_top: alwaysOnTop,
    };
  }

  const sameSavedProvider = Boolean(config && config.provider === provider);
  const hasSavedKeyForCurrentProvider = sameSavedProvider && Boolean(config?.has_api_key);
  const hasPendingCredentials =
    (Boolean(apiKeyInput.trim()) || hasSavedKeyForCurrentProvider) &&
    Boolean(baseUrl.trim());

  async function handleTest() {
    setTesting(true);
    setFeedback(null);
    try {
      const res = await testApiConnection(
        buildPayload(config?.service_enabled ?? false),
      );
      setFeedback({ ok: res.ok, text: res.message });
    } catch (err) {
      setFeedback({ ok: false, text: String(err) });
    } finally {
      setTesting(false);
    }
  }

  async function handleSave(enableService: boolean) {
    setSaving(true);
    setFeedback(null);
    try {
      const updated = await saveConfig(buildPayload(enableService));
      setConfig(updated);
      setApiKeyInput("");
      if (updated.is_configured && updated.service_enabled) {
        setFeedback({ ok: true, text: "已保存并启用" });
      } else if (!updated.is_configured) {
        setFeedback({ ok: false, text: "请填写有效的 Base URL 与 API Key" });
      } else {
        setFeedback({ ok: true, text: "配置已保存" });
      }
    } catch (err) {
      setFeedback({ ok: false, text: String(err) });
    } finally {
      setSaving(false);
    }
  }

  async function handleToggleEnabled() {
    if (!config?.is_configured) return;
    setFeedback(null);
    try {
      const updated = await setServiceEnabled(!config.service_enabled);
      setConfig(updated);
    } catch (err) {
      setFeedback({ ok: false, text: String(err) });
    }
  }

  async function handleToggleAlwaysOnTop() {
    const next = !alwaysOnTop;
    setAlwaysOnTop(next);
    try {
      const updated = await setSettingsAlwaysOnTop(next);
      setConfig(updated);
      setAlwaysOnTop(updated.settings_always_on_top);
    } catch (err) {
      setAlwaysOnTop(!next);
      setFeedback({ ok: false, text: String(err) });
    }
  }

  function handleTitlebarMouseDown(e: React.MouseEvent<HTMLElement>) {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement;
    if (target.closest("button, a, input, select")) return;
    void startSettingsWindowDrag();
  }

  const currentHotkeyLabel =
    HOTKEY_OPTIONS.find((o) => o.value === hotkey)?.label ?? "Alt + Space";
  const native = hasNativeTauri();

  return (
    <div
      className={
        native
          ? "h-screen w-screen px-7 pt-6 pb-8 bg-transparent select-none"
          : "h-screen w-screen flex items-center justify-center p-4 bg-[radial-gradient(circle_at_top,_#f1f5f9_0%,_#e2e8f0_100%)] select-none"
      }
    >
      {/* Custom Frameless Window Surface */}
      <div
        data-testid="settings-window"
        className={`flex flex-col overflow-hidden rounded-[20px] border border-slate-900/[0.09] bg-gradient-to-b from-white via-white to-slate-50/95 text-slate-900 shadow-[0_6px_16px_-4px_rgba(15,23,42,0.18),0_2px_6px_-2px_rgba(15,23,42,0.08)] ${
          native
            ? "h-full w-full"
            : "w-full max-w-[496px] h-[596px] max-h-full"
        }`}
      >
        {/* Custom Draggable Titlebar */}
        <header
          data-tauri-drag-region
          data-testid="custom-titlebar"
          onMouseDown={handleTitlebarMouseDown}
          className="relative flex h-12 shrink-0 items-center justify-between border-b border-slate-100/90 bg-white/80 px-4 backdrop-blur-md cursor-default"
        >
          <div className="flex items-center gap-2.5" data-tauri-drag-region>
            <div className="flex h-7 w-7 items-center justify-center rounded-full bg-slate-900 text-sky-400 shadow-xs">
              <Mic className="h-3.5 w-3.5" />
            </div>
            <span className="text-[13.5px] font-semibold tracking-tight text-slate-900">
              Voice Input
            </span>

            {/* Compact Status Pill */}
            <button
              type="button"
              disabled={!config?.is_configured}
              onClick={() => void handleToggleEnabled()}
              className={`ml-0.5 inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11px] font-medium transition ${
                !config?.is_configured
                  ? "cursor-not-allowed bg-amber-50 text-amber-700 ring-1 ring-amber-200/80"
                  : config.service_enabled
                    ? "bg-emerald-50 text-emerald-700 ring-1 ring-emerald-200/80 hover:bg-emerald-100/80"
                    : "bg-slate-100 text-slate-600 ring-1 ring-slate-200/80 hover:bg-slate-200/70"
              }`}
              title={
                !config?.is_configured
                  ? "保存 API Key 后自动解锁"
                  : config.service_enabled
                    ? "点击暂停全局监听"
                    : "点击恢复全局监听"
              }
            >
              <span
                className={`h-1.5 w-1.5 rounded-full ${
                  !config?.is_configured
                    ? "bg-amber-500"
                    : config.service_enabled
                      ? "bg-emerald-500"
                      : "bg-slate-400"
                }`}
              />
              {!config?.is_configured
                ? "未配置"
                : config.service_enabled
                  ? "运行中"
                  : "已暂停"}
            </button>
          </div>

          {/* Right Utility & Window Controls */}
          <div className="flex items-center gap-1">
            {isTauriRuntime() ? (
              <button
                type="button"
                aria-label="预览悬浮球"
                title="预览悬浮球"
                onClick={() => void previewOrbUi()}
                className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-slate-400 hover:bg-slate-100 hover:text-slate-700 transition"
              >
                <Play className="h-3.5 w-3.5" />
              </button>
            ) : (
              <a
                href="#/orb"
                aria-label="预览悬浮球"
                title="预览悬浮球"
                className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-slate-400 hover:bg-slate-100 hover:text-slate-700 transition"
              >
                <Play className="h-3.5 w-3.5" />
              </a>
            )}

            <button
              type="button"
              aria-label="窗口置顶"
              aria-pressed={alwaysOnTop}
              title={alwaysOnTop ? "取消总是置顶" : "窗口总是置顶"}
              onClick={() => void handleToggleAlwaysOnTop()}
              className={`inline-flex h-7 w-7 items-center justify-center rounded-lg transition ${
                alwaysOnTop
                  ? "bg-sky-50 text-sky-600 ring-1 ring-sky-200/80 hover:bg-sky-100/80"
                  : "text-slate-400 hover:bg-slate-100 hover:text-slate-700"
              }`}
            >
              <Pin
                className={`h-3.5 w-3.5 transition-transform ${
                  alwaysOnTop ? "rotate-0 fill-sky-500/20" : "rotate-45"
                }`}
              />
            </button>

            {/* Usage Guide Hover Popover */}
            <InfoTooltip
              label="使用说明"
              align="right"
              placement="bottom"
              widthClass="w-72"
              trigger={<HelpCircle className="h-3.5 w-3.5" />}
              triggerClassName="inline-flex h-7 w-7 items-center justify-center rounded-lg text-slate-400 hover:bg-slate-100 hover:text-slate-700 focus:outline-none focus-visible:ring-2 focus-visible:ring-sky-400/50 transition"
              content={
                <div className="space-y-2">
                  <div className="font-semibold text-white">快捷使用</div>
                  <div className="space-y-1.5 text-slate-200">
                    <div>
                      1. 任意输入框短按{" "}
                      <kbd className="rounded bg-white/15 px-1.5 py-0.5 font-mono text-[10.5px] text-white">
                        {currentHotkeyLabel}
                      </kbd>{" "}
                      松开开始说话，每说完一句停顿即自动分段润色上屏
                    </div>
                    <div>
                      2. 全部说完按{" "}
                      <kbd className="rounded bg-white/15 px-1.5 py-0.5 font-mono text-[10.5px] text-white">
                        Enter
                      </kbd>{" "}
                      或再按快捷键结束收尾，按{" "}
                      <kbd className="rounded bg-white/15 px-1.5 py-0.5 font-mono text-[10.5px] text-white">
                        Esc
                      </kbd>{" "}
                      取消尾句
                    </div>
                    <div>
                      3. 启用后关闭窗口将静默驻留托盘；切窗或注入失败时自动转存剪贴板
                    </div>
                  </div>
                </div>
              }
            />

            <span className="mx-1 h-3.5 w-px bg-slate-200/80" />

            <button
              type="button"
              aria-label="最小化"
              title="最小化"
              onClick={() => void minimizeSettingsWindow()}
              className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-slate-400 hover:bg-slate-100 hover:text-slate-700 transition"
            >
              <Minus className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              aria-label="关闭窗口"
              title={config?.service_enabled ? "隐藏到系统托盘" : "退出"}
              onClick={() => void closeSettingsWindow()}
              className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-slate-400 hover:bg-rose-50 hover:text-rose-600 transition"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        </header>

        {/* Quiet Dual-Tab Bar */}
        <nav
          role="tablist"
          aria-label="设置分区"
          className="flex shrink-0 items-center gap-1 border-b border-slate-100/90 bg-white/70 px-5 pt-2 pb-2"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "config"}
            onClick={() => setActiveTab("config")}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1 text-xs font-medium transition ${
              activeTab === "config"
                ? "bg-slate-900 text-white shadow-xs"
                : "text-slate-500 hover:bg-slate-100/90 hover:text-slate-800"
            }`}
          >
            <SlidersHorizontal className="h-3 w-3" />
            基础配置
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "audit"}
            onClick={() => setActiveTab("audit")}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1 text-xs font-medium transition ${
              activeTab === "audit"
                ? "bg-slate-900 text-white shadow-xs"
                : "text-slate-500 hover:bg-slate-100/90 hover:text-slate-800"
            }`}
          >
            <BarChart3 className="h-3 w-3" />
            Token 审计
          </button>
        </nav>

        {activeTab === "audit" ? (
          <TokenAuditPanel config={config} />
        ) : (
          <>
        {/* Quiet, Focused Form Body */}
        <main className="frameless-scroll flex-1 overflow-y-auto px-5 py-4 space-y-4">
          {/* Provider Segmented Switch */}
          <div className="space-y-1.5">
            <div className="flex items-center gap-1.5">
              <span className="text-xs font-medium text-slate-600">服务商</span>
              <InfoTooltip
                label="服务商说明"
                align="left"
                widthClass="w-72"
                content={
                  <div className="space-y-1.5">
                    <div>
                      <span className="font-semibold text-white">阿里云百炼</span>：通过 Base URL 自动连接流式 WebSocket ASR 与 Qwen 润色，无需 Workspace ID。
                    </div>
                    <div>
                      <span className="font-semibold text-white">OpenRouter</span>：单 Key 统一调用 <code className="text-sky-300">/audio/transcriptions</code> 与 <code className="text-sky-300">/chat/completions</code>。
                    </div>
                  </div>
                }
              />
            </div>

            <div className="grid grid-cols-2 rounded-xl bg-slate-100/90 p-1 text-xs">
              <button
                type="button"
                onClick={() => handleProviderChange("bailian")}
                className={`rounded-lg py-1.5 font-medium transition ${
                  provider === "bailian"
                    ? "bg-white text-slate-900 shadow-xs ring-1 ring-slate-200/70"
                    : "text-slate-500 hover:text-slate-800"
                }`}
              >
                阿里云百炼
              </button>
              <button
                type="button"
                onClick={() => handleProviderChange("open_router")}
                className={`rounded-lg py-1.5 font-medium transition ${
                  provider === "open_router"
                    ? "bg-white text-slate-900 shadow-xs ring-1 ring-slate-200/70"
                    : "text-slate-500 hover:text-slate-800"
                }`}
              >
                OpenRouter
              </button>
            </div>
          </div>

          {/* Base URL */}
          <div className="space-y-1.5">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5">
                <label
                  htmlFor="base-url-input"
                  className="text-xs font-medium text-slate-600"
                >
                  Base URL
                </label>
                <InfoTooltip
                  label="Base URL 说明"
                  align="left"
                  widthClass="w-72"
                  content={
                    provider === "bailian" ? (
                      <div className="space-y-1">
                        <div>支持北京/新加坡标准域名、业务空间专属域名或原生 <code className="text-sky-300">/api/v1</code> 地址，流式 WebSocket 会自动从域名推导。</div>
                      </div>
                    ) : (
                      <div>
                        默认 <code className="text-sky-300">https://openrouter.ai/api/v1</code>，也可填入兼容的代理网关地址。
                      </div>
                    )
                  }
                />
              </div>

              {provider === "bailian" && (
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => setBaseUrl(DEFAULT_BAILIAN_BASE_URL)}
                    className={`rounded-md px-1.5 py-0.5 text-[10.5px] font-medium transition ${
                      baseUrl.trim() === DEFAULT_BAILIAN_BASE_URL
                        ? "bg-slate-900 text-white"
                        : "bg-slate-100 text-slate-500 hover:text-slate-800"
                    }`}
                  >
                    北京
                  </button>
                  <button
                    type="button"
                    onClick={() => setBaseUrl(BAILIAN_SINGAPORE_BASE_URL)}
                    className={`rounded-md px-1.5 py-0.5 text-[10.5px] font-medium transition ${
                      baseUrl.trim() === BAILIAN_SINGAPORE_BASE_URL
                        ? "bg-slate-900 text-white"
                        : "bg-slate-100 text-slate-500 hover:text-slate-800"
                    }`}
                  >
                    新加坡
                  </button>
                </div>
              )}
            </div>

            <input
              id="base-url-input"
              type="text"
              value={baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
              placeholder={defaultBaseUrlFor(provider)}
              className="w-full rounded-xl border border-slate-200/90 bg-slate-50/70 px-3 py-2 font-mono text-[11.5px] text-slate-900 placeholder:text-slate-400 outline-none focus:border-sky-400 focus:bg-white focus:ring-2 focus:ring-sky-400/15 transition"
            />
          </div>

          {/* API Key */}
          <div className="space-y-1.5">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5">
                <label
                  htmlFor="api-key-input"
                  className="text-xs font-medium text-slate-600"
                >
                  API Key
                </label>
                <InfoTooltip
                  label="API Key 安全说明"
                  align="left"
                  widthClass="w-64"
                  content="密钥通过 Windows DPAPI 本地加密保存。已保存时留空点击保存将保持现有密钥不变。"
                />
              </div>

              {hasSavedKeyForCurrentProvider && config?.api_key_masked && (
                <span className="rounded-md bg-slate-100 px-1.5 py-0.5 font-mono text-[10.5px] text-slate-500">
                  {config.api_key_masked}
                </span>
              )}
            </div>

            <div className="relative">
              <input
                id="api-key-input"
                type={showKey ? "text" : "password"}
                value={apiKeyInput}
                onChange={(e) => setApiKeyInput(e.target.value)}
                placeholder={
                  hasSavedKeyForCurrentProvider
                    ? "••••••••（留空保持不变）"
                    : provider === "open_router"
                      ? "sk-or-v1-..."
                      : "sk-..."
                }
                className="w-full rounded-xl border border-slate-200/90 bg-slate-50/70 pl-3 pr-9 py-2 font-mono text-xs text-slate-900 placeholder:font-sans placeholder:text-slate-400 outline-none focus:border-sky-400 focus:bg-white focus:ring-2 focus:ring-sky-400/15 transition"
              />
              <button
                type="button"
                onClick={() => setShowKey((s) => !s)}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-slate-400 hover:text-slate-600 transition"
                aria-label="切换密钥可见性"
              >
                {showKey ? (
                  <EyeOff className="h-3.5 w-3.5" />
                ) : (
                  <Eye className="h-3.5 w-3.5" />
                )}
              </button>
            </div>
          </div>

          {/* Hotkey & Audio Source Row */}
          <div className="grid grid-cols-2 gap-3 pt-0.5">
            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5">
                <label
                  htmlFor="hotkey-select"
                  className="text-xs font-medium text-slate-600"
                >
                  快捷键
                </label>
                <InfoTooltip
                  label="快捷键说明"
                  align="left"
                  widthClass="w-60"
                  content="短按松开进入语音输入，说话自然停顿即分段自动润色上屏；全部说完按 Enter、再按热键或静音超时结束，按 Esc 取消尾句。"
                />
              </div>
              <select
                id="hotkey-select"
                value={hotkey}
                onChange={(e) => setHotkey(e.target.value as HotkeyPreset)}
                className="w-full rounded-xl border border-slate-200/90 bg-slate-50/70 px-2.5 py-2 text-xs text-slate-900 outline-none focus:border-sky-400 focus:bg-white focus:ring-2 focus:ring-sky-400/15 transition"
              >
                {HOTKEY_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5">
                <span className="text-xs font-medium text-slate-600">音频源</span>
                <InfoTooltip
                  label="音频源说明"
                  align="right"
                  widthClass="w-60"
                  content="麦克风模式通过 Windows WASAPI 实时采集；无实体麦时可切至模拟音频，按 1x 语速流式推送本地 WAV。"
                />
              </div>
              <div className="grid grid-cols-2 rounded-xl bg-slate-100/90 p-0.5 text-xs">
                <button
                  type="button"
                  onClick={() => setAudioMode("microphone")}
                  className={`rounded-lg py-1.5 font-medium transition ${
                    audioMode === "microphone"
                      ? "bg-white text-slate-900 shadow-xs"
                      : "text-slate-500 hover:text-slate-800"
                  }`}
                >
                  麦克风
                </button>
                <button
                  type="button"
                  onClick={() => setAudioMode("simulator")}
                  className={`rounded-lg py-1.5 font-medium transition ${
                    audioMode === "simulator"
                      ? "bg-white text-slate-900 shadow-xs"
                      : "text-slate-500 hover:text-slate-800"
                  }`}
                >
                  模拟音频
                </button>
              </div>
            </div>
          </div>

          {/* Device or WAV path */}
          {audioMode === "microphone" ? (
            <div className="space-y-1.5">
              <label
                htmlFor="mic-device-select"
                className="block text-xs font-medium text-slate-600"
              >
                输入设备
              </label>
              <select
                id="mic-device-select"
                value={micDevice}
                onChange={(e) => setMicDevice(e.target.value)}
                className="w-full rounded-xl border border-slate-200/90 bg-slate-50/70 px-2.5 py-2 text-xs text-slate-900 outline-none focus:border-sky-400 focus:bg-white focus:ring-2 focus:ring-sky-400/15 transition"
              >
                <option value="">系统默认麦克风</option>
                {devices.map((d) => (
                  <option key={d} value={d}>
                    {d}
                  </option>
                ))}
              </select>
            </div>
          ) : (
            <div className="space-y-1.5">
              <label
                htmlFor="sim-wav-input"
                className="block text-xs font-medium text-slate-600"
              >
                模拟音频路径
              </label>
              <input
                id="sim-wav-input"
                type="text"
                value={simWavPath}
                onChange={(e) => setSimWavPath(e.target.value)}
                placeholder="samples/demo_speech_16k_mono.wav"
                className="w-full rounded-xl border border-slate-200/90 bg-slate-50/70 px-3 py-2 font-mono text-[11.5px] text-slate-900 outline-none focus:border-sky-400 focus:bg-white focus:ring-2 focus:ring-sky-400/15 transition"
              />
            </div>
          )}

          {/* Collapsible Advanced Panel */}
          <div className="border-t border-slate-100 pt-3">
            <button
              type="button"
              onClick={() => setShowAdvanced((v) => !v)}
              className="flex w-full items-center justify-between text-xs font-medium text-slate-500 hover:text-slate-800 transition"
            >
              <span>高级设置</span>
              {showAdvanced ? (
                <ChevronUp className="h-3.5 w-3.5" />
              ) : (
                <ChevronDown className="h-3.5 w-3.5" />
              )}
            </button>

            {showAdvanced && (
              <div className="mt-3 space-y-3">
                <div className="space-y-1">
                  <div className="flex items-center gap-1">
                    <label
                      htmlFor="asr-model-input"
                      className="text-[11px] font-medium text-slate-500"
                    >
                      识别模型
                    </label>
                    <InfoTooltip
                      label="识别模型说明"
                      align="left"
                      placement="top"
                      widthClass="w-56"
                      content="可选择预设，或直接输入当前服务商支持的任意语音识别模型 ID。"
                    />
                  </div>
                  <input
                    id="asr-model-input"
                    list={`asr-presets-${provider}`}
                    type="text"
                    value={asrModel}
                    onChange={(e) => setAsrModel(e.target.value)}
                    className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-1.5 font-mono text-[11.5px] text-slate-800 outline-none focus:border-sky-400 focus:bg-white transition"
                  />
                  <datalist id={`asr-presets-${provider}`}>
                    {ASR_PRESETS[provider].map((m) => (
                      <option key={m} value={m} />
                    ))}
                  </datalist>
                </div>

                <div className="space-y-1">
                  <label
                    htmlFor="polish-model-input"
                    className="block text-[11px] font-medium text-slate-500"
                  >
                    润色模型
                  </label>
                  <input
                    id="polish-model-input"
                    list={`polish-presets-${provider}`}
                    type="text"
                    value={polishModel}
                    onChange={(e) => setPolishModel(e.target.value)}
                    className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-1.5 font-mono text-[11.5px] text-slate-800 outline-none focus:border-sky-400 focus:bg-white transition"
                  />
                  <datalist id={`polish-presets-${provider}`}>
                    {POLISH_PRESETS[provider].map((m) => (
                      <option key={m} value={m} />
                    ))}
                  </datalist>
                </div>

                <div className="grid grid-cols-3 gap-3">
                  <div className="space-y-1">
                    <label
                      htmlFor="silence-timeout-input"
                      className="block text-[11px] font-medium text-slate-500"
                    >
                      静音超时 (s)
                    </label>
                    <input
                      id="silence-timeout-input"
                      type="number"
                      min={5}
                      max={120}
                      value={silenceTimeout}
                      onChange={(e) =>
                        setSilenceTimeout(Number(e.target.value) || 20)
                      }
                      className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-1.5 text-xs text-slate-800 outline-none focus:border-sky-400 focus:bg-white transition"
                    />
                  </div>

                  {provider === "bailian" && (
                    <div className="col-span-2 space-y-1">
                      <div className="flex items-center gap-1">
                        <label
                          htmlFor="custom-ws-input"
                          className="text-[11px] font-medium text-slate-500"
                        >
                          WebSocket 覆盖
                        </label>
                        <InfoTooltip
                          label="WebSocket 覆盖说明"
                          align="right"
                          placement="top"
                          widthClass="w-60"
                          content="通常保持留空即可，程序会自动从 Base URL 推导 wss://{host}/api-ws/v1/inference。"
                        />
                      </div>
                      <input
                        id="custom-ws-input"
                        type="text"
                        value={customWsUrl}
                        onChange={(e) => setCustomWsUrl(e.target.value)}
                        placeholder="留空自动推导"
                        className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-1.5 font-mono text-[11px] text-slate-800 placeholder:font-sans placeholder:text-slate-400 outline-none focus:border-sky-400 focus:bg-white transition"
                      />
                    </div>
                  )}
                </div>
              </div>
            )}
          </div>
        </main>

        {/* Clean Footer Action Bar */}
        <footer className="flex shrink-0 items-center justify-between gap-3 border-t border-slate-100/90 bg-white/85 px-5 py-3.5 backdrop-blur-md">
          <div className="min-w-0 flex-1">
            {feedback && (
              <div
                title={feedback.text}
                className={`inline-flex max-w-full items-center gap-1.5 text-[11.5px] font-medium ${
                  feedback.ok ? "text-emerald-700" : "text-rose-600"
                }`}
              >
                {feedback.ok ? (
                  <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
                ) : (
                  <AlertCircle className="h-3.5 w-3.5 shrink-0" />
                )}
                <span className="truncate">{feedback.text}</span>
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              disabled={testing || !hasPendingCredentials}
              onClick={() => void handleTest()}
              className="rounded-xl border border-slate-200/90 bg-white px-3.5 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-45 transition"
            >
              {testing ? "检测中..." : "测试连接"}
            </button>
            <button
              type="button"
              disabled={saving || !hasPendingCredentials}
              onClick={() => void handleSave(true)}
              className="inline-flex items-center gap-1.5 rounded-xl bg-slate-900 px-4 py-2 text-xs font-medium text-white shadow-xs hover:bg-slate-800 disabled:cursor-not-allowed disabled:bg-slate-300 transition"
            >
              <Sparkles className="h-3.5 w-3.5 text-sky-400" />
              {saving ? "保存中..." : "保存并启用"}
            </button>
          </div>
        </footer>
          </>
        )}
      </div>
    </div>
  );
}
