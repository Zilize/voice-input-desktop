import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  Download,
  Info,
  KeyRound,
  RefreshCw,
  Trash2,
  X,
} from "lucide-react";
import { InfoTooltip } from "./InfoTooltip";
import {
  clearTokenAudit,
  exportTokenAudit,
  getOpenRouterKeyUsage,
  getTokenAuditReport,
  listenAuditUpdated,
} from "../lib/tauri";
import type {
  ApiProvider,
  AuditQuery,
  AuditReport,
  AuditStage,
  OpenRouterKeyUsage,
  PublicConfigView,
  TokenAuditEntry,
  UsagePrecision,
} from "../types/ipc";

type TimeRange = "today" | "7d" | "30d" | "all";
type ProviderFilter = "all" | ApiProvider;

interface TokenAuditPanelProps {
  config: PublicConfigView | null;
}

const TIME_RANGE_OPTIONS: Array<{ value: TimeRange; label: string }> = [
  { value: "today", label: "今日" },
  { value: "7d", label: "7天" },
  { value: "30d", label: "30天" },
  { value: "all", label: "全部" },
];

function computeSinceMs(range: TimeRange): number | null {
  const now = new Date();
  if (range === "today") {
    return new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  }
  if (range === "7d") {
    return Date.now() - 7 * 24 * 60 * 60 * 1000;
  }
  if (range === "30d") {
    return Date.now() - 30 * 24 * 60 * 60 * 1000;
  }
  return null;
}

function formatInt(n: number): string {
  return Math.round(n).toLocaleString("en-US");
}

function formatUsd(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "$0.00";
  if (value < 0.001) return `$${value.toFixed(6).replace(/0+$/, "")}`;
  if (value < 0.01) return `$${value.toFixed(5).replace(/0+$/, "")}`;
  if (value < 1) return `$${value.toFixed(4)}`;
  return `$${value.toFixed(2)}`;
}

function formatSeconds(sec: number): string {
  if (!Number.isFinite(sec) || sec <= 0) return "0.0s";
  if (sec < 60) return `${sec.toFixed(1)}s`;
  const mins = Math.floor(sec / 60);
  const rem = sec % 60;
  return `${mins}m ${rem.toFixed(0)}s`;
}

