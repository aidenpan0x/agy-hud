use crate::config::{EffortFormatMode, HudConfig, ModelFormatMode, ModelSourceMode};
use crate::sanitize::{display_label, sanitize_display_text};
use crate::types::{
    AgyQuotaBucket, ExternalUsageSnapshot, ExternalWindow, ScopedUsageWindow, StdinData,
    TranscriptData, UsageData,
};
use chrono::DateTime;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUsage {
    pub percent: u8,
    pub tokens: u64,
    pub size: u64,
    pub other_window: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffortInfo {
    pub level: String,
    pub symbol: &'static str,
}

fn clamp_percent(value: f64) -> u8 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    if value >= 100.0 {
        return 100;
    }
    value.round() as u8
}

pub fn get_total_live_tokens(stdin: &StdinData) -> u64 {
    let Some(usage) = stdin
        .context_window
        .as_ref()
        .and_then(|w| w.current_usage.as_ref())
    else {
        return 0;
    };
    usage
        .input_tokens
        .unwrap_or(0)
        .saturating_add(usage.cache_creation_input_tokens.unwrap_or(0))
        .saturating_add(usage.cache_read_input_tokens.unwrap_or(0))
}

/// Compute context window utilization from `stdin`, respecting `autoCompactWindow` and
/// falling back to transcript token counts when live usage has not been populated yet.
pub fn get_context_usage(
    stdin: &StdinData,
    auto_compact_window: Option<u64>,
    transcript_tokens: Option<u64>,
) -> ContextUsage {
    let live = get_total_live_tokens(stdin);
    let tokens = if live > 0 {
        live
    } else {
        transcript_tokens
            .or_else(|| {
                let window = stdin.context_window.as_ref()?;
                if is_antigravity_payload(stdin) && window.total_output_tokens == Some(0) {
                    window.total_input_tokens
                } else {
                    None
                }
            })
            .unwrap_or(0)
    };

    if let Some(compact_win) = auto_compact_window
        && compact_win > 0
    {
        let pct = clamp_percent((tokens as f64 / compact_win as f64) * 100.0);
        return ContextUsage {
            percent: pct,
            tokens,
            size: compact_win,
            other_window: false,
        };
    }

    let size = stdin
        .context_window
        .as_ref()
        .and_then(|w| w.context_window_size)
        .unwrap_or(0);
    let native = stdin
        .context_window
        .as_ref()
        .and_then(|w| w.used_percentage);

    if let Some(nat) = native
        && nat.is_finite()
        && nat > 0.0
    {
        let other_window = live > 0
            && size > 0
            && nat >= 5.0
            && ((live as f64 * 100.0) / nat) < (size as f64 * 0.8);
        return ContextUsage {
            percent: clamp_percent(nat),
            tokens,
            size,
            other_window,
        };
    }

    let percent = if size > 0 {
        clamp_percent((tokens as f64 / size as f64) * 100.0)
    } else {
        0
    };
    ContextUsage {
        percent,
        tokens,
        size,
        other_window: false,
    }
}

pub fn is_context_unreported(stdin: &StdinData) -> bool {
    let has_native_pct = stdin
        .context_window
        .as_ref()
        .and_then(|w| w.used_percentage)
        .is_some_and(|n| n.is_finite() && n >= 0.0);
    !has_native_pct && get_total_live_tokens(stdin) == 0
}

pub fn get_model_name(stdin: &StdinData) -> String {
    if let Some(m) = &stdin.model {
        if let Some(dn) = m.display_name.as_deref().map(str::trim)
            && !dn.is_empty()
        {
            return dn.to_owned();
        }
        if let Some(id) = m.id.as_deref().map(str::trim)
            && !id.is_empty()
        {
            return id.to_owned();
        }
    }
    "Unknown".to_owned()
}

fn is_primary_vendor_model(model: &str) -> bool {
    let lower = model.to_lowercase();
    lower.starts_with("gemini") || lower.starts_with("claude-") || lower.starts_with("anthropic.")
}

