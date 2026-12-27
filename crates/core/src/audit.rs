use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::ApiProvider;

const OPENROUTER_REFERER: &str = "https://github.com/Zilize/voice-input-desktop";
const OPENROUTER_APP_TITLE: &str = "Voice Input";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditStage {
    Asr,
    Polish,
}

impl AuditStage {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Asr => "语音识别",
            Self::Polish => "书面润色",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditTrigger {
    VoiceInput,
    ConnectionTest,
}

impl AuditTrigger {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::VoiceInput => "语音输入",
            Self::ConnectionTest => "连接测试",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditStatus {
    Success,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsagePrecision {
    /// Upstream API returned authoritative token or cost usage metadata.
    Exact,
    /// Only audio duration was reported or locally measured (e.g. duration-metered ASR).
    DurationOnly,
    /// Upstream response omitted usage metadata (or request failed before billing).
    #[default]
    Unreported,
}

/// Authoritative per-call metering metrics extracted directly from upstream API responses.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiUsageMetrics {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub audio_tokens: u64,
    /// Billed or measured audio duration in seconds (for ASR calls).
    #[serde(default)]
    pub audio_seconds: Option<f64>,
    /// Exact billed USD cost returned by provider (e.g. OpenRouter Usage Accounting `usage.cost`).
    #[serde(default)]
    pub cost_usd: Option<f64>,
    /// Exact upstream provider cost in USD when using OpenRouter external BYOK keys.
    #[serde(default)]
    pub upstream_cost_usd: Option<f64>,
    /// Upstream generation / task / request identifier for 1:1 bill cross-checking.
    #[serde(default)]
    pub request_id: Option<String>,
    /// Actual resolved model returned by upstream response, when present.
    #[serde(default)]
    pub response_model: Option<String>,
    #[serde(default)]
    pub precision: UsagePrecision,
}

/// Single immutable BYOK audit record persisted locally (metadata only, never stores speech content).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenAuditEntry {
    pub id: String,
    pub session_id: String,
    pub timestamp_ms: i64,
    pub provider: ApiProvider,
    pub model: String,
    pub requested_model: String,
    pub stage: AuditStage,
    pub trigger: AuditTrigger,
    pub status: AuditStatus,
    pub latency_ms: u64,
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub audio_tokens: u64,
    #[serde(default)]
    pub audio_seconds: Option<f64>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub upstream_cost_usd: Option<f64>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub precision: UsagePrecision,
    #[serde(default)]
    pub error_message: Option<String>,
}

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub fn new_session_id() -> String {
    Uuid::new_v4().to_string()
}

impl TokenAuditEntry {
    #[allow(clippy::too_many_arguments)]
    pub fn from_call(
        session_id: impl Into<String>,
        provider: ApiProvider,
        requested_model: impl Into<String>,
        stage: AuditStage,
        trigger: AuditTrigger,
        status: AuditStatus,
        latency_ms: u64,
        usage: ApiUsageMetrics,
        error_message: Option<String>,
    ) -> Self {
        let requested = requested_model.into();
        let effective_model = usage
            .response_model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| requested.clone());
        let total_tokens = if usage.total_tokens > 0 {
            usage.total_tokens
        } else {
            usage.prompt_tokens.saturating_add(usage.completion_tokens)
        };

