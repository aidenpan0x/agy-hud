use crate::sanitize::display_label;
use crate::types::{ConfigCounts, MemoryInfo, StdinData};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Collect approximate system RAM usage on macOS (`sysctl` + `vm_stat`) or Linux (`/proc/meminfo`).
pub fn collect_memory_usage() -> Option<MemoryInfo> {
    if cfg!(target_os = "linux")
        && let Ok(meminfo) = fs::read_to_string("/proc/meminfo")
        && let Some((total, free)) = parse_linux_meminfo(&meminfo)
    {
        return build_memory_info(total, free);
    }

    if cfg!(target_os = "macos")
        && let Some(total) = macos_total_mem_bytes()
        && let Some(vm_out) = run_simple_cmd("vm_stat", &[])
        && let Some((page_size, active, wired)) = parse_vm_stat(&vm_out)
    {
        let used = active.saturating_add(wired).saturating_mul(page_size);
        let free = total.saturating_sub(used);
        return build_memory_info(total, free);
    }

    None
}

pub fn build_memory_info(total_bytes: u64, free_bytes: u64) -> Option<MemoryInfo> {
    if total_bytes == 0 {
        return None;
    }
    let clamped_free = free_bytes.min(total_bytes);
    let used_bytes = total_bytes.saturating_sub(clamped_free);
    let pct = ((used_bytes as f64 / total_bytes as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    Some(MemoryInfo {
        total_bytes,
        used_bytes,
        free_bytes: clamped_free,
        used_percent: pct,
    })
}

pub fn parse_linux_meminfo(output: &str) -> Option<(u64, u64)> {
    let mut total_kb: Option<u64> = None;
    let mut avail_kb: Option<u64> = None;
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = first_u64_token(rest);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = first_u64_token(rest);
        }
    }
    Some((
        total_kb?.saturating_mul(1024),
        avail_kb?.saturating_mul(1024),
    ))
}

pub fn parse_vm_stat(output: &str) -> Option<(u64, u64, u64)> {
    let mut page_size: Option<u64> = None;
    let mut active: Option<u64> = None;
    let mut wired: Option<u64> = None;

    for line in output.lines() {
        if page_size.is_none()
            && let Some(idx) = line.find("page size of ")
        {
            page_size = first_u64_token(&line[idx + "page size of ".len()..]);
        } else if let Some(rest) = line.strip_prefix("Pages active:") {
            active = first_u64_token(rest);
        } else if let Some(rest) = line.strip_prefix("Pages wired down:") {
            wired = first_u64_token(rest);
        }
    }
    Some((page_size?, active?, wired?))
}

fn first_u64_token(text: &str) -> Option<u64> {
    let digits: String = text
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (!digits.is_empty())
        .then(|| digits.parse::<u64>().ok())
        .flatten()
}

fn macos_total_mem_bytes() -> Option<u64> {
    let out = run_simple_cmd("sysctl", &["-n", "hw.memsize"])?;
    out.trim().parse::<u64>().ok()
}