pub fn resolve_model_name(
    stdin: &StdinData,
    transcript: Option<&TranscriptData>,
    source: ModelSourceMode,
) -> String {
    let stdin_model = get_model_name(stdin);
    let served = transcript
        .and_then(|t| t.last_assistant_model.as_deref())
        .map(|s| display_label(Some(s), 80, ""))
        .filter(|s| !s.is_empty());

    let Some(served_model) = served else {
        return stdin_model;
    };

    match source {
        ModelSourceMode::Stdin => stdin_model,
        ModelSourceMode::Transcript => served_model,
        ModelSourceMode::Auto => {
            if is_primary_vendor_model(&served_model) {
                stdin_model
            } else {
                served_model
            }
        }
    }
}

pub fn strip_context_suffix(name: &str) -> String {
    // Strip trailing "(1M context)" style suffix case-insensitively without regex.
    if let Some(open) = name.rfind('(')
        && name.ends_with(')')
    {
        let inner = &name[open + 1..name.len() - 1];
        if inner.to_ascii_lowercase().contains("context") {
            return name[..open].trim().to_owned();
        }
    }
    name.trim().to_owned()
}

/// Remove a trailing ` (<effort>)` suffix from `Gemini 4 Carbon (High)` when `showEffortLevel`
/// is active so the effort badge is not duplicated as `[Gemini 4 Carbon (High) ◑ high]`.
pub fn strip_redundant_effort_suffix(name: &str, effort_level: Option<&str>) -> String {
    let Some(level) = effort_level else {
        return name.to_owned();
    };
    if let Some(open) = name.rfind('(')
        && name.ends_with(')')
    {
        let inner = name[open + 1..name.len() - 1].trim();
        if inner.eq_ignore_ascii_case(level) {
            return name[..open].trim_end().to_owned();
        }
    }
    name.to_owned()
}

pub fn format_model_name(name: &str, format: ModelFormatMode, override_name: &str) -> String {
    if !override_name.trim().is_empty() {
        return override_name.trim().to_owned();
    }
    match format {
        ModelFormatMode::Full => name.to_owned(),
        ModelFormatMode::Compact => strip_context_suffix(name),
        ModelFormatMode::Short => {
            let compact = strip_context_suffix(name);
            if let Some(rest) = compact
                .strip_prefix("Claude ")
                .or_else(|| compact.strip_prefix("claude "))
            {
                rest.trim().to_owned()
            } else {
                compact
            }
        }
    }
}

pub fn effort_symbol(level: &str) -> &'static str {
    match level {
        "low" => "○",
        "medium" => "◔",
        "high" => "◑",
        "xhigh" | "extra" => "◕",
        "max" => "●",
        _ => "",
    }
}

pub fn effort_info(raw: Option<&str>) -> Option<EffortInfo> {
    let cleaned = display_label(raw, 32, "").to_lowercase();
    if cleaned.is_empty() {
        return None;
    }
    let sym = effort_symbol(&cleaned);
    Some(EffortInfo {
        level: cleaned,
        symbol: sym,
    })
}

/// Resolve reasoning effort from either `stdin.effort.level` (Claude Code) or `stdin.model.effort` (`agy`),
/// or fallback to parenthesized model suffix such as `Gemini 4 Carbon (High)`.
pub fn resolve_effort_level(stdin: &StdinData, ultracode_active: bool) -> Option<EffortInfo> {
    let direct = stdin
        .effort
        .as_ref()
        .and_then(|e| e.level.as_deref())
        .or_else(|| stdin.model.as_ref().and_then(|m| m.effort.as_deref()));

    let inferred = if direct.is_none() {
        infer_effort_from_model_name(&get_model_name(stdin))
    } else {
        None
    };

    let mut info = effort_info(direct.or(inferred.as_deref()))?;
    if ultracode_active {
        info.level = format!("ultracode({})", info.level);
    }
    Some(info)
}

fn infer_effort_from_model_name(name: &str) -> Option<String> {
    if let Some(open) = name.rfind('(')
        && name.ends_with(')')
    {
        let inner = name[open + 1..name.len() - 1].trim().to_lowercase();
        if matches!(
            inner.as_str(),
            "low" | "medium" | "high" | "xhigh" | "extra" | "max"
        ) {
            return Some(if inner == "extra" {
                "xhigh".to_owned()
            } else {
                inner
            });
        }
    }
    None
}

pub fn format_effort(info: &EffortInfo, mode: EffortFormatMode) -> String {
    if mode == EffortFormatMode::Symbol
        && !info.symbol.is_empty()
        && !info.level.starts_with("ultracode(")
    {
        return info.symbol.to_owned();
    }
    if mode == EffortFormatMode::Text || info.symbol.is_empty() {
        return info.level.clone();
    }
    format!("{} {}", info.symbol, info.level)
}