        Self {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.into(),
            timestamp_ms: now_epoch_ms(),
            provider,
            model: effective_model,
            requested_model: requested,
            stage,
            trigger,
            status,
            latency_ms,
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            total_tokens,
            cached_tokens: usage.cached_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            audio_tokens: usage.audio_tokens,
            audio_seconds: usage.audio_seconds.filter(|v| v.is_finite() && *v >= 0.0),
            cost_usd: usage.cost_usd.filter(|v| v.is_finite() && *v >= 0.0),
            upstream_cost_usd: usage
                .upstream_cost_usd
                .filter(|v| v.is_finite() && *v >= 0.0),
            request_id: usage
                .request_id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            precision: usage.precision,
            error_message: error_message
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuditQuery {
    #[serde(default)]
    pub since_ms: Option<i64>,
    #[serde(default)]
    pub provider: Option<ApiProvider>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub stage: Option<AuditStage>,
    #[serde(default = "default_true")]
    pub include_tests: bool,
    #[serde(default)]
    pub limit: Option<usize>,
}

impl Default for AuditQuery {
    fn default() -> Self {
        Self {
            since_ms: None,
            provider: None,
            model: None,
            stage: None,
            include_tests: true,
            limit: Some(100),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuditTotals {
    pub request_count: u64,
    pub success_count: u64,
    pub error_count: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub audio_tokens: u64,
    pub audio_seconds: f64,
    pub exact_cost_usd: f64,
    pub exact_cost_requests: u64,
    pub upstream_cost_usd: f64,
    pub avg_latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelAuditSummary {
    pub provider: ApiProvider,
    pub model: String,
    pub stage: AuditStage,
    pub request_count: u64,
    pub success_count: u64,
    pub error_count: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub audio_tokens: u64,
    pub audio_seconds: f64,
    pub exact_cost_usd: f64,
    pub exact_cost_requests: u64,
    pub upstream_cost_usd: f64,
    pub avg_latency_ms: u64,
    pub last_used_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditReport {
    pub totals: AuditTotals,
    pub by_model: Vec<ModelAuditSummary>,
    pub entries: Vec<TokenAuditEntry>,
    pub total_entries_matched: usize,
    pub available_models: Vec<String>,
}

/// Crash-safe append-only JSONL ledger for BYOK token & cost auditing.
pub struct TokenAuditLedger {
    path: PathBuf,
    entries: Mutex<Vec<TokenAuditEntry>>,
}

impl TokenAuditLedger {
    pub fn open(path: PathBuf) -> Self {
        let loaded = load_entries_from_path(&path);
        Self {
            path,
            entries: Mutex::new(loaded),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&self, entry: TokenAuditEntry) -> Result<(), String> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| "审计账本锁异常".to_string())?;
        append_entry_to_path(&self.path, &entry)?;
        guard.push(entry);
        Ok(())
    }

    pub fn query(&self, query: &AuditQuery) -> Result<AuditReport, String> {
        let guard = self
            .entries
            .lock()
            .map_err(|_| "读取审计账本失败".to_string())?;
        Ok(build_audit_report(&guard, query))
    }

    pub fn export_csv(&self, query: &AuditQuery) -> Result<String, String> {
        let mut full_query = query.clone();
        full_query.limit = None;
        let report = self.query(&full_query)?;
        Ok(render_entries_csv(&report.entries))
    }

    pub fn export_json(&self, query: &AuditQuery) -> Result<String, String> {
        let mut full_query = query.clone();
        full_query.limit = None;
        let report = self.query(&full_query)?;
        serde_json::to_string_pretty(&report)
            .map_err(|e| format!("序列化审计报告失败: {e}"))
    }

    pub fn clear(&self) -> Result<(), String> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| "清空审计账本失败".to_string())?;
        if self.path.exists() {
            fs::write(&self.path, "").map_err(|e| format!("清空审计文件失败: {e}"))?;
        }
        guard.clear();
        Ok(())
    }
}

fn load_entries_from_path(path: &Path) -> Vec<TokenAuditEntry> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<TokenAuditEntry>(trimmed) {
            out.push(entry);
        }
    }
    out
}

fn append_entry_to_path(path: &Path, entry: &TokenAuditEntry) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建审计目录失败: {e}"))?;
    }
    let line = serde_json::to_string(entry).map_err(|e| format!("序列化审计记录失败: {e}"))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("打开审计文件失败: {e}"))?;
    writeln!(file, "{line}").map_err(|e| format!("写入审计记录失败: {e}"))?;
    file.flush().map_err(|e| format!("刷盘审计记录失败: {e}"))?;
    Ok(())
}

fn matches_query(entry: &TokenAuditEntry, query: &AuditQuery) -> bool {
    if let Some(since) = query.since_ms {
        if entry.timestamp_ms < since {
            return false;
        }
    }
    if let Some(provider) = query.provider {
        if entry.provider != provider {
            return false;
        }
    }
    if let Some(stage) = query.stage {
        if entry.stage != stage {
            return false;
        }
    }
    if !query.include_tests && entry.trigger == AuditTrigger::ConnectionTest {
        return false;
    }
    if let Some(model) = query
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        if entry.model != model {
            return false;
        }
    }
    true
}

