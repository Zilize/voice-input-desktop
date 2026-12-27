import { useEffect, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Eye,
  EyeOff,
  FileAudio,
  Keyboard,
  Mic,
  Play,
  Power,
  Sparkles,
} from "lucide-react";
import {
  getConfig,
  isTauriRuntime,
  listAudioDevices,
  listenConfigStatus,
  previewOrbUi,
  saveConfig,
  setServiceEnabled,
  testBailianConnection,
} from "../lib/tauri";
import type {
  AudioSourceConfig,
  BailianRegion,
  HotkeyPreset,
  PublicConfigView,
  SaveConfigPayload,
} from "../types/ipc";

const HOTKEY_OPTIONS: Array<{ value: HotkeyPreset; label: string; hint: string }> = [
  { value: "alt_space", label: "Alt + Space", hint: "推荐 · 低冲突组合短按" },
  { value: "right_alt", label: "右 Alt（短按）", hint: "单手顺手 · 自动抑制菜单栏聚焦" },
  { value: "right_ctrl", label: "右 Ctrl（短按）", hint: "纯单键短按" },
  { value: "ctrl_shift_space", label: "Ctrl + Shift + Space", hint: "经典全局组合键" },
];

const ASR_MODEL_OPTIONS = [
  { value: "qwen-audio-3.1-asr-flash-message", label: "qwen-audio-3.1-asr-flash-message（语音输入法推荐）" },
  { value: "fun-asr-realtime", label: "fun-asr-realtime（稳定通用流式）" },
  { value: "qwen-audio-3.1-asr-flash-streaming", label: "qwen-audio-3.1-asr-flash-streaming（持续转写）" },
  { value: "paraformer-realtime-v2", label: "paraformer-realtime-v2（经典多语种）" },
];

const POLISH_MODEL_OPTIONS = [
  { value: "qwen-turbo", label: "qwen-turbo（极速低延迟推荐）" },
  { value: "qwen-flash", label: "qwen-flash（超轻量）" },
  { value: "qwen-plus", label: "qwen-plus（更强书面表达）" },
];