pub fn is_routed_cloud_model(stdin: &StdinData) -> bool {
    let id = stdin
        .model
        .as_ref()
        .and_then(|m| m.id.as_deref())
        .unwrap_or("");
    let lower = id.to_lowercase();
    lower.contains("anthropic.claude-")
        || id.contains('@')
        || std::env::var("CLAUDE_CODE_USE_BEDROCK").as_deref() == Ok("1")
        || std::env::var("CLAUDE_CODE_USE_VERTEX").as_deref() == Ok("1")
}

pub fn get_provider_label(stdin: &StdinData) -> Option<&'static str> {
    if std::env::var("CLAUDE_CODE_USE_BEDROCK").as_deref() == Ok("1") {
        return Some("Bedrock");
    }
    if std::env::var("CLAUDE_CODE_USE_VERTEX").as_deref() == Ok("1") {
        return Some("Vertex");
    }
    if let Ok(base_url) =
        std::env::var("ANTHROPIC_BASE_URL").or_else(|_| std::env::var("ANTHROPIC_API_BASE_URL"))
    {
        let trimmed = base_url.trim().trim_end_matches('/');
        if trimmed == "https://api.minimax.io/anthropic"
            || trimmed == "https://api.minimaxi.com/anthropic"
        {
            return Some("MiniMax");
        }
    }
    let id_lower = stdin
        .model
        .as_ref()
        .and_then(|m| m.id.as_deref())
        .unwrap_or("")
        .to_lowercase();
    if matches!(id_lower.as_str(), "opusplan" | "sonnetplan" | "haikuplan") {
        return Some("Enterprise");
    }
    None
}

pub fn is_antigravity_payload(stdin: &StdinData) -> bool {
    if stdin
        .product
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case("antigravity"))
    {
        return true;
    }
    stdin.quota.is_some()
        || stdin.conversation_id.is_some()
        || stdin.conversation_title.is_some()
        || stdin.agent_state.is_some()
        || stdin.cycle_mode.is_some()
        || stdin.plan_tier.is_some()
        || stdin
            .model
            .as_ref()
            .and_then(|m| m.display_name.as_deref())
            .is_some_and(|n| n.to_lowercase().contains("gemini"))
}

pub fn stdin_text(value: Option<&str>, max_len: usize) -> Option<String> {
    let s = display_label(value, max_len, "");
    (!s.is_empty()).then_some(s)
}

fn parse_bucket_used_pct(bucket: &AgyQuotaBucket) -> Option<u8> {
    if bucket.disabled == Some(true) {
        return None;
    }
    let rem = bucket.remaining_fraction?;
    if !rem.is_finite() {
        return None;
    }
    Some(clamp_percent((1.0 - rem.clamp(0.0, 1.0)) * 100.0))
}

fn parse_bucket_reset_ms(bucket: &AgyQuotaBucket, now_ms: i64) -> Option<i64> {
    if let Some(iso) = bucket.reset_time.as_deref()
        && let Ok(dt) = DateTime::parse_from_rfc3339(iso.trim())
    {
        return Some(dt.timestamp_millis());
    }
    if let Some(secs) = bucket.reset_in_seconds
        && secs > 0
    {
        return Some(now_ms.saturating_add(secs.saturating_mul(1000)));
    }
    None
}

fn friendly_bucket_label(key: &str) -> String {
    match key {
        "3p-5h" => "3p 5h".to_owned(),
        "3p-weekly" => "3p 7d".to_owned(),
        "gemini-5h" => "Gemini 5h".to_owned(),
        "gemini-weekly" => "Gemini 7d".to_owned(),
        other => sanitize_display_text(other),
    }
}