#[derive(Default)]
struct ModelAcc {
    request_count: u64,
    success_count: u64,
    error_count: u64,
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
    cached_tokens: u64,
    cache_write_tokens: u64,
    reasoning_tokens: u64,
    audio_tokens: u64,
    audio_seconds: f64,
    exact_cost_usd: f64,
    exact_cost_requests: u64,
    upstream_cost_usd: f64,
    total_latency_ms: u128,
    last_used_ms: i64,
}

impl ModelAcc {
    fn absorb(&mut self, e: &TokenAuditEntry) {
        self.request_count += 1;
        match e.status {
            AuditStatus::Success => self.success_count += 1,
            AuditStatus::Error => self.error_count += 1,
        }
        self.prompt_tokens = self.prompt_tokens.saturating_add(e.prompt_tokens);
        self.completion_tokens = self.completion_tokens.saturating_add(e.completion_tokens);
        self.total_tokens = self.total_tokens.saturating_add(e.total_tokens);
        self.cached_tokens = self.cached_tokens.saturating_add(e.cached_tokens);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(e.cache_write_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(e.reasoning_tokens);
        self.audio_tokens = self.audio_tokens.saturating_add(e.audio_tokens);
        if let Some(sec) = e.audio_seconds {
            self.audio_seconds += sec;
        }
        if let Some(cost) = e.cost_usd {
            self.exact_cost_usd += cost;
            self.exact_cost_requests += 1;
        }
        if let Some(up_cost) = e.upstream_cost_usd {
            self.upstream_cost_usd += up_cost;
        }
        self.total_latency_ms += u128::from(e.latency_ms);
        if e.timestamp_ms > self.last_used_ms {
            self.last_used_ms = e.timestamp_ms;
        }
    }
}

fn provider_sort_key(p: ApiProvider) -> u8 {
    match p {
        ApiProvider::OpenRouter => 0,
        ApiProvider::Bailian => 1,
    }
}

pub fn build_audit_report(all_entries: &[TokenAuditEntry], query: &AuditQuery) -> AuditReport {
    let mut available_set = BTreeSet::new();
    for e in all_entries {
        if let Some(since) = query.since_ms {
            if e.timestamp_ms < since {
                continue;
            }
        }
        if let Some(provider) = query.provider {
            if e.provider != provider {
                continue;
            }
        }
        if !query.include_tests && e.trigger == AuditTrigger::ConnectionTest {
            continue;
        }
        available_set.insert(e.model.clone());
    }

    let mut matched: Vec<&TokenAuditEntry> = all_entries
        .iter()
        .filter(|e| matches_query(e, query))
        .collect();
    // Newest first for deterministic ledger display.
    matched.sort_by(|a, b| b.timestamp_ms.cmp(&a.timestamp_ms).then_with(|| b.id.cmp(&a.id)));

    let mut total_acc = ModelAcc::default();
    let mut grouped: BTreeMap<(u8, String, AuditStage), (ApiProvider, ModelAcc)> = BTreeMap::new();

    for e in &matched {
        total_acc.absorb(e);
        let key = (provider_sort_key(e.provider), e.model.clone(), e.stage);
        let entry = grouped
            .entry(key)
            .or_insert_with(|| (e.provider, ModelAcc::default()));
        entry.1.absorb(e);
    }

    let avg_latency = if total_acc.request_count > 0 {
        (total_acc.total_latency_ms / u128::from(total_acc.request_count)) as u64
    } else {
        0
    };

    let totals = AuditTotals {
        request_count: total_acc.request_count,
        success_count: total_acc.success_count,
        error_count: total_acc.error_count,
        prompt_tokens: total_acc.prompt_tokens,
        completion_tokens: total_acc.completion_tokens,
        total_tokens: total_acc.total_tokens,
        cached_tokens: total_acc.cached_tokens,
        cache_write_tokens: total_acc.cache_write_tokens,
        reasoning_tokens: total_acc.reasoning_tokens,
        audio_tokens: total_acc.audio_tokens,
        audio_seconds: total_acc.audio_seconds,
        exact_cost_usd: total_acc.exact_cost_usd,
        exact_cost_requests: total_acc.exact_cost_requests,
        upstream_cost_usd: total_acc.upstream_cost_usd,
        avg_latency_ms: avg_latency,
    };

    let mut by_model: Vec<ModelAuditSummary> = grouped
        .into_iter()
        .map(|((_, model, stage), (provider, acc))| {
            let model_avg_latency = if acc.request_count > 0 {
                (acc.total_latency_ms / u128::from(acc.request_count)) as u64
            } else {
                0
            };
            ModelAuditSummary {
                provider,
                model,
                stage,
                request_count: acc.request_count,
                success_count: acc.success_count,
                error_count: acc.error_count,
                prompt_tokens: acc.prompt_tokens,
                completion_tokens: acc.completion_tokens,
                total_tokens: acc.total_tokens,
                cached_tokens: acc.cached_tokens,
                cache_write_tokens: acc.cache_write_tokens,
                reasoning_tokens: acc.reasoning_tokens,
                audio_tokens: acc.audio_tokens,
                audio_seconds: acc.audio_seconds,
                exact_cost_usd: acc.exact_cost_usd,
                exact_cost_requests: acc.exact_cost_requests,
                upstream_cost_usd: acc.upstream_cost_usd,
                avg_latency_ms: model_avg_latency,
                last_used_ms: acc.last_used_ms,
            }
        })
        .collect();

    by_model.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| b.exact_cost_usd.total_cmp(&a.exact_cost_usd))
            .then_with(|| b.audio_seconds.total_cmp(&a.audio_seconds))
            .then_with(|| b.request_count.cmp(&a.request_count))
            .then_with(|| a.model.cmp(&b.model))
    });

    let total_entries_matched = matched.len();
    let entries: Vec<TokenAuditEntry> = match query.limit {
        Some(limit) => matched.into_iter().take(limit).cloned().collect(),
        None => matched.into_iter().cloned().collect(),
    };

    AuditReport {
        totals,
        by_model,
        entries,
        total_entries_matched,
        available_models: available_set.into_iter().collect(),
    }
}

