pub mod ansi;
pub mod commands;
pub mod config;
pub mod error;
pub mod i18n;
pub mod metrics;
pub mod probes;
pub mod render;
pub mod sanitize;
pub mod schema;
pub mod stdin;
pub mod transcript;
pub mod types;
pub mod vcs;

use crate::ansi::paint;
use crate::config::{HudColorName, HudColorValue, HudConfig, load_config_files};
use crate::i18n::{Language, MessageKey, t};
use crate::metrics::{record_cost_totals, resolve_auth_info, resolve_output_speed, session_cost};
use crate::probes::{collect_memory_usage, count_configs, detect_terminal_width, run_extra_cmd};
use crate::render::render_hud;
use crate::sanitize::sanitize_display_text;
use crate::stdin::{
    get_usage_from_stdin, is_antigravity_payload, maybe_write_external_usage_snapshot,
    resolve_usage,
};
use crate::transcript::parse_transcript_cached;
use crate::types::{RenderContext, StdinData};
use crate::vcs::collect_vcs_status;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatSnapshot {
    pub updated_at_ms: i64,
    pub version: String,
    pub stdin: StdinData,
    pub rendered_lines: Vec<String>,
}

/// Resolve user home directory from `HOME` or `USERPROFILE`.
#[must_use]
pub fn detect_home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| !p.as_os_str().is_empty())
}