/// Execute an external command with a hard wall-clock timeout, draining pipes on background
/// threads so large outputs cannot deadlock and killing the child process on timeout.
pub fn run_command_with_timeout(cmd: &mut Command, timeout: Duration) -> Option<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();

    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = stdout_pipe {
            let _ = p.read_to_end(&mut buf);
        }
        let _ = out_tx.send(buf);
    });
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = stderr_pipe {
            let _ = p.read_to_end(&mut buf);
        }
        let _ = err_tx.send(buf);
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = out_rx
                    .recv_timeout(Duration::from_millis(50))
                    .unwrap_or_default();
                let stderr = err_rx
                    .recv_timeout(Duration::from_millis(50))
                    .unwrap_or_default();
                return Some(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn run_simple_cmd(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    let out = run_command_with_timeout(&mut cmd, Duration::from_millis(800))?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// Format byte quantities identically to `claude-hud/src/memory.ts` (`6.4 GB`, `16 GB`, `512 MB`).
pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_owned();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit_idx = 0usize;
    while value >= 1024.0 && unit_idx + 1 < UNITS.len() {
        value /= 1024.0;
        unit_idx += 1;
    }
    if value >= 10.0 || unit_idx == 0 {
        format!("{:.0} {}", value, UNITS[unit_idx])
    } else {
        format!("{:.1} {}", value, UNITS[unit_idx])
    }
}

/// Count customization files across workspace ancestors and global Antigravity (`~/.gemini/config`)
/// or Claude (`~/.claude`) directories.
pub fn count_configs(cwd: Option<&Path>, home_dir: Option<&Path>, is_agy: bool) -> ConfigCounts {
    let mut agy_md = 0usize;
    let mut claude_md = 0usize;
    let mut rules_count = 0usize;
    let mut mcp_names: HashSet<String> = HashSet::new();
    let mut hooks_count = 0usize;

    if let Some(start) = cwd {
        let ancestors = repo_ancestors(start);
        for dir in &ancestors {
            for name in ["AGENTS.md", "GEMINI.md"] {
                if dir.join(name).is_file() {
                    agy_md += 1;
                }
            }
            if dir.join("CLAUDE.md").is_file() {
                claude_md += 1;
            }
            if dir.join(".claude").join("CLAUDE.md").is_file() {
                claude_md += 1;
            }
            for agent_dir_name in [".agents", ".agent", "_agents", "_agent"] {
                let ad = dir.join(agent_dir_name);
                rules_count += count_md_files(&ad.join("rules"));
                collect_mcp_keys(&ad.join("mcp_config.json"), &mut mcp_names);
                hooks_count += count_hooks_entries(&ad.join("hooks.json"));
            }
            rules_count += count_md_files(&dir.join(".claude").join("rules"));
            collect_mcp_keys(&dir.join(".mcp.json"), &mut mcp_names);
        }
    }

    if let Some(home) = home_dir {
        let gemini_cfg = home.join(".gemini").join("config");
        for name in ["AGENTS.md", "GEMINI.md"] {
            if gemini_cfg.join(name).is_file() {
                agy_md += 1;
            }
        }
        rules_count += count_md_files(&gemini_cfg.join("rules"));
        collect_mcp_keys(&gemini_cfg.join("mcp_config.json"), &mut mcp_names);
        hooks_count += count_hooks_entries(&gemini_cfg.join("hooks.json"));

        // Active global Antigravity plugins (skip plugins disabled via config.json or plugin.json)
        let plugin_overrides = read_plugin_enabled_overrides(&gemini_cfg.join("config.json"));
        if let Ok(entries) = fs::read_dir(gemini_cfg.join("plugins")) {
            for entry in entries.flatten() {
                let p_dir = entry.path();
                if !p_dir.is_dir() {
                    continue;
                }
                let dir_name = p_dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !is_plugin_enabled(&p_dir, dir_name, &plugin_overrides) {
                    continue;
                }
                rules_count += count_md_files(&p_dir.join("rules"));
                collect_mcp_keys(&p_dir.join("mcp_config.json"), &mut mcp_names);
                hooks_count += count_hooks_entries(&p_dir.join("hooks.json"));
            }
        }

        if !is_agy {
            let claude_dir = home.join(".claude");
            if claude_dir.join("CLAUDE.md").is_file() {
                claude_md += 1;
            }
            rules_count += count_md_files(&claude_dir.join("rules"));
            hooks_count += count_hooks_entries(&claude_dir.join("settings.json"));
        }
    }

    let (instruction_md_count, instruction_label) = if is_agy || (agy_md > 0 && claude_md == 0) {
        (agy_md.max(claude_md), "AGENTS.md")
    } else {
        (claude_md, "CLAUDE.md")
    };

    ConfigCounts {
        instruction_md_count,
        instruction_label,
        rules_count,
        mcp_count: mcp_names.len(),
        hooks_count,
    }
}

fn repo_ancestors(start: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut cur = Some(start);
    while let Some(d) = cur {
        dirs.push(d.to_path_buf());
        if d.join(".git").exists() {
            break;
        }
        cur = d.parent();
    }
    dirs
}

fn count_md_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            e.path()
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .count()
}

fn collect_mcp_keys(path: &Path, names: &mut HashSet<String>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    if let Some(servers) = val.get("mcpServers").and_then(Value::as_object) {
        for (k, v) in servers {
            let disabled = v.get("disabled").and_then(Value::as_bool).unwrap_or(false);
            if !disabled {
                names.insert(k.clone());
            }
        }
    }
}