fn csv_escape(val: &str) -> String {
    if val.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

pub fn render_entries_csv(entries: &[TokenAuditEntry]) -> String {
    // Prefix UTF-8 BOM so Microsoft Excel on Windows displays Chinese headers cleanly.
    let mut out = String::from("\u{FEFF}timestamp_ms,session_id,provider,stage,trigger,status,model,requested_model,prompt_tokens,completion_tokens,total_tokens,cached_tokens,cache_write_tokens,reasoning_tokens,audio_tokens,audio_seconds,cost_usd,upstream_cost_usd,latency_ms,precision,request_id,error_message\n");
    for e in entries {
        let fields = [
            e.timestamp_ms.to_string(),
            csv_escape(&e.session_id),
            csv_escape(e.provider.display_name()),
            csv_escape(e.stage.display_name()),
            csv_escape(e.trigger.display_name()),
            match e.status {
                AuditStatus::Success => "success".to_string(),
                AuditStatus::Error => "error".to_string(),
            },
            csv_escape(&e.model),
            csv_escape(&e.requested_model),
            e.prompt_tokens.to_string(),
            e.completion_tokens.to_string(),
            e.total_tokens.to_string(),
            e.cached_tokens.to_string(),
            e.cache_write_tokens.to_string(),
            e.reasoning_tokens.to_string(),
            e.audio_tokens.to_string(),
            e.audio_seconds
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default(),
            e.cost_usd.map(|v| format!("{v:.8}")).unwrap_or_default(),
            e.upstream_cost_usd
                .map(|v| format!("{v:.8}"))
                .unwrap_or_default(),
            e.latency_ms.to_string(),
            match e.precision {
                UsagePrecision::Exact => "exact".to_string(),
                UsagePrecision::DurationOnly => "duration_only".to_string(),
                UsagePrecision::Unreported => "unreported".to_string(),
            },
            csv_escape(e.request_id.as_deref().unwrap_or("")),
            csv_escape(e.error_message.as_deref().unwrap_or("")),
        ];
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    out
}

// ============================================================================
// OpenRouter Key Usage / Quota Reconciliation (GET /api/v1/key)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenRouterKeyUsage {
    pub label: String,
    pub usage_usd: f64,
    pub usage_daily_usd: f64,
    pub usage_weekly_usd: f64,
    pub usage_monthly_usd: f64,
    pub byok_usage_usd: f64,
    pub limit_usd: Option<f64>,
    pub limit_remaining_usd: Option<f64>,
    pub limit_reset: Option<String>,
    pub is_free_tier: bool,
}

#[derive(Debug, Deserialize)]
struct OpenRouterKeyEnvelope {
    data: OpenRouterKeyData,
}

#[derive(Debug, Deserialize)]
struct OpenRouterKeyData {
    #[serde(default)]
    label: String,
    #[serde(default)]
    usage: f64,
    #[serde(default)]
    usage_daily: f64,
    #[serde(default)]
    usage_weekly: f64,
    #[serde(default)]
    usage_monthly: f64,
    #[serde(default)]
    byok_usage: f64,
    #[serde(default)]
    limit: Option<f64>,
    #[serde(default)]
    limit_remaining: Option<f64>,
    #[serde(default)]
    limit_reset: Option<String>,
    #[serde(default)]
    is_free_tier: bool,
}

pub async fn fetch_openrouter_key_usage(
    key_endpoint_url: &str,
    api_key: &str,
) -> Result<OpenRouterKeyUsage, String> {
    crate::init_tls_provider();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))?;

    let resp = client
        .get(key_endpoint_url)
        .bearer_auth(api_key.trim())
        .header("HTTP-Referer", OPENROUTER_REFERER)
        .header("X-Title", OPENROUTER_APP_TITLE)
        .send()
        .await
        .map_err(|e| format!("查询 OpenRouter Key 额度失败: {e}"))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 OpenRouter Key 响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!(
            "OpenRouter Key 查询返回异常 ({}): {}",
            status.as_u16(),
            body.trim()
        ));
    }

    let parsed: OpenRouterKeyEnvelope =
        serde_json::from_str(&body).map_err(|e| format!("解析 OpenRouter Key 响应失败: {e}"))?;
    let d = parsed.data;
    Ok(OpenRouterKeyUsage {
        label: d.label,
        usage_usd: d.usage,
        usage_daily_usd: d.usage_daily,
        usage_weekly_usd: d.usage_weekly,
        usage_monthly_usd: d.usage_monthly,
        byok_usage_usd: d.byok_usage,
        limit_usd: d.limit,
        limit_remaining_usd: d.limit_remaining,
        limit_reset: d.limit_reset,
        is_free_tier: d.is_free_tier,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[allow(clippy::too_many_arguments)]
    fn sample_entry(
        ts: i64,
        provider: ApiProvider,
        model: &str,
        stage: AuditStage,
        trigger: AuditTrigger,
        prompt: u64,
        completion: u64,
        cost: Option<f64>,
        audio_secs: Option<f64>,
    ) -> TokenAuditEntry {
        let mut entry = TokenAuditEntry::from_call(
            format!("sess-{ts}"),
            provider,
            model,
            stage,
            trigger,
            AuditStatus::Success,
            320,
            ApiUsageMetrics {
                prompt_tokens: prompt,
                completion_tokens: completion,
                total_tokens: prompt + completion,
                cached_tokens: if prompt > 100 { 40 } else { 0 },
                audio_seconds: audio_secs,
                cost_usd: cost,
                request_id: Some(format!("gen-{ts}")),
                precision: if cost.is_some() || prompt + completion > 0 {
                    UsagePrecision::Exact
                } else {
                    UsagePrecision::DurationOnly
                },
                ..Default::default()
            },
            None,
        );
        entry.timestamp_ms = ts;
        entry
    }

    #[test]
    fn jsonl_ledger_persists_recovers_corrupted_lines_and_aggregates_by_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token_audit.jsonl");

        let ledger = TokenAuditLedger::open(path.clone());
        ledger
            .record(sample_entry(
                1_000,
                ApiProvider::OpenRouter,
                "openai/gpt-4o-mini-transcribe",
                AuditStage::Asr,
                AuditTrigger::VoiceInput,
                120,
                40,
                Some(0.0005),
                Some(6.5),
            ))
            .unwrap();
        ledger
            .record(sample_entry(
                2_000,
                ApiProvider::OpenRouter,
                "openai/gpt-4o-mini",
                AuditStage::Polish,
                AuditTrigger::VoiceInput,
                260,
                55,
                Some(0.00012),
                None,
            ))
            .unwrap();
        ledger
            .record(sample_entry(
                3_000,
                ApiProvider::Bailian,
                "qwen-turbo",
                AuditStage::Polish,
                AuditTrigger::ConnectionTest,
                15,
                3,
                None,
                None,
            ))
            .unwrap();

        // Append a malformed trailing line to simulate an interrupted write.
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "{{broken-json-line").unwrap();

        let reloaded = TokenAuditLedger::open(path);
        let report_all = reloaded.query(&AuditQuery::default()).unwrap();
        assert_eq!(report_all.totals.request_count, 3);
        assert_eq!(report_all.totals.total_tokens, 160 + 315 + 18);
        assert_eq!(report_all.totals.exact_cost_requests, 2);
        assert!((report_all.totals.exact_cost_usd - 0.00062).abs() < 1e-9);
        assert!((report_all.totals.audio_seconds - 6.5).abs() < 1e-9);
        assert_eq!(report_all.by_model.len(), 3);
        // Sorted by total_tokens DESC -> gpt-4o-mini (315) comes first.
        assert_eq!(report_all.by_model[0].model, "openai/gpt-4o-mini");

        // Excluding connection_test hides the qwen-turbo probe entry.
        let no_tests = reloaded
            .query(&AuditQuery {
                include_tests: false,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(no_tests.totals.request_count, 2);
        assert_eq!(no_tests.by_model.len(), 2);

        // Filtering by since_ms & provider works accurately.
        let openrouter_recent = reloaded
            .query(&AuditQuery {
                since_ms: Some(1_500),
                provider: Some(ApiProvider::OpenRouter),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(openrouter_recent.totals.request_count, 1);
        assert_eq!(openrouter_recent.entries[0].model, "openai/gpt-4o-mini");

        // CSV export contains UTF-8 BOM and all matched rows.
        let csv = reloaded.export_csv(&AuditQuery::default()).unwrap();
        assert!(csv.starts_with('\u{FEFF}'));
        assert!(csv.contains("openai/gpt-4o-mini-transcribe"));
        assert!(csv.contains("gen-2000"));

        reloaded.clear().unwrap();
        assert_eq!(
            reloaded.query(&AuditQuery::default()).unwrap().totals.request_count,
            0
        );
    }

    #[tokio::test]
    async fn fetch_openrouter_key_usage_parses_official_schema() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            assert!(req.starts_with("get /api/v1/key "));
            assert!(req.contains("authorization: bearer sk-or-test-key"));

            let body = r#"{"data":{"label":"sk-or-v1-abc...xyz","usage":1.25,"usage_daily":0.08,"usage_weekly":0.42,"usage_monthly":1.25,"byok_usage":0.15,"limit":20.0,"limit_remaining":18.75,"limit_reset":"monthly","is_free_tier":false}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let usage = fetch_openrouter_key_usage(
            &format!("http://{}/api/v1/key", addr),
            "sk-or-test-key",
        )
        .await
        .unwrap();
        server.await.unwrap();

        assert_eq!(usage.label, "sk-or-v1-abc...xyz");
        assert!((usage.usage_usd - 1.25).abs() < 1e-9);
        assert!((usage.usage_daily_usd - 0.08).abs() < 1e-9);
        assert_eq!(usage.limit_usd, Some(20.0));
        assert_eq!(usage.limit_remaining_usd, Some(18.75));
        assert_eq!(usage.limit_reset.as_deref(), Some("monthly"));
        assert!(!usage.is_free_tier);
    }
}