function formatTimeShort(ts: number): string {
  const d = new Date(ts);
  const now = new Date();
  const isToday =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  const pad = (v: number) => String(v).padStart(2, "0");
  if (isToday) {
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  }
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function providerLabel(p: ApiProvider): string {
  return p === "open_router" ? "OpenRouter" : "百炼";
}

function stageLabel(s: AuditStage): string {
  return s === "asr" ? "识别" : "润色";
}

function precisionLabel(p: UsagePrecision): string {
  if (p === "exact") return "上游精确账单";
  if (p === "duration_only") return "按音频时长计量";
  return "上游未返用量";
}

function triggerFileDownload(filename: string, content: string, mime: string) {
  (
    window as unknown as Record<string, unknown>
  ).__VOICE_INPUT_LAST_EXPORT__ = { filename, bytes: content.length, content };
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function TokenAuditPanel({ config }: TokenAuditPanelProps) {
  const [timeRange, setTimeRange] = useState<TimeRange>("all");
  const [providerFilter, setProviderFilter] = useState<ProviderFilter>("all");
  const [selectedModel, setSelectedModel] = useState<string | null>(null);
  const [includeTests, setIncludeTests] = useState(true);

  const [report, setReport] = useState<AuditReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [exporting, setExporting] = useState<"csv" | "json" | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [feedback, setFeedback] = useState<{ ok: boolean; text: string } | null>(
    null,
  );

  // OpenRouter live key usage check
  const [keyUsage, setKeyUsage] = useState<OpenRouterKeyUsage | null>(null);
  const [loadingKeyUsage, setLoadingKeyUsage] = useState(false);
  const [keyUsageError, setKeyUsageError] = useState<string | null>(null);

  const activeQuery = useMemo<AuditQuery>(
    () => ({
      since_ms: computeSinceMs(timeRange),
      provider: providerFilter === "all" ? null : providerFilter,
      model: selectedModel,
      stage: null,
      include_tests: includeTests,
      limit: 50,
    }),
    [timeRange, providerFilter, selectedModel, includeTests],
  );

  const refreshReport = useCallback(async () => {
    setLoading(true);
    try {
      const next = await getTokenAuditReport(activeQuery);
      setReport(next);
    } catch (err) {
      setFeedback({ ok: false, text: `读取审计账本失败：${String(err)}` });
    } finally {
      setLoading(false);
    }
  }, [activeQuery]);

  useEffect(() => {
    void refreshReport();
  }, [refreshReport]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      unlisten = await listenAuditUpdated(() => {
        void refreshReport();
      });
    })();
    return () => {
      unlisten?.();
    };
  }, [refreshReport]);

  async function handleCheckOpenRouterKey() {
    setLoadingKeyUsage(true);
    setKeyUsageError(null);
    try {
      const usage = await getOpenRouterKeyUsage();
      setKeyUsage(usage);
    } catch (err) {
      setKeyUsageError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoadingKeyUsage(false);
    }
  }

  async function handleExport(format: "csv" | "json") {
    setExporting(format);
    setFeedback(null);
    try {
      const content = await exportTokenAudit(format, activeQuery);
      const stamp = new Date().toISOString().slice(0, 10).replace(/-/g, "");
      const filename = `voice-input-token-audit-${stamp}.${format}`;
      const mime =
        format === "csv"
          ? "text/csv;charset=utf-8"
          : "application/json;charset=utf-8";
      triggerFileDownload(filename, content, mime);
      const count = report?.total_entries_matched ?? 0;
      setFeedback({
        ok: true,
        text: `已导出 ${format.toUpperCase()}（${count} 条）`,
      });
    } catch (err) {
      setFeedback({ ok: false, text: String(err) });
    } finally {
      setExporting(null);
    }
  }

  async function handleConfirmClear() {
    setClearing(true);
    setFeedback(null);
    try {
      await clearTokenAudit();
      setSelectedModel(null);
      setConfirmClear(false);
      await refreshReport();
      setFeedback({ ok: true, text: "已清空本地审计记录" });
    } catch (err) {
      setFeedback({ ok: false, text: String(err) });
    } finally {
      setClearing(false);
    }
  }

  const totals = report?.totals;
  const maxModelTokens = useMemo(() => {
    if (!report || report.by_model.length === 0) return 0;
    return Math.max(...report.by_model.map((m) => m.total_tokens), 0);
  }, [report]);

  const showOpenRouterKeyCard =
    config?.provider === "open_router" && Boolean(config?.has_api_key);

  return (
    <>
      <main
        data-testid="token-audit-panel"
        className="frameless-scroll flex-1 overflow-y-auto px-5 py-3.5 space-y-3.5"
      >
        {/* Compact Filter Toolbar */}
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="inline-flex rounded-xl bg-slate-100/90 p-0.5 text-[11px]">
            {TIME_RANGE_OPTIONS.map((opt) => (
              <button
                key={opt.value}
                type="button"
                onClick={() => setTimeRange(opt.value)}
                className={`rounded-lg px-2.5 py-1 font-medium transition ${
                  timeRange === opt.value
                    ? "bg-white text-slate-900 shadow-xs"
                    : "text-slate-500 hover:text-slate-800"
                }`}
              >
                {opt.label}
              </button>
            ))}
          </div>

          <div className="flex items-center gap-1.5">
            <select
              aria-label="筛选服务商"
              value={providerFilter}
              onChange={(e) => {
                setProviderFilter(e.target.value as ProviderFilter);
                setSelectedModel(null);
              }}
              className="rounded-lg border border-slate-200/90 bg-slate-50/80 px-2 py-1 text-[11px] font-medium text-slate-700 outline-none focus:border-sky-400 focus:bg-white transition"
            >
              <option value="all">全部服务商</option>
              <option value="open_router">OpenRouter</option>
              <option value="bailian">阿里云百炼</option>
            </select>

            <button
              type="button"
              onClick={() => setIncludeTests((v) => !v)}
              aria-pressed={includeTests}
              className={`rounded-lg border px-2 py-1 text-[11px] font-medium transition ${
                includeTests
                  ? "border-slate-200/90 bg-white text-slate-700 hover:bg-slate-50"
                  : "border-slate-200/60 bg-slate-100/80 text-slate-400 hover:text-slate-600"
              }`}
              title="切换是否统计连接测试产生的少量 Token"
            >
              含测试
            </button>

            <button
              type="button"
              aria-label="刷新审计数据"
              title="刷新"
              onClick={() => void refreshReport()}
              className="inline-flex h-6.5 w-6.5 items-center justify-center rounded-lg border border-slate-200/80 bg-white text-slate-400 hover:bg-slate-50 hover:text-slate-700 transition"
            >
              <RefreshCw
                className={`h-3 w-3 ${loading ? "animate-spin text-sky-500" : ""}`}
              />
            </button>

            <InfoTooltip
              label="审计精度说明"
              align="right"
              placement="bottom"
              widthClass="w-72"
              content={
                <div className="space-y-1.5">
                  <div className="font-semibold text-white">BYOK 精确审计原则</div>
                  <div className="text-slate-200">
                    所有 Token 数、音频计费秒数与 USD 费用均直接提取自上游 API 返回的账单字段（不作猜测估算），并保留上游 Request ID 供 1:1 对账。
                  </div>
                  <div className="text-slate-300">
                    隐私保护：本地账本仅存储计量元数据，从不落盘语音转写正文。
                  </div>
                </div>
              }
            />
          </div>
        </div>

        {/* 3 Compact KPI Summary Cards */}
        <div
          data-testid="audit-kpi-grid"
          className="grid grid-cols-3 gap-2.5"
        >
          <div className="rounded-xl border border-slate-200/80 bg-white/90 px-3 py-2.5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            <div className="text-[10.5px] font-medium text-slate-400">
              累计 Token
            </div>
            <div
              data-testid="audit-total-tokens"
              className="mt-0.5 font-mono text-[15px] font-semibold tracking-tight text-slate-900"
            >
              {formatInt(totals?.total_tokens ?? 0)}
            </div>
            <div className="mt-0.5 truncate font-mono text-[10px] text-slate-400">
              入 {formatInt(totals?.prompt_tokens ?? 0)} · 出{" "}
              {formatInt(totals?.completion_tokens ?? 0)}
            </div>
          </div>

          <div className="rounded-xl border border-slate-200/80 bg-white/90 px-3 py-2.5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            <div className="text-[10.5px] font-medium text-slate-400">
              精确费用
            </div>
            <div
              data-testid="audit-exact-cost"
              className="mt-0.5 font-mono text-[15px] font-semibold tracking-tight text-slate-900"
            >
              {totals && totals.exact_cost_requests > 0
                ? formatUsd(totals.exact_cost_usd)
                : "—"}
            </div>
            <div className="mt-0.5 truncate text-[10px] text-slate-400">
              {totals && totals.exact_cost_requests > 0
                ? `精确计费 ${totals.exact_cost_requests}/${totals.request_count} 次`
                : "上游未返 USD"}
            </div>
          </div>

          <div className="rounded-xl border border-slate-200/80 bg-white/90 px-3 py-2.5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
            <div className="text-[10.5px] font-medium text-slate-400">
              调用与时长
            </div>
            <div
              data-testid="audit-request-count"
              className="mt-0.5 flex items-baseline gap-1.5 font-mono text-[15px] font-semibold tracking-tight text-slate-900"
            >
              <span>{totals?.request_count ?? 0} 次</span>
              {totals && totals.error_count > 0 && (
                <span className="text-[10.5px] font-medium text-rose-500">
                  {totals.error_count} 错
                </span>
              )}
            </div>
            <div className="mt-0.5 truncate font-mono text-[10px] text-slate-400">
              音频 {formatSeconds(totals?.audio_seconds ?? 0)} ·{" "}
              {totals?.avg_latency_ms ?? 0}ms
            </div>
          </div>
        </div>

        {/* OpenRouter Key Live Quota Reconciliation Bar */}
        {showOpenRouterKeyCard && (
          <div
            data-testid="openrouter-key-bar"
            className="rounded-xl border border-sky-200/70 bg-sky-50/45 px-3 py-2"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-[11px] font-medium text-slate-700">
                <KeyRound className="h-3.5 w-3.5 text-sky-600" />
                <span>OpenRouter Key 账单核对</span>
                {keyUsage?.label && (
                  <span className="rounded bg-white/80 px-1.5 py-0.5 font-mono text-[10px] text-slate-500 ring-1 ring-slate-200/70">
                    {keyUsage.label}
                  </span>
                )}
              </div>
              <button
                type="button"
                disabled={loadingKeyUsage}
                onClick={() => void handleCheckOpenRouterKey()}
                className="rounded-lg border border-sky-200 bg-white px-2 py-0.5 text-[11px] font-medium text-sky-700 hover:bg-sky-50 disabled:opacity-50 transition"
              >
                {loadingKeyUsage
                  ? "查询中..."
                  : keyUsage
                    ? "刷新额度"
                    : "核对额度"}
              </button>
            </div>

            {keyUsage && (
              <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1 font-mono text-[10.5px] text-slate-600">
                <span>今日 {formatUsd(keyUsage.usage_daily_usd)}</span>
                <span>本月 {formatUsd(keyUsage.usage_monthly_usd)}</span>
                <span>
                  剩余{" "}
                  {keyUsage.limit_remaining_usd !== null
                    ? `${formatUsd(keyUsage.limit_remaining_usd)}${
                        keyUsage.limit_usd !== null
                          ? ` / ${formatUsd(keyUsage.limit_usd)}`
                          : ""
                      }`
                    : "无上限"}
                </span>
                {keyUsage.byok_usage_usd > 0 && (
                  <span>外部 BYOK {formatUsd(keyUsage.byok_usage_usd)}</span>
                )}
              </div>
            )}

            {keyUsageError && (
              <div className="mt-1 text-[10.5px] text-rose-600">
                {keyUsageError}
              </div>
            )}
          </div>
        )}

        {/* Per-Model Breakdown Section */}
        <section className="space-y-2">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2">
              <h2 className="text-xs font-semibold text-slate-700">
                按模型汇总
              </h2>
              {selectedModel && (
                <button
                  type="button"
                  onClick={() => setSelectedModel(null)}
                  className="inline-flex items-center gap-1 rounded-full bg-sky-50 px-2 py-0.5 font-mono text-[10.5px] text-sky-700 ring-1 ring-sky-200/80 hover:bg-sky-100/70 transition"
                >
                  <span className="max-w-[190px] truncate">{selectedModel}</span>
                  <X className="h-3 w-3" />
                </button>
              )}
            </div>
            <span className="text-[10.5px] text-slate-400">
              {report?.by_model.length ?? 0} 个模型 · 点击下钻
            </span>
          </div>

          {!report || report.by_model.length === 0 ? (
            <div
              data-testid="audit-empty-state"
              className="rounded-xl border border-dashed border-slate-200/90 bg-slate-50/50 px-4 py-7 text-center"
            >
              <div className="text-xs font-medium text-slate-500">
                暂无匹配的审计记录
              </div>
              <div className="mt-1 text-[11px] text-slate-400">
                使用语音输入或测试连接后，此处会自动按模型记录精确 Token 与费用
              </div>
            </div>
          ) : (
            <div className="space-y-2">
              {report.by_model.map((item) => {
                const isSelected = selectedModel === item.model;
                const sharePct =
                  maxModelTokens > 0
                    ? Math.max(4, Math.round((item.total_tokens / maxModelTokens) * 100))
                    : item.audio_seconds > 0
                      ? 25
                      : 0;

                return (
                  <button
                    key={`${item.provider}-${item.model}-${item.stage}`}
                    type="button"
                    data-testid="audit-model-card"
                    onClick={() =>
                      setSelectedModel((cur) =>
                        cur === item.model ? null : item.model,
                      )
                    }
                    className={`w-full rounded-xl border px-3 py-2.5 text-left transition ${
                      isSelected
                        ? "border-sky-300 bg-sky-50/40 ring-1 ring-sky-200/80"
                        : "border-slate-200/85 bg-white/95 hover:border-slate-300/90 hover:bg-white"
                    }`}
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5">
                          <span
                            className={`rounded-md px-1.5 py-0.5 text-[10px] font-medium ${
                              item.provider === "open_router"
                                ? "bg-sky-50 text-sky-700 ring-1 ring-sky-200/70"
                                : "bg-amber-50 text-amber-700 ring-1 ring-amber-200/70"
                            }`}
                          >
                            {providerLabel(item.provider)}
                          </span>
                          <span className="rounded-md bg-slate-100 px-1.5 py-0.5 text-[10px] font-medium text-slate-600">
                            {stageLabel(item.stage)}
                          </span>
                          {item.error_count > 0 && (
                            <span className="rounded-md bg-rose-50 px-1.5 py-0.5 text-[10px] font-medium text-rose-600">
                              {item.error_count} 失败
                            </span>
                          )}
                        </div>
                        <div className="mt-1 break-all font-mono text-[11.5px] font-semibold text-slate-900">
                          {item.model}
                        </div>
                      </div>

                      <div className="shrink-0 text-right">
                        <div className="font-mono text-[12px] font-semibold text-slate-900">
                          {item.total_tokens > 0
                            ? `${formatInt(item.total_tokens)} tok`
                            : item.audio_seconds > 0
                              ? formatSeconds(item.audio_seconds)
                              : `${item.request_count} 次`}
                        </div>
                        <div className="font-mono text-[10.5px] text-slate-500">
                          {item.exact_cost_requests > 0
                            ? formatUsd(item.exact_cost_usd)
                            : item.audio_seconds > 0 && item.total_tokens === 0
                              ? "按时长计量"
                              : "未返 USD"}
                        </div>
                      </div>
                    </div>

                    <div className="mt-2 flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 font-mono text-[10px] text-slate-400">
                      <div className="flex flex-wrap items-center gap-x-2">
                        {item.total_tokens > 0 && (
                          <span>
                            入 {formatInt(item.prompt_tokens)} · 出{" "}
                            {formatInt(item.completion_tokens)}
                          </span>
                        )}
                        {item.cached_tokens > 0 && (
                          <span className="text-emerald-600">
                            缓存 {formatInt(item.cached_tokens)}
                          </span>
                        )}
                        {item.audio_tokens > 0 && (
                          <span>音频tok {formatInt(item.audio_tokens)}</span>
                        )}
                        {item.reasoning_tokens > 0 && (
                          <span>推理 {formatInt(item.reasoning_tokens)}</span>
                        )}
                        {item.audio_seconds > 0 && item.total_tokens > 0 && (
                          <span>时长 {formatSeconds(item.audio_seconds)}</span>
                        )}
                      </div>
                      <span>
                        {item.request_count} 次 · 均 {item.avg_latency_ms}ms
                      </span>
                    </div>

                    {sharePct > 0 && (
                      <div className="mt-1.5 h-1 w-full overflow-hidden rounded-full bg-slate-100">
                        <div
                          className={`h-full rounded-full transition-all ${
                            item.provider === "open_router"
                              ? "bg-sky-500/75"
                              : "bg-amber-500/70"
                          }`}
                          style={{ width: `${sharePct}%` }}
                        />
                      </div>
                    )}
                  </button>
                );
              })}
            </div>
          )}
        </section>

        {/* Recent Call Details Section */}
        {report && report.entries.length > 0 && (
          <section className="space-y-1.5 pt-0.5">
            <div className="flex items-center justify-between">
              <h2 className="text-xs font-semibold text-slate-700">调用明细</h2>
              <span className="text-[10.5px] text-slate-400">
                显示 {report.entries.length} / {report.total_entries_matched} 条
              </span>
            </div>

            <div className="divide-y divide-slate-100 rounded-xl border border-slate-200/80 bg-white/90">
              {report.entries.map((entry) => (
                <AuditEntryRow
                  key={entry.id}
                  entry={entry}
                  onSelectModel={(m) => setSelectedModel(m)}
                />
              ))}
            </div>
          </section>
        )}
      </main>

      {/* Audit Footer Action Bar */}
      <footer className="flex shrink-0 items-center justify-between gap-2 border-t border-slate-100/90 bg-white/85 px-5 py-3 backdrop-blur-md">
        <div className="min-w-0 flex-1">
          {feedback ? (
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
          ) : (
            <span className="text-[11px] text-slate-400">
              本地账本 · 仅计元数据
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          {confirmClear ? (
            <>
              <button
                type="button"
                disabled={clearing}
                onClick={() => setConfirmClear(false)}
                className="rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-[11.5px] font-medium text-slate-600 hover:bg-slate-50 transition"
              >
                取消
              </button>
              <button
                type="button"
                disabled={clearing}
                onClick={() => void handleConfirmClear()}
                className="rounded-lg bg-rose-600 px-2.5 py-1.5 text-[11.5px] font-medium text-white hover:bg-rose-700 disabled:opacity-50 transition"
              >
                {clearing ? "清空中..." : "确认清空"}
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                disabled={
                  exporting !== null ||
                  !report ||
                  report.total_entries_matched === 0
                }
                onClick={() => void handleExport("csv")}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200/90 bg-white px-2.5 py-1.5 text-[11.5px] font-medium text-slate-700 hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-45 transition"
              >
                <Download className="h-3 w-3" />
                CSV
              </button>
              <button
                type="button"
                disabled={
                  exporting !== null ||
                  !report ||
                  report.total_entries_matched === 0
                }
                onClick={() => void handleExport("json")}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200/90 bg-white px-2.5 py-1.5 text-[11.5px] font-medium text-slate-700 hover:bg-slate-50 disabled:cursor-not-allowed disabled:opacity-45 transition"
              >
                <Download className="h-3 w-3" />
                JSON
              </button>
              <button
                type="button"
                disabled={!report || report.total_entries_matched === 0}
                onClick={() => setConfirmClear(true)}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200/90 bg-white px-2.5 py-1.5 text-[11.5px] font-medium text-slate-500 hover:border-rose-200 hover:bg-rose-50 hover:text-rose-600 disabled:cursor-not-allowed disabled:opacity-45 transition"
              >
                <Trash2 className="h-3 w-3" />
                清空
              </button>
            </>
          )}
        </div>
      </footer>
    </>
  );
}

function AuditEntryRow({
  entry,
  onSelectModel,
}: {
  entry: TokenAuditEntry;
  onSelectModel: (model: string) => void;
}) {
  return (
    <div
      data-testid="audit-entry-row"
      className="flex items-center justify-between gap-2 px-3 py-2 text-[11px]"
    >
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <span
            className={`h-1.5 w-1.5 shrink-0 rounded-full ${
              entry.status === "success" ? "bg-emerald-500" : "bg-rose-500"
            }`}
          />
          <span className="shrink-0 font-mono text-[10px] text-slate-400">
            {formatTimeShort(entry.timestamp_ms)}
          </span>
          <span className="shrink-0 rounded bg-slate-100 px-1 py-0.25 text-[9.5px] font-medium text-slate-600">
            {stageLabel(entry.stage)}
          </span>
          {entry.trigger === "connection_test" && (
            <span className="shrink-0 rounded bg-slate-100/80 px-1 py-0.25 text-[9.5px] text-slate-400">
              测试
            </span>
          )}
          <button
            type="button"
            onClick={() => onSelectModel(entry.model)}
            title={`筛选模型 ${entry.model}`}
            className="truncate font-mono text-[11px] font-medium text-slate-800 hover:text-sky-700 transition"
          >
            {entry.model}
          </button>
        </div>
      </div>

      <div className="flex shrink-0 items-center gap-2 font-mono text-[10.5px]">
        <span className="text-slate-700">
          {entry.total_tokens > 0
            ? `${formatInt(entry.total_tokens)} tok`
            : entry.audio_seconds !== null
              ? formatSeconds(entry.audio_seconds)
              : "—"}
        </span>
        {entry.cost_usd !== null && (
          <span className="text-slate-500">{formatUsd(entry.cost_usd)}</span>
        )}

        <InfoTooltip
          label="查看调用对账详情"
          align="right"
          placement="top"
          widthClass="w-72"
          trigger={<Info className="h-3 w-3" />}
          triggerClassName="inline-flex h-5 w-5 items-center justify-center rounded-md text-slate-400 hover:bg-slate-100 hover:text-slate-700 transition"
          content={
            <div className="space-y-1 font-mono text-[10.5px]">
              <div className="font-sans text-[11px] font-semibold text-white">
                {providerLabel(entry.provider)} · {stageLabel(entry.stage)}（
                {precisionLabel(entry.precision)}）
              </div>
              <div>实际模型: {entry.model}</div>
              {entry.requested_model !== entry.model && (
                <div>请求模型: {entry.requested_model}</div>
              )}
              <div>
                Token: 入 {formatInt(entry.prompt_tokens)} / 出{" "}
                {formatInt(entry.completion_tokens)} / 总{" "}
                {formatInt(entry.total_tokens)}
              </div>
              {(entry.cached_tokens > 0 ||
                entry.audio_tokens > 0 ||
                entry.reasoning_tokens > 0) && (
                <div>
                  细分: 缓存 {formatInt(entry.cached_tokens)} · 音频{" "}
                  {formatInt(entry.audio_tokens)} · 推理{" "}
                  {formatInt(entry.reasoning_tokens)}
                </div>
              )}
              {entry.audio_seconds !== null && (
                <div>音频时长: {entry.audio_seconds.toFixed(2)}s</div>
              )}
              {entry.cost_usd !== null && (
                <div>精确费用: {formatUsd(entry.cost_usd)}</div>
              )}
              {entry.upstream_cost_usd !== null && (
                <div>外部 BYOK 成本: {formatUsd(entry.upstream_cost_usd)}</div>
              )}
              <div>耗时: {entry.latency_ms}ms</div>
              {entry.request_id && (
                <div className="break-all text-sky-300">
                  Request ID: {entry.request_id}
                </div>
              )}
              <div className="break-all text-slate-400">
                Session: {entry.session_id}
              </div>
              {entry.error_message && (
                <div className="break-all text-rose-300">
                  错误: {entry.error_message}
                </div>
              )}
            </div>
          }
        />
      </div>
    </div>
  );
}
