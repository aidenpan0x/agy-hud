use crate::config::HudConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Unified statusline stdin JSON payload supporting both Antigravity CLI (`agy`)
/// native telemetry fields and Claude Code compatible statusline fields.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StdinData {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub session_name: Option<String>,
    #[serde(default)]
    pub conversation_title: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub transcript_path: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub terminal_width: Option<usize>,
    #[serde(default)]
    pub exceeds_200k_tokens: Option<bool>,
    #[serde(default)]
    pub agent_state: Option<String>,
    #[serde(default)]
    pub cycle_mode: Option<String>,
    #[serde(default)]
    pub plan_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default)]
    pub tool_confirmation_pending: Option<bool>,
    #[serde(default)]
    pub task_count: Option<usize>,
    #[serde(default)]
    pub workspace: Option<WorkspacePayload>,
    #[serde(default)]
    pub model: Option<ModelPayload>,
    #[serde(default)]
    pub agent: Option<NamedObject>,
    #[serde(default)]
    pub sandbox: Option<SandboxPayload>,
    #[serde(default)]
    pub vcs: Option<VcsPayload>,
    #[serde(default)]
    pub output_style: Option<NamedObject>,
    #[serde(default)]
    pub context_window: Option<ContextWindowPayload>,
    #[serde(default)]
    pub cost: Option<CostPayload>,
    #[serde(default)]
    pub quota: Option<BTreeMap<String, AgyQuotaBucket>>,
    #[serde(default)]
    pub rate_limits: Option<RateLimitsPayload>,
    #[serde(default)]
    pub prompt_cache: Option<PromptCachePayload>,
    #[serde(default)]
    pub effort: Option<EffortPayload>,
    #[serde(default)]
    pub worktree: Option<WorktreePayload>,
    /// Populated from `~/.gemini/antigravity-cli/settings.json` (`toolPermission`) or stdin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_permission: Option<String>,
    /// Preserve any forward-compatible fields emitted by newer Antigravity CLI versions.
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_fields: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspacePayload {
    #[serde(default)]
    pub current_dir: Option<String>,
    #[serde(default)]
    pub project_dir: Option<String>,
    #[serde(default)]
    pub added_dirs: Option<Vec<String>>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub git_worktree: Option<String>,
    #[serde(default)]
    pub repo: Option<GitRepoIdentity>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GitRepoIdentity {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelPayload {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    /// Antigravity native reasoning effort field (`low`, `medium`, `high`, `xhigh`, `max`).
    #[serde(default)]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NamedObject {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SandboxPayload {
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VcsPayload {
    #[serde(rename = "type", default)]
    pub vcs_type: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContextWindowPayload {
    #[serde(default)]
    pub context_window_size: Option<u64>,
    #[serde(default)]
    pub total_input_tokens: Option<u64>,
    #[serde(default)]
    pub total_output_tokens: Option<u64>,
    #[serde(default)]
    pub current_usage: Option<CurrentUsagePayload>,
    #[serde(default)]
    pub used_percentage: Option<f64>,
    #[serde(default)]
    pub remaining_percentage: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CurrentUsagePayload {
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    pub cache_read_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CostPayload {
    #[serde(default)]
    pub total_cost_usd: Option<f64>,
    /// Antigravity native session cost field (`cost.total_usd`).
    #[serde(default)]
    pub total_usd: Option<f64>,
    #[serde(default)]
    pub subagent_usd: Option<f64>,
    #[serde(default)]
    pub total_duration_ms: Option<f64>,
    #[serde(default)]
    pub total_api_duration_ms: Option<f64>,
    #[serde(default)]
    pub total_lines_added: Option<u64>,
    #[serde(default)]
    pub total_lines_removed: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgyQuotaBucket {
    #[serde(default)]
    pub remaining_fraction: Option<f64>,
    #[serde(default)]
    pub remaining_amount: Option<f64>,
    #[serde(default)]
    pub reset_time: Option<String>,
    #[serde(default)]
    pub reset_in_seconds: Option<i64>,
    #[serde(default)]
    pub disabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RateLimitsPayload {
    #[serde(default)]
    pub five_hour: Option<RateLimitWindow>,
    #[serde(default)]
    pub seven_day: Option<RateLimitWindow>,
    #[serde(default)]
    pub spend_limit: Option<RateLimitWindow>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RateLimitWindow {
    #[serde(default)]
    pub used_percentage: Option<f64>,
    #[serde(default)]
    pub resets_at: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PromptCachePayload {
    #[serde(default)]
    pub warm: Option<bool>,
    #[serde(default)]
    pub caching_observed: Option<bool>,
    #[serde(default)]
    pub ttl: Option<String>,
    #[serde(default)]
    pub expires_at: Option<f64>,
    #[serde(default)]
    pub hit_ratio: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EffortPayload {
    #[serde(default)]
    pub level: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorktreePayload {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolStatus {
    Running,
    Completed,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolEntry {
    pub id: String,
    pub name: String,
    pub target: Option<String>,
    pub status: ToolStatus,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    Running,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEntry {
    pub id: String,
    pub agent_type: String,
    pub model: Option<String>,
    pub description: Option<String>,
    pub status: AgentStatus,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub agent_id: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenTaskKind {
    Agent,
    Workflow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTask {
    pub kind: OpenTaskKind,
    pub start_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
}

impl SessionTokenUsage {
    pub fn total(self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_creation_tokens)
            .saturating_add(self.cache_read_tokens)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TranscriptData {
    pub tools: Vec<ToolEntry>,
    pub skills: Vec<String>,
    pub mcp_servers: Vec<String>,
    pub mcp_errors: Vec<String>,
    pub agents: Vec<AgentEntry>,
    pub todos: Vec<TodoItem>,
    pub open_tasks: Vec<OpenTask>,
    pub session_start_ms: Option<i64>,
    pub last_assistant_response_ms: Option<i64>,
    pub last_assistant_model: Option<String>,
    pub advisor_model: Option<String>,
    pub custom_title: Option<String>,
    pub session_tokens: Option<SessionTokenUsage>,
    /// Keep model attribution across transcript checkpoints, including effort switches.
    pub agy_tokens_by_day: BTreeMap<String, BTreeMap<String, SessionTokenUsage>>,
    pub last_turn_tokens: Option<SessionTokenUsage>,
    pub context_tokens: Option<u64>,
    pub compaction_count: usize,
    pub ultracode_active: bool,
    pub derived_output_speed: Option<f64>,
    pub derived_cache_hit_ratio: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct ScopedUsageWindow {
    pub label: String,
    pub percent: Option<u8>,
    pub reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct UsageData {
    pub five_hour: Option<u8>,
    pub seven_day: Option<u8>,
    pub five_hour_reset_at_ms: Option<i64>,
    pub seven_day_reset_at_ms: Option<i64>,
    pub balance_label: Option<String>,
    pub scoped_windows: Vec<ScopedUsageWindow>,
}

impl UsageData {
    pub fn is_limit_reached(&self) -> bool {
        self.five_hour == Some(100) || self.seven_day == Some(100)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExternalUsageSnapshot {
    #[serde(default)]
    pub five_hour: Option<ExternalWindow>,
    #[serde(default)]
    pub seven_day: Option<ExternalWindow>,
    #[serde(default)]
    pub updated_at: Option<serde_json::Value>,
    #[serde(default)]
    pub balance_label: Option<String>,
    #[serde(default)]
    pub model_scoped: Option<Vec<ExternalScopedWindow>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExternalWindow {
    #[serde(default)]
    pub used_percentage: Option<f64>,
    #[serde(default)]
    pub resets_at: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExternalScopedWindow {
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub utilization: Option<f64>,
    #[serde(default)]
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub used_percent: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LineDiff {
    pub added: u64,
    pub deleted: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChangeType {
    Modified,
    Added,
    Deleted,
}

#[derive(Debug, Clone)]
pub struct TrackedFile {
    pub basename: String,
    pub full_path: String,
    pub change_type: FileChangeType,
    pub line_diff: Option<LineDiff>,
}

#[derive(Debug, Clone, Default)]
pub struct FileStats {
    pub modified: usize,
    pub added: usize,
    pub deleted: usize,
    pub untracked: usize,
    pub tracked_files: Vec<TrackedFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VcsKind {
    #[default]
    Git,
    Jj,
}

#[derive(Debug, Clone, Default)]
pub struct GitStatus {
    pub branch: String,
    pub is_dirty: bool,
    pub ahead: usize,
    pub behind: usize,
    pub file_stats: Option<FileStats>,
    pub line_diff: Option<LineDiff>,
    pub branch_url: Option<String>,
    pub vcs: VcsKind,
    pub conflict: bool,
    pub worktree_name: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ConfigCounts {
    /// Count of `AGENTS.md` / `GEMINI.md` / `CLAUDE.md` instruction files.
    pub instruction_md_count: usize,
    pub instruction_label: &'static str,
    pub rules_count: usize,
    pub mcp_count: usize,
    pub hooks_count: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CostTotals {
    pub today_usd: f64,
    pub week_usd: Option<f64>,
    pub today_estimated: bool,
    pub week_estimated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AuthInfo {
    pub plan_label: Option<String>,
    pub user_label: Option<String>,
    pub email: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RenderContext {
    pub stdin: StdinData,
    pub transcript: TranscriptData,
    pub config_counts: ConfigCounts,
    pub cost_totals: Option<CostTotals>,
    pub output_speed: Option<f64>,
    pub git_status: Option<GitStatus>,
    pub usage_data: Option<UsageData>,
    pub memory_usage: Option<MemoryInfo>,
    pub config: HudConfig,
    pub extra_label: Option<String>,
    pub auth_info: Option<AuthInfo>,
}