fn read_plugin_enabled_overrides(config_path: &Path) -> std::collections::HashMap<String, bool> {
    let mut out = std::collections::HashMap::new();
    let Ok(raw) = fs::read_to_string(config_path) else {
        return out;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return out;
    };
    if let Some(plugins) = val.get("plugins").and_then(Value::as_object) {
        for (name, entry) in plugins {
            if let Some(enabled) = entry.get("enabled").and_then(Value::as_bool) {
                out.insert(name.clone(), enabled);
            }
        }
    }
    out
}

fn is_plugin_enabled(
    plugin_dir: &Path,
    dir_name: &str,
    overrides: &std::collections::HashMap<String, bool>,
) -> bool {
    if let Some(&explicit) = overrides.get(dir_name) {
        return explicit;
    }
    if let Ok(raw) = fs::read_to_string(plugin_dir.join("plugin.json"))
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
        && val.get("disabled").and_then(Value::as_bool) == Some(true)
    {
        return false;
    }
    true
}

fn count_hooks_entries(path: &Path) -> usize {
    let Ok(raw) = fs::read_to_string(path) else {
        return 0;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return 0;
    };
    // 1. Claude Code format: `{ "hooks": { "PreToolUse": [ ... ] } }`
    if let Some(claude_hooks) = val.get("hooks").and_then(Value::as_object) {
        return claude_hooks.values().map(count_event_array_handlers).sum();
    }
    // 2. Antigravity native format: `{ "<hook-name>": { "enabled": bool, "PreToolUse": [ ... ] } }`
    let Some(top_map) = val.as_object() else {
        return 0;
    };
    let mut total = 0usize;
    for entry in top_map.values() {
        if let Some(arr) = entry.as_array() {
            total += arr.len();
            continue;
        }
        let Some(named_hook) = entry.as_object() else {
            continue;
        };
        if named_hook.get("enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        for event_key in [
            "SessionStart",
            "PreToolUse",
            "PostToolUse",
            "PreInvocation",
            "PostInvocation",
            "Stop",
        ] {
            if let Some(ev_val) = named_hook.get(event_key) {
                total += count_event_array_handlers(ev_val);
            }
        }
    }
    total
}

fn count_event_array_handlers(val: &Value) -> usize {
    let Some(items) = val.as_array() else {
        return 0;
    };
    items
        .iter()
        .map(|item| {
            item.get("hooks")
                .and_then(Value::as_array)
                .map_or(1, Vec::len)
        })
        .sum()
}

/// Run an optional `--extra-cmd` shell command only when explicitly permitted by environment gate.
pub fn run_extra_cmd(extra_cmd: Option<&str>, cwd: Option<&Path>) -> Option<String> {
    let cmd_str = extra_cmd?.trim();
    if cmd_str.is_empty() {
        return None;
    }
    let allowed = std::env::var("AGY_HUD_ALLOW_EXTRA_CMD").as_deref() == Ok("1")
        || std::env::var("CLAUDE_HUD_ALLOW_EXTRA_CMD").as_deref() == Ok("1");
    if !allowed {
        return None;
    }

    let mut command = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd_str]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", cmd_str]);
        c
    };
    if let Some(dir) = cwd.filter(|d| d.is_dir()) {
        command.current_dir(dir);
    }
    let out = run_command_with_timeout(&mut command, Duration::from_millis(1000))?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let first_line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let raw_label = extract_json_label(first_line).unwrap_or_else(|| first_line.to_owned());
    let cleaned = display_label(Some(&raw_label), 64, "...");
    (!cleaned.is_empty()).then_some(cleaned)
}

fn extract_json_label(line: &str) -> Option<String> {
    if !line.starts_with('{') {
        return None;
    }
    let parsed: Value = serde_json::from_str(line).ok()?;
    parsed
        .get("label")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

/// Detect terminal column width from `stdin.terminal_width` or `COLUMNS` environment variable.
pub fn detect_terminal_width(stdin: &StdinData) -> Option<usize> {
    if let Some(w) = stdin.terminal_width
        && w > 0
    {
        return Some(w);
    }
    if let Ok(cols) = std::env::var("COLUMNS")
        && let Ok(parsed) = cols.trim().parse::<usize>()
        && parsed > 0
    {
        return Some(parsed);
    }
    None
}