/// Resolve global configuration directory (`$AGY_HUD_CONFIG_DIR` or `~/.gemini/antigravity-cli`).
#[must_use]
pub fn resolve_config_dir(home_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("AGY_HUD_CONFIG_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    home_dir.map(|h| h.join(".gemini").join("antigravity-cli"))
}

/// Resolve persistent data directory (`$AGY_HUD_DATA_DIR` -> `$PLUGIN_DATA` -> `<config_dir>/agy-hud-data`).
#[must_use]
pub fn resolve_data_dir(config_dir: Option<&Path>) -> Option<PathBuf> {
    for var in ["AGY_HUD_DATA_DIR", "PLUGIN_DATA"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
    }
    config_dir.map(|c| c.join("agy-hud-data"))
}

/// Locate optional per-project config override file (`agy-hud.json` -> `.agy-hud.json` -> `claude-hud.json`).
#[must_use]
pub fn find_project_config_path(cwd: Option<&Path>) -> Option<PathBuf> {
    let dir = cwd?;
    for candidate in ["agy-hud.json", ".agy-hud.json", "claude-hud.json"] {
        let path = dir.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Resolve the active session `transcript.jsonl` path, automatically healing Antigravity CLI's
/// `/.gemini/antigravity/brain/` vs `/.gemini/antigravity-cli/brain/` path discrepancy.
#[must_use]
pub fn resolve_transcript_path(
    stdin: &StdinData,
    config_dir: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(raw) = stdin.transcript_path.as_deref().map(str::trim)
        && !raw.is_empty()
    {
        let direct = PathBuf::from(raw);
        if direct.is_file() {
            return Some(direct);
        }
        let norm = raw.replace('\\', "/");
        for (from, to) in [
            (
                "/.gemini/antigravity/brain/",
                "/.gemini/antigravity-cli/brain/",
            ),
            (
                "/.gemini/antigravity/brain/",
                "/.gemini/antigravity-ide/brain/",
            ),
            (
                "/.gemini/antigravity-cli/brain/",
                "/.gemini/antigravity/brain/",
            ),
        ] {
            if norm.contains(from) {
                let candidate = PathBuf::from(norm.replace(from, to));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    let conv_id = stdin
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            stdin
                .session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })?;

    let mut roots = Vec::new();
    if let Some(cfg) = config_dir {
        roots.push(cfg.to_path_buf());
    }
    if let Some(home) = home_dir {
        roots.push(home.join(".gemini").join("antigravity-cli"));
        roots.push(home.join(".gemini").join("antigravity"));
        roots.push(home.join(".gemini").join("antigravity-ide"));
    }

    for root in roots {
        let candidate = root
            .join("brain")
            .join(conv_id)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn read_host_tool_permission(config_dir: Option<&Path>, home_dir: Option<&Path>) -> Option<String> {
    let settings_path = config_dir.map(|c| c.join("settings.json")).or_else(|| {
        home_dir.map(|h| {
            h.join(".gemini")
                .join("antigravity-cli")
                .join("settings.json")
        })
    })?;
    let raw = fs::read_to_string(settings_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let perm = val
        .get("toolPermission")
        .and_then(serde_json::Value::as_str)?;
    let cleaned = sanitize_display_text(perm).trim().to_owned();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Gather all live probes, transcript metrics, VCS status, and cost ledger into an immutable `RenderContext`.
#[must_use]
pub fn build_render_context(
    mut stdin: StdinData,
    config: HudConfig,
    data_dir: Option<&Path>,
    home_dir: Option<&Path>,
    extra_cmd: Option<&str>,
    now_ms: i64,
) -> RenderContext {
    let inferred_cfg_dir = data_dir
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| resolve_config_dir(home_dir));

    if stdin.tool_permission.is_none() && is_antigravity_payload(&stdin) {
        stdin.tool_permission = read_host_tool_permission(inferred_cfg_dir.as_deref(), home_dir);
    }

    let cwd_path = stdin
        .cwd
        .as_deref()
        .or_else(|| {
            stdin
                .workspace
                .as_ref()
                .and_then(|w| w.current_dir.as_deref())
        })
        .map(PathBuf::from);

    let cache_dir = data_dir.map(|d| d.join("transcript-cache"));
    let transcript = resolve_transcript_path(&stdin, inferred_cfg_dir.as_deref(), home_dir)
        .map(|tp| {
            parse_transcript_cached(
                &tp,
                config.display.show_agents && config.display.show_agent_effort,
                cache_dir.as_deref(),
            )
        })
        .unwrap_or_default();

    let is_agy = is_antigravity_payload(&stdin);
    let config_counts = if config.display.show_config_counts {
        count_configs(cwd_path.as_deref(), home_dir, is_agy)
    } else {
        Default::default()
    };

    let raw_usage = get_usage_from_stdin(&stdin, now_ms);
    let usage_data = resolve_usage(&config, raw_usage, now_ms);

    let seven_day_reset = usage_data.as_ref().and_then(|u| u.seven_day_reset_at_ms);
    let cost_totals = if config.display.show_daily_cost || config.display.show_weekly_cost {
        data_dir.and_then(|dd| {
            record_cost_totals(
                &stdin,
                session_cost(&stdin, &transcript, &config.display),
                seven_day_reset,
                config.display.weekly_cost_period,
                dd,
                now_ms,
            )
        })
    } else {
        None
    };

    let output_speed = if config.display.show_speed {
        match data_dir {
            Some(dd) => resolve_output_speed(&stdin, &transcript, dd),
            None => transcript.derived_output_speed,
        }
    } else {
        None
    };

    let git_status = collect_vcs_status(&config, &stdin);
    let memory_usage = if config.display.show_memory_usage {
        collect_memory_usage()
    } else {
        None
    };
    let extra_label = run_extra_cmd(extra_cmd, cwd_path.as_deref());
    let auth_info = if config.display.show_auth || config.display.show_auth_user {
        resolve_auth_info(&stdin, home_dir)
    } else {
        None
    };

    RenderContext {
        stdin,
        transcript,
        config_counts,
        cost_totals,
        output_speed,
        git_status,
        usage_data,
        memory_usage,
        config,
        extra_label,
        auth_info,
    }
}

/// Format non-fatal configuration validation warnings into a single diagnostic footer line.
#[must_use]
pub fn format_problem_line(problems: &[String]) -> Option<String> {
    let first = problems.first()?;
    let clean = sanitize_display_text(first);
    let extra = if problems.len() > 1 {
        format!(" (+{} more — run agy-hud doctor)", problems.len() - 1)
    } else {
        " (run agy-hud doctor)".to_owned()
    };
    let yellow = HudColorValue::Named(HudColorName::Yellow);
    Some(paint(
        &yellow,
        &format!("⚠ [agy-hud] config: {clean}{extra}"),
    ))
}

/// Render first-run / empty-TTY initialization banner lines.
#[must_use]
pub fn render_init_lines(lang: Language) -> Vec<String> {
    let cyan = HudColorValue::Named(HudColorName::Cyan);
    let dim = HudColorValue::Named(HudColorName::Dim);
    vec![
        paint(&cyan, t(lang, MessageKey::InitInitializing)),
        paint(&dim, t(lang, MessageKey::InitMacosNote)),
    ]
}

/// Atomically persist the latest successful render snapshot to `<data_dir>/heartbeat.json`.
pub fn write_heartbeat(data_dir: &Path, stdin: &StdinData, rendered_lines: &[String], now_ms: i64) {
    if fs::create_dir_all(data_dir).is_err() {
        return;
    }
    let payload = HeartbeatSnapshot {
        updated_at_ms: now_ms,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        stdin: stdin.clone(),
        rendered_lines: rendered_lines.to_vec(),
    };
    let Ok(serialized) = serde_json::to_string_pretty(&payload) else {
        return;
    };
    let target = data_dir.join("heartbeat.json");
    let tmp = data_dir.join(format!(".heartbeat.json.{}.tmp", std::process::id()));
    if fs::write(&tmp, serialized).is_ok() {
        let _ = fs::rename(&tmp, &target);
    }
}

/// Read the last saved `HeartbeatSnapshot` from `<data_dir>/heartbeat.json`.
#[must_use]
pub fn read_heartbeat(data_dir: &Path) -> Option<HeartbeatSnapshot> {
    let raw = fs::read_to_string(data_dir.join("heartbeat.json")).ok()?;
    serde_json::from_str::<HeartbeatSnapshot>(&raw).ok()
}

/// Execute the complete statusline stdin -> render -> stdout text pipeline, never panicking
/// and gracefully degrading on empty or malformed JSON.
#[must_use]
pub fn execute_statusline_input(raw_stdin: &str, extra_cmd: Option<&str>) -> Vec<String> {
    let home = detect_home_dir();
    let cfg_dir = resolve_config_dir(home.as_deref());
    let data_dir = resolve_data_dir(cfg_dir.as_deref());
    let global_cfg_path = cfg_dir.as_deref().map(|d| d.join("agy-hud.json"));

    let trimmed = raw_stdin.trim();
    if trimmed.is_empty() {
        let loaded = load_config_files(global_cfg_path.as_deref(), None);
        let mut lines = render_init_lines(loaded.config.language);
        if let Some(prob) = format_problem_line(&loaded.problems) {
            lines.push(prob);
        }
        return lines;
    }

    let stdin_data = match serde_json::from_str::<StdinData>(trimmed) {
        Ok(d) => d,
        Err(err) => {
            let yellow = HudColorValue::Named(HudColorName::Yellow);
            let msg = sanitize_display_text(&err.to_string());
            return vec![paint(
                &yellow,
                &format!("⚠ [agy-hud] invalid stdin JSON ({msg})"),
            )];
        }
    };

    let cwd_path = stdin_data
        .cwd
        .as_deref()
        .or_else(|| {
            stdin_data
                .workspace
                .as_ref()
                .and_then(|w| w.current_dir.as_deref())
        })
        .map(PathBuf::from);
    let project_cfg_path = find_project_config_path(cwd_path.as_deref());
    let loaded = load_config_files(global_cfg_path.as_deref(), project_cfg_path.as_deref());

    let now_ms = Utc::now().timestamp_millis();
    let detected_width = detect_terminal_width(&stdin_data);
    let ctx = build_render_context(
        stdin_data.clone(),
        loaded.config,
        data_dir.as_deref(),
        home.as_deref(),
        extra_cmd,
        now_ms,
    );
    // Only live status-line invocations may publish usage. Preview also builds a context.
    maybe_write_external_usage_snapshot(&ctx.config, ctx.usage_data.as_ref(), now_ms);
    let mut lines = render_hud(&ctx, detected_width, now_ms);
    if let Some(prob) = format_problem_line(&loaded.problems) {
        lines.push(prob);
    }

    if let Some(dd) = data_dir.as_deref() {
        write_heartbeat(dd, &stdin_data, &lines, now_ms);
    }
    lines
}