/// Extract normalized `UsageData` from either Antigravity's `quota` bucket dictionary
/// or Claude Code's `rate_limits` structure.
pub fn get_usage_from_stdin(stdin: &StdinData, now_ms: i64) -> Option<UsageData> {
    if let Some(quota_map) = &stdin.quota
        && !quota_map.is_empty()
    {
        let model_name = get_model_name(stdin).to_lowercase();
        let prefer_3p = !model_name.contains("gemini")
            && !model_name.contains("neon")
            && !model_name.contains("carbon")
            && !model_name.contains("hydrogen")
            && !model_name.contains("orchestrator")
            && model_name != "unknown"
            && (quota_map.contains_key("3p-5h") || quota_map.contains_key("3p-weekly"));

        let (primary_5h_key, primary_7d_key) = if prefer_3p {
            ("3p-5h", "3p-weekly")
        } else if quota_map.contains_key("gemini-5h") || quota_map.contains_key("gemini-weekly") {
            ("gemini-5h", "gemini-weekly")
        } else {
            ("3p-5h", "3p-weekly")
        };

        let mut five_hour = None;
        let mut five_hour_reset_at_ms = None;
        if let Some(b5) = quota_map.get(primary_5h_key)
            && let Some(pct) = parse_bucket_used_pct(b5)
        {
            five_hour = Some(pct);
            five_hour_reset_at_ms = parse_bucket_reset_ms(b5, now_ms);
        }

        let mut seven_day = None;
        let mut seven_day_reset_at_ms = None;
        if let Some(b7) = quota_map.get(primary_7d_key)
            && let Some(pct) = parse_bucket_used_pct(b7)
        {
            seven_day = Some(pct);
            seven_day_reset_at_ms = parse_bucket_reset_ms(b7, now_ms);
        }

        let mut scoped_windows = Vec::new();
        let mut balance_label = None;
        for (key, bucket) in quota_map {
            if key == primary_5h_key || key == primary_7d_key {
                continue;
            }
            if bucket.disabled == Some(true) {
                continue;
            }
            if let Some(pct) = parse_bucket_used_pct(bucket) {
                scoped_windows.push(ScopedUsageWindow {
                    label: friendly_bucket_label(key),
                    percent: Some(pct),
                    reset_at_ms: parse_bucket_reset_ms(bucket, now_ms),
                });
            } else if balance_label.is_none()
                && let Some(amount) = bucket.remaining_amount
                && amount.is_finite()
                && amount >= 0.0
            {
                let formatted_amt = if (amount - amount.round()).abs() < 0.005 {
                    format!("{}", amount.round() as i64)
                } else {
                    format!("{amount:.2}")
                };
                balance_label = Some(format!("Credits: {formatted_amt}"));
            }
        }

        if five_hour.is_some()
            || seven_day.is_some()
            || balance_label.is_some()
            || !scoped_windows.is_empty()
        {
            return Some(UsageData {
                five_hour,
                seven_day,
                five_hour_reset_at_ms,
                seven_day_reset_at_ms,
                balance_label,
                scoped_windows,
            });
        }
    }

    let limits = stdin.rate_limits.as_ref()?;
    let five_hour = limits
        .five_hour
        .as_ref()
        .and_then(|w| w.used_percentage)
        .filter(|v| v.is_finite())
        .map(clamp_percent);
    let seven_day = limits
        .seven_day
        .as_ref()
        .and_then(|w| w.used_percentage)
        .filter(|v| v.is_finite())
        .map(clamp_percent);

    if five_hour.is_none() && seven_day.is_none() {
        return None;
    }

    let parse_epoch_sec = |sec: Option<f64>| -> Option<i64> {
        let s = sec?;
        (s.is_finite() && s > 0.0).then(|| (s * 1000.0).round() as i64)
    };

    Some(UsageData {
        five_hour,
        seven_day,
        five_hour_reset_at_ms: limits
            .five_hour
            .as_ref()
            .and_then(|w| parse_epoch_sec(w.resets_at)),
        seven_day_reset_at_ms: limits
            .seven_day
            .as_ref()
            .and_then(|w| parse_epoch_sec(w.resets_at)),
        balance_label: None,
        scoped_windows: Vec::new(),
    })
}

pub fn expand_user_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok();
    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
        format!("{}/{rest}", home.as_deref()?)
    } else if trimmed == "~" {
        home?
    } else {
        trimmed.to_owned()
    };
    let path = PathBuf::from(expanded);
    path.is_absolute().then_some(path)
}

fn parse_any_timestamp_ms(val: &serde_json::Value) -> Option<i64> {
    match val {
        serde_json::Value::Number(n) => {
            let f = n.as_f64()?;
            if !f.is_finite() || f <= 0.0 {
                return None;
            }
            if f > 1_000_000_000_000.0 {
                Some(f.round() as i64)
            } else {
                Some((f * 1000.0).round() as i64)
            }
        }
        serde_json::Value::String(s) => DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.timestamp_millis()),
        _ => None,
    }
}

