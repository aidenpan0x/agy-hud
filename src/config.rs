use crate::i18n::Language;
use crate::sanitize::sanitize_display_text;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineLayout {
    #[default]
    Expanded,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathLevels {
    Count(usize),
    Full,
}

impl Default for PathLevels {
    fn default() -> Self {
        Self::Count(1)
    }
}

impl Serialize for PathLevels {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Count(n) => serializer.serialize_u64(*n as u64),
            Self::Full => serializer.serialize_str("full"),
        }
    }
}

impl<'de> Deserialize<'de> for PathLevels {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        match v {
            Value::Number(num) => match num.as_u64() {
                Some(1) => Ok(Self::Count(1)),
                Some(2) => Ok(Self::Count(2)),
                Some(3) => Ok(Self::Count(3)),
                _ => Err(serde::de::Error::custom(
                    "pathLevels must be 1, 2, 3, or \"full\"",
                )),
            },
            Value::String(s) if s == "full" => Ok(Self::Full),
            _ => Err(serde::de::Error::custom(
                "pathLevels must be 1, 2, 3, or \"full\"",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HudElement {
    #[serde(rename = "project")]
    Project,
    #[serde(rename = "addedDirs")]
    AddedDirs,
    #[serde(rename = "context")]
    Context,
    #[serde(rename = "usage")]
    Usage,
    #[serde(rename = "promptCache")]
    PromptCache,
    #[serde(rename = "cacheHitRate")]
    CacheHitRate,
    #[serde(rename = "memory")]
    Memory,
    #[serde(rename = "environment")]
    Environment,
    #[serde(rename = "tools")]
    Tools,
    #[serde(rename = "skills")]
    Skills,
    #[serde(rename = "mcp")]
    Mcp,
    #[serde(rename = "agents")]
    Agents,
    #[serde(rename = "todos")]
    Todos,
    #[serde(rename = "sessionTime")]
    SessionTime,
    #[serde(rename = "sessionTokens")]
    SessionTokens,
    #[serde(rename = "cost")]
    Cost,
    #[serde(rename = "compactions")]
    Compactions,
}

impl HudElement {
    pub fn is_activity(self) -> bool {
        matches!(
            self,
            Self::Tools | Self::Skills | Self::Mcp | Self::Agents | Self::Todos
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FirstLineSegment {
    #[serde(rename = "model")]
    Model,
    #[serde(rename = "project")]
    Project,
    #[serde(rename = "advisor")]
    Advisor,
    #[serde(rename = "sessionName")]
    SessionName,
    #[serde(rename = "version")]
    Version,
    #[serde(rename = "extra")]
    Extra,
    #[serde(rename = "duration")]
    Duration,
    #[serde(rename = "cost")]
    Cost,
    #[serde(rename = "speed")]
    Speed,
    #[serde(rename = "auth")]
    Auth,
    #[serde(rename = "compactions")]
    Compactions,
    #[serde(rename = "agentCount")]
    AgentCount,
    #[serde(rename = "workflowCount")]
    WorkflowCount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BranchOverflow {
    #[default]
    Truncate,
    Wrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AddedDirsLayout {
    #[default]
    Inline,
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextValueMode {
    #[default]
    Percent,
    Tokens,
    Remaining,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageValueMode {
    #[default]
    Percent,
    Remaining,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeeklyCostPeriod {
    #[default]
    Quota,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EffortFormatMode {
    #[default]
    Full,
    Symbol,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptCacheFormat {
    #[default]
    Absolute,
    Relative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelFormatMode {
    #[default]
    Full,
    Compact,
    Short,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelSourceMode {
    Auto,
    #[default]
    Stdin,
    Transcript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomLinePosition {
    First,
    #[default]
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TimeFormatMode {
    #[default]
    #[serde(rename = "relative")]
    Relative,
    #[serde(rename = "absolute")]
    Absolute,
    #[serde(rename = "both")]
    Both,
    #[serde(rename = "elapsed")]
    Elapsed,
    #[serde(rename = "elapsedAndAbsolute")]
    ElapsedAndAbsolute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HourCycleMode {
    #[default]
    Auto,
    H11,
    H12,
    H23,
    H24,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HudColorName {
    #[serde(rename = "dim")]
    Dim,
    #[serde(rename = "red")]
    Red,
    #[serde(rename = "green")]
    Green,
    #[serde(rename = "yellow")]
    Yellow,
    #[serde(rename = "magenta")]
    Magenta,
    #[serde(rename = "cyan")]
    Cyan,
    #[serde(rename = "brightBlue")]
    BrightBlue,
    #[serde(rename = "brightMagenta")]
    BrightMagenta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudColorValue {
    Named(HudColorName),
    Ansi256(u8),
    Hex(u8, u8, u8),
}

impl Serialize for HudColorValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Named(n) => n.serialize(serializer),
            Self::Ansi256(idx) => serializer.serialize_u8(*idx),
            Self::Hex(r, g, b) => serializer.serialize_str(&format!("#{r:02x}{g:02x}{b:02x}")),
        }
    }
}

impl<'de> Deserialize<'de> for HudColorValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        parse_color_value(&v).map_err(serde::de::Error::custom)
    }
}

pub fn parse_color_value(v: &Value) -> Result<HudColorValue, String> {
    match v {
        Value::Number(num) => {
            if let Some(u) = num.as_u64()
                && u <= 255
                && let Ok(idx) = u8::try_from(u)
            {
                return Ok(HudColorValue::Ansi256(idx));
            }
            Err("color index must be an integer 0-255".to_owned())
        }
        Value::String(s) => {
            if let Some(hex) = s.strip_prefix('#')
                && hex.len() == 6
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
            {
                let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0);
                let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
                let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0);
                return Ok(HudColorValue::Hex(r, g, b));
            }
            let named = match s.as_str() {
                "dim" => Some(HudColorName::Dim),
                "red" => Some(HudColorName::Red),
                "green" => Some(HudColorName::Green),
                "yellow" => Some(HudColorName::Yellow),
                "magenta" => Some(HudColorName::Magenta),
                "cyan" => Some(HudColorName::Cyan),
                "brightBlue" => Some(HudColorName::BrightBlue),
                "brightMagenta" => Some(HudColorName::BrightMagenta),
                _ => None,
            };
            named.map(HudColorValue::Named).ok_or_else(|| {
                "expected a named color, 256-color integer (0-255), or \"#rrggbb\"".to_owned()
            })
        }
        _ => Err("expected a named color, 256-color integer (0-255), or \"#rrggbb\"".to_owned()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GitStatusConfig {
    pub enabled: bool,
    pub show_dirty: bool,
    pub show_ahead_behind: bool,
    pub show_file_stats: bool,
    pub show_worktree: bool,
    pub branch_overflow: BranchOverflow,
    pub protected_branches: Vec<String>,
    pub push_warning_threshold: usize,
    pub push_critical_threshold: usize,
}

impl Default for GitStatusConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_dirty: true,
            show_ahead_behind: false,
            show_file_stats: false,
            show_worktree: false,
            branch_overflow: BranchOverflow::Truncate,
            protected_branches: Vec::new(),
            push_warning_threshold: 0,
            push_critical_threshold: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct JjStatusConfig {
    pub enabled: bool,
    pub show_dirty: bool,
    pub show_conflicts: bool,
}

impl Default for JjStatusConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            show_dirty: true,
            show_conflicts: true,
        }
    }
}

/// Price of one model in USD per million tokens, read by `display.estimateCost`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CostRate {
    pub model: String,
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
    pub cache_creation: f64,
}

/// Canonical form shared by configured rate models and transcript model names,
/// so `Gemini 4 Carbon (High)` and `gemini-4-carbon-high` compare equal.
pub(crate) fn normalize_model_id(model: &str) -> String {
    model
        .trim()
        .to_ascii_lowercase()
        .replace(" (", "-")
        .replace([' ', '_'], "-")
        .trim_end_matches(')')
        .to_owned()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DisplayConfig {
    pub show_model: bool,
    pub show_project: bool,
    pub show_launch_dir: bool,
    pub show_added_dirs: bool,
    pub added_dirs_layout: AddedDirsLayout,
    pub show_context_bar: bool,
    pub context_value: ContextValueMode,
    pub show_config_counts: bool,
    pub show_cost: bool,
    pub estimate_cost: bool,
    pub cost_rates: Vec<CostRate>,
    pub show_routed_cost: bool,
    pub show_daily_cost: bool,
    pub show_weekly_cost: bool,
    pub weekly_cost_period: WeeklyCostPeriod,
    pub show_duration: bool,
    pub show_speed: bool,
    pub show_token_breakdown: bool,
    pub show_usage: bool,
    pub usage_value: UsageValueMode,
    pub usage_bar_enabled: bool,
    pub show_reset_label: bool,
    pub usage_compact: bool,
    pub show_model_scoped_usage: bool,
    pub usage_pace: bool,
    pub show_tools: bool,
    pub show_skills: bool,
    pub show_mcp: bool,
    pub tool_name_max_length: usize,
    pub tools_max_visible: usize,
    pub skills_max_visible: usize,
    pub show_agents: bool,
    pub show_todos: bool,
    pub show_session_name: bool,
    pub show_auth: bool,
    pub show_auth_user: bool,
    pub auth_user_full_email: bool,
    pub auth_user_length: usize,
    pub show_claude_code_version: bool,
    pub show_effort_level: bool,
    pub effort_format: EffortFormatMode,
    pub show_agent_effort: bool,
    pub show_memory_usage: bool,
    pub show_prompt_cache: bool,
    pub prompt_cache_format: PromptCacheFormat,
    pub show_cache_hit_rate: bool,
    pub show_session_tokens: bool,
    pub show_last_turn_tokens: bool,
    pub show_output_style: bool,
    pub show_session_start_date: bool,
    pub show_last_response_at: bool,
    pub show_compactions: bool,
    pub show_agent_count: bool,
    pub show_workflow_count: bool,
    pub merge_groups: Vec<Vec<HudElement>>,
    pub right_align: Vec<HudElement>,
    pub context_warning_threshold: f64,
    pub context_critical_threshold: f64,
    pub usage_threshold: f64,
    pub usage_caution_threshold: f64,
    pub usage_warning_threshold: f64,
    pub usage_critical_threshold: f64,
    pub seven_day_threshold: f64,
    pub environment_threshold: usize,
    pub external_usage_path: String,
    pub external_usage_write_path: String,
    pub external_usage_freshness_ms: u64,
    pub model_format: ModelFormatMode,
    pub model_override: String,
    pub model_source: ModelSourceMode,
    pub show_provider: bool,
    pub provider_name: String,
    pub custom_line: String,
    pub custom_line_position: CustomLinePosition,
    pub time_format: TimeFormatMode,
    pub hour_cycle: HourCycleMode,
    pub show_clock_seconds: bool,
    pub show_advisor: bool,
    pub advisor_override: String,
    pub auto_compact_window: Option<u64>,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            show_model: true,
            show_project: true,
            show_launch_dir: false,
            show_added_dirs: true,
            added_dirs_layout: AddedDirsLayout::Inline,
            show_context_bar: true,
            context_value: ContextValueMode::Percent,
            show_config_counts: false,
            show_cost: false,
            estimate_cost: false,
            cost_rates: Vec::new(),
            show_routed_cost: false,
            show_daily_cost: false,
            show_weekly_cost: false,
            weekly_cost_period: WeeklyCostPeriod::Quota,
            show_duration: false,
            show_speed: false,
            show_token_breakdown: true,
            show_usage: true,
            usage_value: UsageValueMode::Percent,
            usage_bar_enabled: true,
            show_reset_label: true,
            usage_compact: false,
            show_model_scoped_usage: true,
            usage_pace: false,
            show_tools: false,
            show_skills: false,
            show_mcp: false,
            tool_name_max_length: 0,
            tools_max_visible: 4,
            skills_max_visible: 4,
            show_agents: false,
            show_todos: false,
            show_session_name: false,
            show_auth: false,
            show_auth_user: false,
            auth_user_full_email: false,
            auth_user_length: 8,
            show_claude_code_version: false,
            show_effort_level: false,
            effort_format: EffortFormatMode::Full,
            show_agent_effort: false,
            show_memory_usage: false,
            show_prompt_cache: false,
            prompt_cache_format: PromptCacheFormat::Absolute,
            show_cache_hit_rate: false,
            show_session_tokens: false,
            show_last_turn_tokens: false,
            show_output_style: false,
            show_session_start_date: false,
            show_last_response_at: false,
            show_compactions: false,
            show_agent_count: false,
            show_workflow_count: false,
            merge_groups: vec![vec![HudElement::Context, HudElement::Usage]],
            right_align: Vec::new(),
            context_warning_threshold: 70.0,
            context_critical_threshold: 85.0,
            usage_threshold: 0.0,
            usage_caution_threshold: 0.0,
            usage_warning_threshold: 75.0,
            usage_critical_threshold: 90.0,
            seven_day_threshold: 80.0,
            environment_threshold: 0,
            external_usage_path: String::new(),
            external_usage_write_path: String::new(),
            external_usage_freshness_ms: 300_000,
            model_format: ModelFormatMode::Full,
            model_override: String::new(),
            model_source: ModelSourceMode::Stdin,
            show_provider: false,
            provider_name: String::new(),
            custom_line: String::new(),
            custom_line_position: CustomLinePosition::Last,
            time_format: TimeFormatMode::Relative,
            hour_cycle: HourCycleMode::Auto,
            show_clock_seconds: false,
            show_advisor: false,
            advisor_override: String::new(),
            auto_compact_window: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HudColorOverrides {
    pub context: HudColorValue,
    pub usage: HudColorValue,
    pub warning: HudColorValue,
    pub usage_warning: HudColorValue,
    pub usage_caution: HudColorValue,
    pub critical: HudColorValue,
    pub model: HudColorValue,
    pub project: HudColorValue,
    pub git: HudColorValue,
    pub git_branch: HudColorValue,
    pub label: HudColorValue,
    pub custom: HudColorValue,
    pub bar_filled: String,
    pub bar_empty: String,
}

impl Default for HudColorOverrides {
    fn default() -> Self {
        Self {
            context: HudColorValue::Named(HudColorName::Green),
            usage: HudColorValue::Named(HudColorName::BrightBlue),
            warning: HudColorValue::Named(HudColorName::Yellow),
            usage_warning: HudColorValue::Named(HudColorName::BrightMagenta),
            usage_caution: HudColorValue::Named(HudColorName::Yellow),
            critical: HudColorValue::Named(HudColorName::Red),
            model: HudColorValue::Named(HudColorName::Cyan),
            project: HudColorValue::Named(HudColorName::Yellow),
            git: HudColorValue::Named(HudColorName::Magenta),
            git_branch: HudColorValue::Named(HudColorName::Cyan),
            label: HudColorValue::Named(HudColorName::Dim),
            custom: HudColorValue::Ansi256(208),
            bar_filled: "█".to_owned(),
            bar_empty: "░".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HudConfig {
    pub language: Language,
    pub line_layout: LineLayout,
    pub show_separators: bool,
    pub path_levels: PathLevels,
    pub max_width: Option<usize>,
    pub force_max_width: bool,
    pub element_order: Vec<HudElement>,
    pub project_line_order: Vec<FirstLineSegment>,
    pub git_status: GitStatusConfig,
    pub jj_status: JjStatusConfig,
    pub display: DisplayConfig,
    pub colors: HudColorOverrides,
}

pub fn default_element_order() -> Vec<HudElement> {
    vec![
        HudElement::Project,
        HudElement::AddedDirs,
        HudElement::Context,
        HudElement::Usage,
        HudElement::PromptCache,
        HudElement::CacheHitRate,
        HudElement::Memory,
        HudElement::Environment,
        HudElement::Tools,
        HudElement::Skills,
        HudElement::Mcp,
        HudElement::Agents,
        HudElement::Todos,
        HudElement::SessionTokens,
        HudElement::SessionTime,
    ]
}

impl Default for HudConfig {
    fn default() -> Self {
        Self {
            language: Language::En,
            line_layout: LineLayout::Expanded,
            show_separators: false,
            path_levels: PathLevels::Count(1),
            max_width: None,
            force_max_width: false,
            element_order: default_element_order(),
            project_line_order: Vec::new(),
            git_status: GitStatusConfig::default(),
            jj_status: JjStatusConfig::default(),
            display: DisplayConfig::default(),
            colors: HudColorOverrides::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: HudConfig,
    pub user_raw: Map<String, Value>,
    pub project_raw: Map<String, Value>,
    pub problems: Vec<String>,
}

/// Load and validate global (`agy-hud.json`) plus optional per-project override config.
pub fn load_config_files(global_path: Option<&Path>, project_path: Option<&Path>) -> LoadedConfig {
    let mut problems = Vec::new();
    let user_raw = global_path
        .and_then(|p| read_json_object(p, &mut problems))
        .unwrap_or_default();
    let project_raw = project_path
        .and_then(|p| read_json_object(p, &mut problems))
        .unwrap_or_default();

    let mut merged = Map::new();
    deep_merge_maps(&mut merged, &user_raw);
    deep_merge_maps(&mut merged, &project_raw);

    let config = apply_validated_overrides(HudConfig::default(), &merged, &mut problems);
    LoadedConfig {
        config,
        user_raw,
        project_raw,
        problems,
    }
}

fn read_json_object(path: &Path, problems: &mut Vec<String>) -> Option<Map<String, Value>> {
    if !path.exists() {
        return None;
    }
    let content = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            problems.push(format!("cannot read {}: {err}", path.display()));
            return None;
        }
    };
    match serde_json::from_str::<Value>(&content) {
        Ok(Value::Object(map)) => Some(map),
        Ok(_) => {
            problems.push(format!("{} must contain a JSON object", path.display()));
            None
        }
        Err(err) => {
            problems.push(format!("invalid JSON in {}: {err}", path.display()));
            None
        }
    }
}

pub fn deep_merge_maps(target: &mut Map<String, Value>, patch: &Map<String, Value>) {
    for (k, v) in patch {
        match (target.get_mut(k), v) {
            (Some(Value::Object(dst)), Value::Object(src)) => deep_merge_maps(dst, src),
            _ => {
                target.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Apply validated key-by-key overrides onto `base`, recording any invalid key/value in `problems`
/// while preserving valid sibling settings.
pub fn apply_validated_overrides(
    base: HudConfig,
    overrides: &Map<String, Value>,
    problems: &mut Vec<String>,
) -> HudConfig {
    let Ok(Value::Object(mut current)) = serde_json::to_value(&base) else {
        return base;
    };
    let mut raw_flat = Vec::new();
    flatten_object("", overrides, &mut raw_flat);
    let flat = normalize_legacy_keys(raw_flat);

    for (key, value) in flat {
        if let Some(err) = check_value(&key, &value) {
            problems.push(err);
            continue;
        }
        set_dotted_path(&mut current, &key, sanitize_config_value(&key, value));
    }

    match serde_json::from_value::<HudConfig>(Value::Object(current)) {
        Ok(cfg) => cfg,
        Err(err) => {
            problems.push(format!("failed to materialize config: {err}"));
            base
        }
    }
}

fn flatten_object(prefix: &str, map: &Map<String, Value>, out: &mut Vec<(String, Value)>) {
    for (k, v) in map {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        if let Value::Object(inner) = v {
            if inner.is_empty() {
                if !matches!(
                    path.as_str(),
                    "gitStatus" | "jjStatus" | "display" | "colors"
                ) {
                    out.push((path, v.clone()));
                }
            } else {
                flatten_object(&path, inner, out);
            }
        } else {
            out.push((path, v.clone()));
        }
    }
}

fn normalize_legacy_keys(flat: Vec<(String, Value)>) -> Vec<(String, Value)> {
    let explicit: HashSet<String> = flat.iter().map(|(k, _)| k.clone()).collect();
    let mut out = Vec::with_capacity(flat.len());

    for (key, value) in flat {
        match key.as_str() {
            "preset" | "theme" | "display.barStyle" | "display.agentsMaxVisible" => continue,
            "layout" => push_if_absent(&mut out, &explicit, "lineLayout", value),
            "display.showEffort" => {
                push_if_absent(&mut out, &explicit, "display.showEffortLevel", value);
            }
            "display.showGit" => push_if_absent(&mut out, &explicit, "gitStatus.enabled", value),
            "display.showGitAheadBehind" => {
                push_if_absent(&mut out, &explicit, "gitStatus.showAheadBehind", value);
            }
            "display.showSessionTitle" => {
                push_if_absent(&mut out, &explicit, "display.showSessionName", value);
            }
            "display.showContextTokens" => {
                if value == Value::Bool(true) {
                    push_if_absent(
                        &mut out,
                        &explicit,
                        "display.contextValue",
                        Value::String("both".to_owned()),
                    );
                }
            }
            "display.showCacheHit" => {
                push_if_absent(&mut out, &explicit, "display.showCacheHitRate", value);
            }
            "display.showQuota" => push_if_absent(&mut out, &explicit, "display.showUsage", value),
            "display.showQuotaBar" => {
                push_if_absent(&mut out, &explicit, "display.usageBarEnabled", value);
            }
            "display.showQuotaReset" => {
                push_if_absent(&mut out, &explicit, "display.showResetLabel", value);
            }
            "display.showStatusBadges" => {
                push_if_absent(&mut out, &explicit, "display.showOutputStyle", value);
            }
            "display.quotaValueMode" => {
                push_if_absent(&mut out, &explicit, "display.usageValue", value);
            }
            "display.quotaWarningThreshold" => {
                let converted = invert_remaining_pct(&value).unwrap_or(value);
                push_if_absent(
                    &mut out,
                    &explicit,
                    "display.usageWarningThreshold",
                    converted,
                );
            }
            "display.quotaCriticalThreshold" => {
                let converted = invert_remaining_pct(&value).unwrap_or(value);
                push_if_absent(
                    &mut out,
                    &explicit,
                    "display.usageCriticalThreshold",
                    converted,
                );
            }
            _ => out.push((key, value)),
        }
    }
    out
}

fn push_if_absent(
    out: &mut Vec<(String, Value)>,
    explicit: &HashSet<String>,
    canonical: &str,
    value: Value,
) {
    if !explicit.contains(canonical) {
        out.push((canonical.to_owned(), value));
    }
}

fn invert_remaining_pct(val: &Value) -> Option<Value> {
    let n = val
        .as_f64()
        .filter(|f| f.is_finite() && (0.0..=100.0).contains(f))?;
    serde_json::Number::from_f64((100.0 - n).clamp(0.0, 100.0)).map(Value::Number)
}

pub fn set_dotted_path(root: &mut Map<String, Value>, dotted: &str, value: Value) {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.is_empty() {
        return;
    }
    let mut cursor = root;
    for part in &parts[..parts.len() - 1] {
        let entry = cursor
            .entry((*part).to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let Some(next) = entry.as_object_mut() else {
            return;
        };
        cursor = next;
    }
    if let Some(last) = parts.last() {
        cursor.insert((*last).to_owned(), value);
    }
}

pub fn get_dotted_path<'a>(root: &'a Value, dotted: &str) -> Option<&'a Value> {
    let mut cursor = root;
    for part in dotted.split('.') {
        cursor = cursor.as_object()?.get(part)?;
    }
    Some(cursor)
}

fn sanitize_config_value(key: &str, value: Value) -> Value {
    match (key, value) {
        (
            "display.customLine"
            | "display.modelOverride"
            | "display.providerName"
            | "display.advisorOverride",
            Value::String(s),
        ) => Value::String(sanitize_display_text(&s)),
        (k, v) => {
            let _ = k;
            v
        }
    }
}

/// Validate a single dotted config key and its JSON value. Returns `Some(problem)` when invalid.
pub fn check_value(key: &str, value: &Value) -> Option<String> {
    match key {
        "language" => {
            let ok = value.as_str().and_then(Language::parse_str).is_some();
            (!ok).then(|| {
                format!(
                    "{key}: expected one of \"en\", \"zh\", \"zh-Hans\", \"zh-Hant\", \"zh-TW\", \"pt-BR\""
                )
            })
        }
        "lineLayout" => check_enum(key, value, &["compact", "expanded"]),
        "pathLevels" => {
            let ok = matches!(
                value,
                Value::String(s) if s == "full"
            ) || value.as_u64().is_some_and(|n| matches!(n, 1..=3));
            (!ok).then(|| format!("{key}: expected 1, 2, 3, or \"full\""))
        }
        "maxWidth" => {
            let ok = value.is_null() || value.as_u64().is_some_and(|n| (1..=2000).contains(&n));
            (!ok).then(|| format!("{key}: expected a positive integer or null"))
        }
        "elementOrder" | "display.rightAlign" => {
            let Some(arr) = value.as_array() else {
                return Some(format!("{key}: expected an array of HUD element names"));
            };
            for item in arr {
                if serde_json::from_value::<HudElement>(item.clone()).is_err() {
                    return Some(format!("{key}: unknown element {item}"));
                }
            }
            None
        }
        "projectLineOrder" => {
            let Some(arr) = value.as_array() else {
                return Some(format!(
                    "{key}: expected an array of first-line segment names"
                ));
            };
            for item in arr {
                if serde_json::from_value::<FirstLineSegment>(item.clone()).is_err() {
                    return Some(format!("{key}: unknown segment {item}"));
                }
            }
            None
        }
        "display.mergeGroups" => {
            let Some(groups) = value.as_array() else {
                return Some(format!("{key}: expected an array of element groups"));
            };
            let mut seen = HashSet::new();
            for grp in groups {
                let Some(items) = grp.as_array() else {
                    return Some(format!("{key}: each group must be an array"));
                };
                if items.len() < 2 {
                    return Some(format!(
                        "{key}: each group must contain at least 2 elements"
                    ));
                }
                for item in items {
                    let Ok(elem) = serde_json::from_value::<HudElement>(item.clone()) else {
                        return Some(format!("{key}: unknown element {item}"));
                    };
                    if !seen.insert(elem) {
                        return Some(format!(
                            "{key}: element {item} appears in more than one group"
                        ));
                    }
                }
            }
            None
        }
        "gitStatus.branchOverflow" => check_enum(key, value, &["truncate", "wrap"]),
        "gitStatus.protectedBranches" => {
            let ok = value
                .as_array()
                .is_some_and(|arr| arr.iter().all(|v| v.is_string()));
            (!ok).then(|| format!("{key}: expected an array of branch name strings"))
        }
        "gitStatus.pushWarningThreshold"
        | "gitStatus.pushCriticalThreshold"
        | "display.toolNameMaxLength"
        | "display.toolsMaxVisible"
        | "display.skillsMaxVisible"
        | "display.authUserLength"
        | "display.environmentThreshold"
        | "display.externalUsageFreshnessMs" => check_non_neg_int(key, value),
        "display.costRates" => check_cost_rates(key, value),
        "display.addedDirsLayout" => check_enum(key, value, &["inline", "line"]),
        "display.contextValue" => {
            check_enum(key, value, &["percent", "tokens", "remaining", "both"])
        }
        "display.weeklyCostPeriod" => check_enum(
            key,
            value,
            &[
                "quota",
                "monday",
                "tuesday",
                "wednesday",
                "thursday",
                "friday",
                "saturday",
                "sunday",
            ],
        ),
        "display.usageValue" => check_enum(key, value, &["percent", "remaining"]),
        "display.effortFormat" => check_enum(key, value, &["full", "symbol", "text"]),
        "display.promptCacheFormat" => check_enum(key, value, &["absolute", "relative"]),
        "display.modelFormat" => check_enum(key, value, &["full", "compact", "short"]),
        "display.modelSource" => check_enum(key, value, &["auto", "stdin", "transcript"]),
        "display.customLinePosition" => check_enum(key, value, &["first", "last"]),
        "display.timeFormat" => check_enum(
            key,
            value,
            &[
                "relative",
                "absolute",
                "both",
                "elapsed",
                "elapsedAndAbsolute",
            ],
        ),
        "display.hourCycle" => check_enum(key, value, &["auto", "h11", "h12", "h23", "h24"]),
        "display.contextWarningThreshold"
        | "display.contextCriticalThreshold"
        | "display.usageThreshold"
        | "display.usageCautionThreshold"
        | "display.usageWarningThreshold"
        | "display.usageCriticalThreshold"
        | "display.sevenDayThreshold" => check_percent(key, value),
        "display.providerName" => check_string_max(key, value, 40),
        "display.modelOverride" | "display.customLine" | "display.advisorOverride" => {
            check_string_max(key, value, 80)
        }
        "display.externalUsagePath" | "display.externalUsageWritePath" => {
            check_string_max(key, value, 1024)
        }
        "display.autoCompactWindow" => {
            let ok = value.is_null() || value.as_u64().is_some_and(|n| n > 0);
            (!ok).then(|| format!("{key}: expected a positive integer or null"))
        }
        "colors.context"
        | "colors.usage"
        | "colors.warning"
        | "colors.usageWarning"
        | "colors.usageCaution"
        | "colors.critical"
        | "colors.model"
        | "colors.project"
        | "colors.git"
        | "colors.gitBranch"
        | "colors.label"
        | "colors.custom" => parse_color_value(value)
            .err()
            .map(|msg| format!("{key}: {msg}")),
        "colors.barFilled" | "colors.barEmpty" => {
            let ok = value.as_str().is_some_and(|s| {
                let clean = sanitize_display_text(s);
                clean.graphemes(true).count() == 1
            });
            (!ok).then(|| format!("{key}: expected a single visible character"))
        }
        _ if is_boolean_key(key) => {
            (!value.is_boolean()).then(|| format!("{key}: expected true or false"))
        }
        _ => Some(format!("unknown config key {key:?}")),
    }
}

fn is_boolean_key(key: &str) -> bool {
    matches!(
        key,
        "showSeparators"
            | "forceMaxWidth"
            | "gitStatus.enabled"
            | "gitStatus.showDirty"
            | "gitStatus.showAheadBehind"
            | "gitStatus.showFileStats"
            | "gitStatus.showWorktree"
            | "jjStatus.enabled"
            | "jjStatus.showDirty"
            | "jjStatus.showConflicts"
            | "display.showModel"
            | "display.showProject"
            | "display.showLaunchDir"
            | "display.showAddedDirs"
            | "display.showContextBar"
            | "display.showConfigCounts"
            | "display.showCost"
            | "display.estimateCost"
            | "display.showRoutedCost"
            | "display.showDailyCost"
            | "display.showWeeklyCost"
            | "display.showDuration"
            | "display.showSpeed"
            | "display.showTokenBreakdown"
            | "display.showUsage"
            | "display.usageBarEnabled"
            | "display.showResetLabel"
            | "display.usageCompact"
            | "display.showModelScopedUsage"
            | "display.usagePace"
            | "display.showTools"
            | "display.showSkills"
            | "display.showMcp"
            | "display.showAgents"
            | "display.showTodos"
            | "display.showSessionName"
            | "display.showAuth"
            | "display.showAuthUser"
            | "display.authUserFullEmail"
            | "display.showClaudeCodeVersion"
            | "display.showEffortLevel"
            | "display.showAgentEffort"
            | "display.showMemoryUsage"
            | "display.showPromptCache"
            | "display.showCacheHitRate"
            | "display.showSessionTokens"
            | "display.showLastTurnTokens"
            | "display.showOutputStyle"
            | "display.showSessionStartDate"
            | "display.showLastResponseAt"
            | "display.showCompactions"
            | "display.showAgentCount"
            | "display.showWorkflowCount"
            | "display.showProvider"
            | "display.showClockSeconds"
            | "display.showAdvisor"
    )
}

fn check_enum(key: &str, value: &Value, allowed: &[&str]) -> Option<String> {
    let ok = value.as_str().is_some_and(|s| allowed.contains(&s));
    (!ok).then(|| format!("{key}: expected one of {}", allowed.join(" | ")))
}

fn check_non_neg_int(key: &str, value: &Value) -> Option<String> {
    (!value.as_u64().is_some()).then(|| format!("{key}: expected a whole number >= 0"))
}

fn check_percent(key: &str, value: &Value) -> Option<String> {
    let ok = value
        .as_f64()
        .is_some_and(|n| n.is_finite() && (0.0..=100.0).contains(&n));
    (!ok).then(|| format!("{key}: expected a number from 0 to 100"))
}

fn check_string_max(key: &str, value: &Value, max_chars: usize) -> Option<String> {
    let Some(s) = value.as_str() else {
        return Some(format!("{key}: expected a string"));
    };
    (s.chars().count() > max_chars)
        .then(|| format!("{key}: text exceeds maximum length of {max_chars} characters"))
}

fn check_cost_rates(key: &str, value: &Value) -> Option<String> {
    let Some(items) = value.as_array() else {
        return Some(format!("{key}: expected an array of model rate objects"));
    };
    let mut seen = HashSet::new();
    for item in items {
        let rate = match CostRate::deserialize(item) {
            Ok(rate) => rate,
            Err(err) => return Some(format!("{key}: invalid rate entry {item}: {err}")),
        };
        let id = normalize_model_id(&rate.model);
        if id.is_empty() || rate.model.chars().count() > 80 {
            return Some(format!("{key}: model name must have 1 to 80 characters"));
        }
        if [
            rate.input,
            rate.cache_read,
            rate.output,
            rate.cache_creation,
        ]
        .iter()
        .any(|price| *price < 0.0)
        {
            return Some(format!("{key}: rates for {:?} must be >= 0", rate.model));
        }
        if !seen.insert(id) {
            return Some(format!(
                "{key}: model {:?} is listed more than once",
                rate.model
            ));
        }
    }
    None
}