export function SettingsPage() {
  const [config, setConfig] = useState<PublicConfigView | null>(null);
  const [devices, setDevices] = useState<string[]>([]);

  // Form state
  const [region, setRegion] = useState<BailianRegion>("beijing");
  const [workspaceId, setWorkspaceId] = useState("");
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [hotkey, setHotkey] = useState<HotkeyPreset>("alt_space");
  const [audioMode, setAudioMode] = useState<"microphone" | "simulator">("microphone");
  const [micDevice, setMicDevice] = useState<string>("");
  const [simWavPath, setSimWavPath] = useState<string>("samples/demo_speech_16k_mono.wav");
  const [asrModel, setAsrModel] = useState("qwen-audio-3.1-asr-flash-message");
  const [polishModel, setPolishModel] = useState("qwen-turbo");
  const [silenceTimeout, setSilenceTimeout] = useState(20);
  const [customWsUrl, setCustomWsUrl] = useState("");
  const [customLlmUrl, setCustomLlmUrl] = useState("");

  const [showAdvanced, setShowAdvanced] = useState(false);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [feedback, setFeedback] = useState<{ ok: boolean; text: string } | null>(null);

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
    setRegion(cfg.region);
    setWorkspaceId(cfg.workspace_id);
    setApiKeyInput("");
    setHotkey(cfg.hotkey);
    setAsrModel(cfg.asr_model);
    setPolishModel(cfg.polish_model);
    setSilenceTimeout(cfg.silence_timeout_secs);
    setCustomWsUrl(cfg.custom_ws_url ?? "");
    setCustomLlmUrl(cfg.custom_llm_base_url ?? "");

    if (cfg.audio_source.mode === "simulator") {
      setAudioMode("simulator");
      setSimWavPath(cfg.audio_source.wav_path || cfg.default_demo_wav);
    } else {
      // If no microphone exists on this machine yet, default cleanly to Simulator so user can test immediately.
      if (availableDevs.length === 0 && !cfg.is_configured) {
        setAudioMode("simulator");
        setSimWavPath(cfg.default_demo_wav);
      } else {
        setAudioMode("microphone");
        setMicDevice(cfg.audio_source.device_name ?? "");
        setSimWavPath(cfg.default_demo_wav);
      }
    }
  }

  function buildPayload(enableAfterSave: boolean): SaveConfigPayload {
    const audio_source: AudioSourceConfig =
      audioMode === "simulator"
        ? { mode: "simulator", wav_path: simWavPath.trim() || config?.default_demo_wav || "samples/demo_speech_16k_mono.wav" }
        : { mode: "microphone", device_name: micDevice.trim() || null };

    return {
      region,
      workspace_id: workspaceId.trim(),
      api_key: apiKeyInput.trim(),
      custom_ws_url: customWsUrl.trim() || null,
      custom_llm_base_url: customLlmUrl.trim() || null,
      asr_model: asrModel,
      polish_model: polishModel,
      hotkey,
      audio_source,
      silence_timeout_secs: silenceTimeout,
      service_enabled: enableAfterSave,
    };
  }

  const hasPendingCredentials =
    (Boolean(apiKeyInput.trim()) || Boolean(config?.has_api_key)) &&
    (Boolean(workspaceId.trim()) || (Boolean(customWsUrl.trim()) && Boolean(customLlmUrl.trim())));

  async function handleTest() {
    setTesting(true);
    setFeedback(null);
    try {
      const res = await testBailianConnection(buildPayload(config?.service_enabled ?? false));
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
        setFeedback({
          ok: true,
          text: "配置已保存并启用！关闭此窗口即可静默常驻托盘等待唤出。",
        });
      } else if (!updated.is_configured) {
        setFeedback({
          ok: false,
          text: "请填写完整的阿里云百炼 API Key 与 Workspace ID 后才能启用。",
        });
      } else {
        setFeedback({ ok: true, text: "配置已保存（当前处于暂停状态）。" });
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

  const currentHotkeyLabel =
    HOTKEY_OPTIONS.find((o) => o.value === hotkey)?.label ?? "Alt + Space";

  return (
    <div className="min-h-screen bg-slate-50 text-slate-900 px-6 py-5 select-none">
      <div className="mx-auto max-w-[492px] space-y-4">
        {/* Header */}
        <header className="flex items-center justify-between">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-full bg-slate-900 text-sky-400 shadow-sm">
              <Mic className="h-4.5 w-4.5" />
            </div>
            <div>
              <h1 className="text-base font-semibold tracking-tight text-slate-900">
                Voice Input
              </h1>
              <p className="text-xs text-slate-500">Windows 系统级书面语语音输入</p>
            </div>
          </div>

          <div className="flex items-center gap-2">
            {!isTauriRuntime() && (
              <a
                href="#/orb"
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-100 transition"
              >
                预览悬浮圆圈
              </a>
            )}
            <button
              type="button"
              disabled={!config?.is_configured}
              onClick={handleToggleEnabled}
              className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1.5 text-xs font-medium transition ${
                !config?.is_configured
                  ? "cursor-not-allowed bg-slate-200/70 text-slate-400"
                  : config.service_enabled
                    ? "bg-emerald-50 text-emerald-700 ring-1 ring-emerald-200 hover:bg-emerald-100"
                    : "bg-white text-slate-600 ring-1 ring-slate-200 hover:bg-slate-100"
              }`}
              title={config?.is_configured ? "切换全局语音输入开关" : "请先配置百炼 API Key"}
            >
              <Power className="h-3.5 w-3.5" />
              {!config?.is_configured
                ? "未配置"
                : config.service_enabled
                  ? "后台已启用"
                  : "已暂停"}
            </button>
          </div>
        </header>

        {/* Gatekeeper Status Banner */}
        {!config?.is_configured ? (
          <div className="flex items-start gap-2.5 rounded-xl border border-amber-200/90 bg-amber-50/80 px-3.5 py-2.5 text-xs text-amber-900">
            <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-amber-600" />
            <div className="leading-relaxed">
              <span className="font-medium">请先配置阿里云百炼凭证后再启用。</span>
              保存有效的 API Key 与 Workspace ID 前，全局快捷键保持锁定状态。
            </div>
          </div>
        ) : (
          <div className="flex items-center justify-between rounded-xl border border-emerald-200/80 bg-emerald-50/70 px-3.5 py-2.5 text-xs text-emerald-900">
            <div className="flex items-center gap-2">
              <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-600" />
              <span>
                {config.service_enabled
                  ? "已就绪 · 关闭本窗口后将静默驻留右下角托盘"
                  : "凭证已就绪 · 点击右上角或下方按钮启用后台监听"}
              </span>
            </div>
            {isTauriRuntime() && (
              <button
                type="button"
                onClick={() => void previewOrbUi()}
                className="inline-flex items-center gap-1 rounded-md bg-white/90 px-2 py-1 text-[11px] font-medium text-emerald-800 ring-1 ring-emerald-200 hover:bg-white transition"
              >
                <Play className="h-3 w-3" />
                预览浮窗
              </button>
            )}
          </div>
        )}

        {/* Main Clean Configuration Card */}
        <section className="rounded-2xl border border-slate-200/90 bg-white p-4 shadow-[0_1px_2px_rgba(15,23,42,0.04)] space-y-3.5">
          {/* Bailian Credentials */}
          <div className="grid grid-cols-3 gap-2.5">
            <div>
              <label className="mb-1 block text-xs font-medium text-slate-600">
                百炼地域
              </label>
              <select
                value={region}
                onChange={(e) => setRegion(e.target.value as BailianRegion)}
                className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-2 text-xs text-slate-900 outline-none focus:border-sky-400 focus:bg-white transition"
              >
                <option value="beijing">华北 2（北京）</option>
                <option value="singapore">新加坡</option>
              </select>
            </div>
            <div className="col-span-2">
              <label className="mb-1 block text-xs font-medium text-slate-600">
                Workspace ID
              </label>
              <input
                type="text"
                value={workspaceId}
                onChange={(e) => setWorkspaceId(e.target.value)}
                placeholder="例如 llm-xxxxxxxx（百炼控制台业务空间 ID）"
                className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-3 py-2 text-xs text-slate-900 placeholder:text-slate-400 outline-none focus:border-sky-400 focus:bg-white transition"
              />
            </div>
          </div>

          <div>
            <div className="mb-1 flex items-center justify-between">
              <label className="text-xs font-medium text-slate-600">
                阿里云百炼 API Key
              </label>
              {config?.has_api_key && (
                <span className="text-[11px] text-slate-400">
                  已保存：{config.api_key_masked}（留空则保持不变）
                </span>
              )}
            </div>
            <div className="relative">
              <input
                type={showKey ? "text" : "password"}
                value={apiKeyInput}
                onChange={(e) => setApiKeyInput(e.target.value)}
                placeholder={
                  config?.has_api_key
                    ? "输入新的 API Key 可覆盖已保存密钥"
                    : "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
                }
                className="w-full rounded-lg border border-slate-200 bg-slate-50/70 pl-3 pr-9 py-2 text-xs text-slate-900 placeholder:text-slate-400 outline-none focus:border-sky-400 focus:bg-white transition"
              />
              <button
                type="button"
                onClick={() => setShowKey((s) => !s)}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-slate-400 hover:text-slate-600"
                aria-label="切换密钥可见性"
              >
                {showKey ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
              </button>
            </div>
          </div>

          {/* Hotkey & Audio Source */}
          <div className="grid grid-cols-2 gap-2.5 pt-0.5">
            <div>
              <label className="mb-1 flex items-center gap-1 text-xs font-medium text-slate-600">
                <Keyboard className="h-3.5 w-3.5 text-slate-400" />
                唤出快捷键
              </label>
              <select
                value={hotkey}
                onChange={(e) => setHotkey(e.target.value as HotkeyPreset)}
                className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-2 text-xs text-slate-900 outline-none focus:border-sky-400 focus:bg-white transition"
              >
                {HOTKEY_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>

            <div>
              <label className="mb-1 flex items-center gap-1 text-xs font-medium text-slate-600">
                <FileAudio className="h-3.5 w-3.5 text-slate-400" />
                音频输入源
              </label>
              <div className="grid grid-cols-2 rounded-lg bg-slate-100 p-0.5 text-xs">
                <button
                  type="button"
                  onClick={() => setAudioMode("microphone")}
                  className={`rounded-md py-1.5 font-medium transition ${
                    audioMode === "microphone"
                      ? "bg-white text-slate-900 shadow-xs"
                      : "text-slate-500 hover:text-slate-700"
                  }`}
                >
                  麦克风
                </button>
                <button
                  type="button"
                  onClick={() => setAudioMode("simulator")}
                  className={`rounded-md py-1.5 font-medium transition ${
                    audioMode === "simulator"
                      ? "bg-white text-slate-900 shadow-xs"
                      : "text-slate-500 hover:text-slate-700"
                  }`}
                >
                  模拟音频
                </button>
              </div>
            </div>
          </div>

          {audioMode === "microphone" ? (
            <div>
              <label className="mb-1 block text-xs font-medium text-slate-600">
                输入设备（WASAPI）
              </label>
              <select
                value={micDevice}
                onChange={(e) => setMicDevice(e.target.value)}
                className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-2 text-xs text-slate-900 outline-none focus:border-sky-400 focus:bg-white transition"
              >
                <option value="">跟随 Windows 系统默认麦克风</option>
                {devices.map((d) => (
                  <option key={d} value={d}>
                    {d}
                  </option>
                ))}
              </select>
              {devices.length === 0 && (
                <p className="mt-1 text-[11px] text-slate-400">
                  未检测到实体麦克风，可随时切换为右侧「模拟音频」完成全链路调试。
                </p>
              )}
            </div>
          ) : (
            <div>
              <label className="mb-1 block text-xs font-medium text-slate-600">
                模拟流式输入 WAV 路径（按 1x 真实语速推流）
              </label>
              <input
                type="text"
                value={simWavPath}
                onChange={(e) => setSimWavPath(e.target.value)}
                placeholder="samples/demo_speech_16k_mono.wav"
                className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-3 py-2 text-xs text-slate-900 outline-none focus:border-sky-400 focus:bg-white transition"
              />
            </div>
          )}

          {/* Collapsible Advanced Section */}
          <div className="border-t border-slate-100 pt-2.5">
            <button
              type="button"
              onClick={() => setShowAdvanced((v) => !v)}
              className="flex w-full items-center justify-between text-xs font-medium text-slate-500 hover:text-slate-700 transition"
            >
              <span>高级模型与保护参数</span>
              {showAdvanced ? (
                <ChevronUp className="h-3.5 w-3.5" />
              ) : (
                <ChevronDown className="h-3.5 w-3.5" />
              )}
            </button>

            {showAdvanced && (
              <div className="mt-3 space-y-2.5">
                <div className="grid grid-cols-2 gap-2.5">
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-slate-500">
                      流式识别模型（ASR）
                    </label>
                    <select
                      value={asrModel}
                      onChange={(e) => setAsrModel(e.target.value)}
                      className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2 py-1.5 text-xs text-slate-800 outline-none focus:border-sky-400"
                    >
                      {ASR_MODEL_OPTIONS.map((m) => (
                        <option key={m.value} value={m.value}>
                          {m.label}
                        </option>
                      ))}
                    </select>
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-slate-500">
                      书面语润色模型
                    </label>
                    <select
                      value={polishModel}
                      onChange={(e) => setPolishModel(e.target.value)}
                      className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2 py-1.5 text-xs text-slate-800 outline-none focus:border-sky-400"
                    >
                      {POLISH_MODEL_OPTIONS.map((m) => (
                        <option key={m.value} value={m.value}>
                          {m.label}
                        </option>
                      ))}
                    </select>
                  </div>
                </div>

                <div className="grid grid-cols-3 gap-2.5">
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-slate-500">
                      静音超时（秒）
                    </label>
                    <input
                      type="number"
                      min={5}
                      max={120}
                      value={silenceTimeout}
                      onChange={(e) => setSilenceTimeout(Number(e.target.value) || 20)}
                      className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-1.5 text-xs text-slate-800 outline-none focus:border-sky-400"
                    />
                  </div>
                  <div className="col-span-2">
                    <label className="mb-1 block text-[11px] font-medium text-slate-500">
                      自定义 WebSocket URL（可选）
                    </label>
                    <input
                      type="text"
                      value={customWsUrl}
                      onChange={(e) => setCustomWsUrl(e.target.value)}
                      placeholder="留空按地域与 Workspace ID 自动生成"
                      className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-1.5 text-xs text-slate-800 outline-none focus:border-sky-400"
                    />
                  </div>
                </div>

                <div>
                  <label className="mb-1 block text-[11px] font-medium text-slate-500">
                    自定义 OpenAI 兼容 Base URL（可选）
                  </label>
                  <input
                    type="text"
                    value={customLlmUrl}
                    onChange={(e) => setCustomLlmUrl(e.target.value)}
                    placeholder="留空按地域与 Workspace ID 自动生成"
                    className="w-full rounded-lg border border-slate-200 bg-slate-50/70 px-2.5 py-1.5 text-xs text-slate-800 outline-none focus:border-sky-400"
                  />
                </div>
              </div>
            )}
          </div>

          {/* Feedback message */}
          {feedback && (
            <div
              className={`rounded-lg px-3 py-2 text-xs leading-relaxed ${
                feedback.ok
                  ? "bg-emerald-50 text-emerald-800 ring-1 ring-emerald-200/70"
                  : "bg-rose-50 text-rose-700 ring-1 ring-rose-200/70"
              }`}
            >
              {feedback.text}
            </div>
          )}

          {/* Action Buttons */}
          <div className="flex items-center justify-end gap-2 pt-1">
            <button
              type="button"
              disabled={testing || !hasPendingCredentials}
              onClick={() => void handleTest()}
              className="rounded-lg border border-slate-200 bg-white px-3.5 py-2 text-xs font-medium text-slate-700 hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-50 transition"
            >
              {testing ? "检测中..." : "测试连接"}
            </button>
            <button
              type="button"
              disabled={saving || !hasPendingCredentials}
              onClick={() => void handleSave(true)}
              className="inline-flex items-center gap-1.5 rounded-lg bg-slate-900 px-4 py-2 text-xs font-medium text-white shadow-xs hover:bg-slate-800 disabled:cursor-not-allowed disabled:bg-slate-300 transition"
            >
              <Sparkles className="h-3.5 w-3.5 text-sky-400" />
              {saving ? "保存中..." : "保存并启用"}
            </button>
          </div>
        </section>

        {/* Minimal 3-Step Usage Guide */}
        <section className="rounded-2xl border border-slate-200/80 bg-white/80 p-4">
          <h2 className="mb-2.5 text-xs font-semibold tracking-wide text-slate-700">
            使用说明
          </h2>
          <ol className="space-y-2 text-xs text-slate-600">
            <li className="flex items-start gap-2.5">
              <span className="flex h-4.5 w-4.5 shrink-0 items-center justify-center rounded-full bg-slate-900 text-[10px] font-semibold text-white">
                1
              </span>
              <span className="leading-relaxed">
                填入阿里云百炼 <code className="rounded bg-slate-100 px-1 py-0.5 text-[11px] text-slate-800">Workspace ID</code> 与 <code className="rounded bg-slate-100 px-1 py-0.5 text-[11px] text-slate-800">API Key</code>，点击「保存并启用」。
              </span>
            </li>
            <li className="flex items-start gap-2.5">
              <span className="flex h-4.5 w-4.5 shrink-0 items-center justify-center rounded-full bg-slate-900 text-[10px] font-semibold text-white">
                2
              </span>
              <span className="leading-relaxed">
                直接关闭本窗口即可，程序会自动收起到右下角系统托盘静默待命（点击托盘图标可随时重开设置）。
              </span>
            </li>
            <li className="flex items-start gap-2.5">
              <span className="flex h-4.5 w-4.5 shrink-0 items-center justify-center rounded-full bg-slate-900 text-[10px] font-semibold text-white">
                3
              </span>
              <span className="leading-relaxed">
                在任意输入框中短按{" "}
                <kbd className="rounded border border-slate-200 bg-slate-100 px-1.5 py-0.5 font-mono text-[11px] text-slate-800">
                  {currentHotkeyLabel}
                </kbd>{" "}
                松开进入语音模式，右下角浮现麦克风圆圈并随声音扩散波纹；说完按{" "}
                <kbd className="rounded border border-slate-200 bg-slate-100 px-1.5 py-0.5 font-mono text-[11px] text-slate-800">
                  Enter
                </kbd>{" "}
                润色并自动上屏，按{" "}
                <kbd className="rounded border border-slate-200 bg-slate-100 px-1.5 py-0.5 font-mono text-[11px] text-slate-800">
                  Esc
                </kbd>{" "}
                取消。
              </span>
            </li>
          </ol>
          <p className="mt-2.5 border-t border-slate-100 pt-2 text-[11px] text-slate-400">
            防冲突保护：语音中切换窗口会自动停止并转存剪贴板；若目标输入框无法自动粘贴，也会自动复制到剪贴板并轻提示。
          </p>
        </section>
      </div>
    </div>
  );
}