/// Merge stdin quota data with optional external usage snapshot JSON when fresh.
pub fn resolve_usage(
    config: &HudConfig,
    stdin_usage: Option<UsageData>,
    now_ms: i64,
) -> Option<UsageData> {
    let ext_snapshot = expand_user_path(&config.display.external_usage_path)
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<ExternalUsageSnapshot>(&s).ok())
        .filter(|snap| {
            let Some(updated) = snap.updated_at.as_ref().and_then(parse_any_timestamp_ms) else {
                return true;
            };
            let max_age =
                i64::try_from(config.display.external_usage_freshness_ms).unwrap_or(300_000);
            now_ms.saturating_sub(updated) <= max_age
        });

    let Some(snap) = ext_snapshot else {
        return stdin_usage;
    };

    let ext_balance = snap
        .balance_label
        .as_deref()
        .and_then(|b| stdin_text(Some(b), 32));
    let ext_scoped: Vec<ScopedUsageWindow> = snap
        .model_scoped
        .unwrap_or_default()
        .into_iter()
        .filter_map(|w| {
            let label = stdin_text(w.display_name.as_deref(), 32)?;
            let pct = w.utilization.filter(|v| v.is_finite()).map(clamp_percent);
            let reset_at_ms = w
                .resets_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s.trim()).ok())
                .map(|dt| dt.timestamp_millis());
            Some(ScopedUsageWindow {
                label,
                percent: pct,
                reset_at_ms,
            })
        })
        .collect();

    if let Some(mut live) = stdin_usage {
        if live.balance_label.is_none() {
            live.balance_label = ext_balance;
        }
        if live.scoped_windows.is_empty() {
            live.scoped_windows = ext_scoped;
        }
        return Some(live);
    }

    let parse_ext_win = |w: Option<&ExternalWindow>| -> (Option<u8>, Option<i64>) {
        let Some(win) = w else {
            return (None, None);
        };
        let pct = win
            .used_percentage
            .filter(|v| v.is_finite())
            .map(clamp_percent);
        let reset = win.resets_at.as_ref().and_then(parse_any_timestamp_ms);
        (pct, reset)
    };

    let (five_hour, five_hour_reset_at_ms) = parse_ext_win(snap.five_hour.as_ref());
    let (seven_day, seven_day_reset_at_ms) = parse_ext_win(snap.seven_day.as_ref());

    if five_hour.is_none() && seven_day.is_none() && ext_balance.is_none() && ext_scoped.is_empty()
    {
        return None;
    }

    Some(UsageData {
        five_hour,
        seven_day,
        five_hour_reset_at_ms,
        seven_day_reset_at_ms,
        balance_label: ext_balance,
        scoped_windows: ext_scoped,
    })
}

/// Export live usage data to `display.externalUsageWritePath` when configured.
pub fn maybe_write_external_usage_snapshot(
    config: &HudConfig,
    usage: Option<&UsageData>,
    now_ms: i64,
) {
    let Some(u) = usage else {
        return;
    };
    let Some(target) = expand_user_path(&config.display.external_usage_write_path) else {
        return;
    };
    if target.extension().and_then(|e| e.to_str()) != Some("json") {
        return;
    }
    let Some(parent) = target.parent() else {
        return;
    };
    if !parent.is_dir() {
        return;
    }

    let snapshot = serde_json::json!({
        "five_hour": u.five_hour.map(|pct| serde_json::json!({
            "used_percentage": pct,
            "resets_at": u.five_hour_reset_at_ms.map(|ms| ms / 1000),
        })),
        "seven_day": u.seven_day.map(|pct| serde_json::json!({
            "used_percentage": pct,
            "resets_at": u.seven_day_reset_at_ms.map(|ms| ms / 1000),
        })),
        "updated_at": now_ms / 1000,
    });

    if let Ok(serialized) = serde_json::to_string_pretty(&snapshot) {
        let tmp = target.with_extension(format!("json.{}.tmp", std::process::id()));
        if fs::write(&tmp, serialized).is_ok() {
            let _ = fs::rename(&tmp, &target);
        }
    }
}
