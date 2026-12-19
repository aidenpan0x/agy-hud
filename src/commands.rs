use crate::ansi::grapheme_width;
use crate::config::{
    HudConfig, apply_validated_overrides, check_value, deep_merge_maps, load_config_files,
    set_dotted_path,
};
use crate::error::{HudError, HudResult};
use crate::probes::{detect_terminal_width, run_command_with_timeout};
use crate::render::render_hud;
use crate::schema::{find_schema_entry, schema_lines};
use crate::types::{
    AgyQuotaBucket, ContextWindowPayload, CurrentUsagePayload, GitStatus, ModelPayload, StdinData,
    ToolEntry, ToolStatus, VcsKind,
};
use crate::{
    build_render_context, detect_home_dir, find_project_config_path, read_heartbeat,
    resolve_config_dir, resolve_data_dir,
};
use chrono::Utc;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;

/// Check whether `arg` names a management CLI subcommand or help/version flag.
#[must_use]
pub fn is_subcommand(arg: &str) -> bool {
    matches!(
        arg,
        "install"
            | "uninstall"
            | "doctor"
            | "schema"
            | "preview"
            | "set"
            | "report"
            | "help"
            | "--help"
            | "-h"
            | "--version"
            | "-V"
    )
}

/// Dispatch a CLI management subcommand and return lines to print to `stdout`.
pub fn run_subcommand(args: &[String]) -> HudResult<Vec<String>> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Ok(help_lines());
    };
    let rest = &args[1..];
    if matches!(sub, "uninstall" | "doctor") && !rest.is_empty() {
        return Err(HudError::Command(format!(
            "{sub} does not accept arguments"
        )));
    }

    let home = detect_home_dir();
    let cfg_dir = resolve_config_dir(home.as_deref())
        .ok_or_else(|| HudError::Config("cannot determine configuration directory".to_owned()))?;
    let data_dir = resolve_data_dir(Some(&cfg_dir))
        .ok_or_else(|| HudError::Config("cannot determine data directory".to_owned()))?;

    match sub {
        "help" | "--help" | "-h" => Ok(help_lines()),
        "--version" | "-V" => Ok(vec![format!("agy-hud {}", env!("CARGO_PKG_VERSION"))]),
        "schema" => Ok(run_schema(rest)),
        "install" => run_install(rest, &cfg_dir, home.as_deref()),
        "uninstall" => run_uninstall(&cfg_dir, home.as_deref()),
        "set" => run_set(rest, &cfg_dir),
        "doctor" => run_doctor(&cfg_dir, &data_dir, home.as_deref()),
        "preview" => run_preview(rest, &cfg_dir, &data_dir, home.as_deref()),
        "report" => run_report(rest, &cfg_dir, &data_dir),
        other => Err(HudError::Command(format!("unknown subcommand '{other}'"))),
    }
}

fn help_lines() -> Vec<String> {
    vec![
        format!("agy-hud {} — Real-time status line HUD for Antigravity CLI", env!("CARGO_PKG_VERSION")),
        String::new(),
        "USAGE:".to_owned(),
        "  agy-hud [--extra-cmd <cmd>]                  Render status line from stdin JSON".to_owned(),
        "  agy-hud install [--replace] [--padding N] [--stack-with-default] [--migrate-claude-hud]".to_owned(),
        "  agy-hud uninstall                            Restore previous statusLine and remove agy-hud".to_owned(),
        "  agy-hud doctor                               Output JSON health & config diagnostics".to_owned(),
        "  agy-hud schema [keywords...]                 Search configuration keys".to_owned(),
        "  agy-hud preview [--set k=v]... [--width N] [--state <json|file>] [--last]".to_owned(),
        "  agy-hud set <key=value>... | --undo          Validate and persist configuration changes".to_owned(),
        "  agy-hud report [--note <text>] [--expect <rule>]...  Generate privacy-masked debug report".to_owned(),
    ]
}

fn run_schema(words: &[String]) -> Vec<String> {
    let lines = schema_lines(words);
    if lines.is_empty() {
        vec!["No matching configuration keys found.".to_owned()]
    } else {
        lines
    }
}

fn run_install(args: &[String], cfg_dir: &Path, home_dir: Option<&Path>) -> HudResult<Vec<String>> {
    let mut replace = false;
    let mut stack_with_default = false;
    let mut migrate_claude = false;
    let mut padding: Option<u64> = None;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--replace" => replace = true,
            "--stack-with-default" => stack_with_default = true,
            "--migrate-claude-hud" => migrate_claude = true,
            "--padding" => {
                idx += 1;
                let raw_n = args.get(idx).ok_or_else(|| {
                    HudError::Command("--padding requires a non-negative integer".to_owned())
                })?;
                let parsed = raw_n
                    .parse::<u64>()
                    .map_err(|_| HudError::Command(format!("invalid --padding value '{raw_n}'")))?;
                padding = Some(parsed);
            }
            flag => {
                return Err(HudError::Command(format!(
                    "unknown install option '{flag}'"
                )));
            }
        }
        idx += 1;
    }

    fs::create_dir_all(cfg_dir).map_err(|source| HudError::Io {
        path: cfg_dir.to_path_buf(),
        source,
    })?;

    let settings_path = cfg_dir.join("settings.json");
    let mut settings_map = read_optional_json_map(&settings_path)?;

    if let Some(existing_sl) = settings_map.get("statusLine")
        && !is_our_statusline(existing_sl)
    {
        if !replace {
            return Err(HudError::Command(
                "existing third-party statusLine found in settings.json; re-run with --replace to back up and overwrite".to_owned(),
            ));
        }
        let backup_path = cfg_dir.join("agy-hud.backup.json");
        atomic_write_json(&backup_path, existing_sl)?;
    }

    let exe_path = install_binary(cfg_dir)?;
    let exe_str = exe_path.to_string_lossy();
    let command_str = if exe_str.contains(' ') {
        format!("\"{exe_str}\"")
    } else {
        exe_str.into_owned()
    };

    let mut sl_obj = Map::new();
    sl_obj.insert("type".to_owned(), Value::String("command".to_owned()));
    sl_obj.insert("command".to_owned(), Value::String(command_str.clone()));
    sl_obj.insert("enabled".to_owned(), Value::Bool(true));
    if let Some(pad) = padding {
        sl_obj.insert("padding".to_owned(), Value::Number(pad.into()));
    }
    if stack_with_default {
        sl_obj.insert("stack_with_default".to_owned(), Value::Bool(true));
    }

    settings_map.insert("statusLine".to_owned(), Value::Object(sl_obj));
    atomic_write_json(&settings_path, &Value::Object(settings_map))?;

    let mut notes = vec![format!(
        "Installed agy-hud into {} (command: {command_str})",
        settings_path.display()
    )];
    notes.push(link_launcher(&exe_path, home_dir));

    if migrate_claude && let Some(home) = home_dir {
        let claude_cfg = home
            .join(".claude")
            .join("plugins")
            .join("claude-hud")
            .join("config.json");
        if claude_cfg.is_file() {
            let loaded = load_config_files(Some(&claude_cfg), None);
            if !loaded.user_raw.is_empty() {
                let target_cfg = cfg_dir.join("agy-hud.json");
                let mut dst = read_optional_json_map(&target_cfg).unwrap_or_default();
                deep_merge_maps(&mut dst, &loaded.user_raw);
                atomic_write_json(&target_cfg, &Value::Object(dst))?;
                notes.push(format!(
                    "Migrated configuration from {} to {}",
                    claude_cfg.display(),
                    target_cfg.display()
                ));
            }
        }
    }

    Ok(notes)
}

/// Subdirectory of the Antigravity CLI directory that holds the installed binary.
const INSTALL_BIN_DIR: &str = "bin";
/// Home-relative directory the Antigravity CLI installer puts `agy` in and adds to `PATH`.
const LAUNCHER_DIR: [&str; 2] = [".local", "bin"];

fn binary_file_name() -> String {
    format!("agy-hud{}", std::env::consts::EXE_SUFFIX)
}

fn installed_binary_path(cfg_dir: &Path) -> PathBuf {
    let joined = cfg_dir.join(INSTALL_BIN_DIR).join(binary_file_name());
    std::path::absolute(&joined).unwrap_or(joined)
}

fn launcher_path(home_dir: Option<&Path>) -> Option<PathBuf> {
    let dir = LAUNCHER_DIR
        .iter()
        .fold(home_dir?.to_path_buf(), |dir, part| dir.join(part));
    Some(dir.join(binary_file_name()))
}

fn is_our_launcher(link: &Path, installed: &Path) -> bool {
    fs::read_link(link).is_ok_and(|target| target == installed)
}

/// Put a copy of the running binary into the Antigravity CLI directory and return its path.
fn install_binary(cfg_dir: &Path) -> HudResult<PathBuf> {
    let running = std::env::current_exe().map_err(|source| HudError::Io {
        path: PathBuf::from("agy-hud"),
        source,
    })?;
    let target = installed_binary_path(cfg_dir);
    if let (Ok(from), Ok(to)) = (fs::canonicalize(&running), fs::canonicalize(&target))
        && from == to
    {
        return Ok(target);
    }
    if let Some(bin_dir) = target.parent() {
        fs::create_dir_all(bin_dir).map_err(|source| HudError::Io {
            path: bin_dir.to_path_buf(),
            source,
        })?;
    }
    // Stage the copy beside the target and rename it into place: a render that is running
    // the previous binary keeps its file, and the next one starts the complete new copy.
    let staged = target.with_file_name(format!(
        ".{}.{}.tmp",
        binary_file_name(),
        std::process::id()
    ));
    if let Err(source) = fs::copy(&running, &staged).and_then(|_| fs::rename(&staged, &target)) {
        let leftover = match fs::remove_file(&staged) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                format!("; {} was left behind: {err}", staged.display())
            }
            _ => String::new(),
        };
        return Err(HudError::Command(format!(
            "cannot install the binary into {}: {source}{leftover}",
            target.display()
        )));
    }
    Ok(target)
}

#[cfg(unix)]
fn is_on_path(dir: &Path) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|p| p == dir))
}

/// Link the installed binary into the directory that holds `agy`, so `agy-hud` runs by
/// name wherever `agy` does. A failure here leaves the status line working, so it is
/// reported in the returned line instead of failing the install.
#[cfg(unix)]
fn link_launcher(installed: &Path, home_dir: Option<&Path>) -> String {
    let full_path_hint = format!("run {} by its full path", installed.display());
    let Some(link) = launcher_path(home_dir) else {
        return format!("No home directory found; {full_path_hint}");
    };
    match fs::symlink_metadata(&link) {
        Ok(_) if is_our_launcher(&link, installed) => {}
        Ok(_) => {
            return format!(
                "{} already exists and was left unchanged; {full_path_hint}",
                link.display()
            );
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let created = link
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| std::os::unix::fs::symlink(installed, &link));
            if let Err(err) = created {
                return format!("Could not link {}: {err}; {full_path_hint}", link.display());
            }
        }
        Err(err) => {
            return format!(
                "Could not inspect {}: {err}; {full_path_hint}",
                link.display()
            );
        }
    }
    let path_hint = match link.parent() {
        Some(dir) if !is_on_path(dir) => {
            format!("; add {} to PATH to run agy-hud by name", dir.display())
        }
        _ => String::new(),
    };
    format!(
        "Linked {} -> {}{path_hint}",
        link.display(),
        installed.display()
    )
}

#[cfg(not(unix))]
fn link_launcher(installed: &Path, _home_dir: Option<&Path>) -> String {
    format!(
        "Add {} to PATH or run it by its full path",
        installed.display()
    )
}

/// Remove what `install` added outside `settings.json`: the launcher link, when it still
/// points at the installed binary, and the installed binary itself.
fn remove_installed_files(cfg_dir: &Path, home_dir: Option<&Path>) -> Vec<String> {
    let installed = installed_binary_path(cfg_dir);
    let launcher = launcher_path(home_dir).filter(|link| is_our_launcher(link, &installed));
    let mut notes = Vec::new();
    for path in launcher
        .into_iter()
        .chain(installed.exists().then_some(installed))
    {
        notes.push(match fs::remove_file(&path) {
            Ok(()) => format!("Removed {}", path.display()),
            Err(err) => format!("Could not remove {}: {err}", path.display()),
        });
    }
    notes
}

fn run_uninstall(cfg_dir: &Path, home_dir: Option<&Path>) -> HudResult<Vec<String>> {
    let mut notes = unregister_status_line(cfg_dir)?;
    notes.extend(remove_installed_files(cfg_dir, home_dir));
    Ok(notes)
}

fn unregister_status_line(cfg_dir: &Path) -> HudResult<Vec<String>> {
    let settings_path = cfg_dir.join("settings.json");
    if !settings_path.exists() {
        return Ok(vec![
            "settings.json not found; nothing to uninstall.".to_owned(),
        ]);
    }
    let mut settings_map = read_optional_json_map(&settings_path)?;
    let Some(current) = settings_map.get("statusLine") else {
        return Ok(vec![
            "No statusLine configured; nothing to uninstall.".to_owned(),
        ]);
    };
    if !is_our_statusline(current) {
        return Err(HudError::Command(
            "refusing to uninstall a third-party statusLine; settings and backup left unchanged"
                .to_owned(),
        ));
    }
    let backup_path = cfg_dir.join("agy-hud.backup.json");

    if backup_path.is_file() {
        let raw_backup = fs::read_to_string(&backup_path).map_err(|source| HudError::Io {
            path: backup_path.clone(),
            source,
        })?;
        let backup_val: Value = serde_json::from_str(&raw_backup)?;
        settings_map.insert("statusLine".to_owned(), backup_val);
        atomic_write_json(&settings_path, &Value::Object(settings_map))?;
        let _ = fs::remove_file(&backup_path);
        return Ok(vec![format!(
            "Restored previous statusLine configuration in {}",
            settings_path.display()
        )]);
    }

    settings_map.remove("statusLine");
    atomic_write_json(&settings_path, &Value::Object(settings_map))?;
    Ok(vec![format!(
        "Removed agy-hud statusLine from {}",
        settings_path.display()
    )])
}

fn run_set(args: &[String], cfg_dir: &Path) -> HudResult<Vec<String>> {
    if args.is_empty() {
        return Err(HudError::Command(
            "usage: agy-hud set <key=value>... or agy-hud set --undo".to_owned(),
        ));
    }
    fs::create_dir_all(cfg_dir).map_err(|source| HudError::Io {
        path: cfg_dir.to_path_buf(),
        source,
    })?;

    let cfg_path = cfg_dir.join("agy-hud.json");
    let undo_path = cfg_dir.join("agy-hud.undo.json");

    if args.len() == 1 && args[0] == "--undo" {
        if !undo_path.is_file() {
            return Err(HudError::Command(
                "no undo snapshot found at agy-hud.undo.json".to_owned(),
            ));
        }
        let prev = fs::read_to_string(&undo_path).map_err(|source| HudError::Io {
            path: undo_path.clone(),
            source,
        })?;
        let prev_val: Value = serde_json::from_str(&prev)?;
        atomic_write_json(&cfg_path, &prev_val)?;
        return Ok(vec![format!(
            "Restored previous config at {}",
            cfg_path.display()
        )]);
    }

    let parsed_pairs = parse_key_value_pairs(args)?;
    let mut current_map = read_optional_json_map(&cfg_path)?;
    let previous_snapshot = Value::Object(current_map.clone());

    for (key, val) in &parsed_pairs {
        set_dotted_path(&mut current_map, key, val.clone());
    }

    atomic_write_json(&undo_path, &previous_snapshot)?;
    atomic_write_json(&cfg_path, &Value::Object(current_map))?;

    Ok(vec![format!(
        "Updated {} setting(s) in {}",
        parsed_pairs.len(),
        cfg_path.display()
    )])
}

fn run_doctor(cfg_dir: &Path, data_dir: &Path, home_dir: Option<&Path>) -> HudResult<Vec<String>> {
    let settings_path = cfg_dir.join("settings.json");
    let settings_map = read_optional_json_map(&settings_path)?;

    let status_line_val = settings_map.get("statusLine");
    let raw_cmd = status_line_val
        .and_then(Value::as_object)
        .and_then(|o| o.get("command"))
        .and_then(Value::as_str);
    let redacted_cmd = raw_cmd.map(redact_secrets);
    let registered = status_line_val.is_some_and(is_our_statusline);

    let cfg_path = cfg_dir.join("agy-hud.json");
    let cwd = std::env::current_dir().ok();
    let project_cfg = find_project_config_path(cwd.as_deref());
    let loaded = load_config_files(Some(&cfg_path), project_cfg.as_deref());

    let git_ok = check_tool_available("git");
    let jj_ok = check_tool_available("jj");
    let exe_path = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let hb = read_heartbeat(data_dir);
    let installed = installed_binary_path(cfg_dir);
    let launcher = launcher_path(home_dir);
    let launcher_linked = launcher
        .as_deref()
        .is_some_and(|link| is_our_launcher(link, &installed));

    let mut remediations = Vec::new();
    if !registered {
        remediations.push("Run `agy-hud install` to register statusLine in settings.json");
    }
    if cfg!(unix) && !launcher_linked {
        remediations.push("Run `agy-hud install` to link agy-hud next to agy so it runs by name");
    }
    if !loaded.problems.is_empty() {
        remediations
            .push("Fix invalid keys reported in `config.problems` or run `agy-hud set --undo`");
    }

    let report = serde_json::json!({
        "healthy": registered && loaded.problems.is_empty(),
        "version": env!("CARGO_PKG_VERSION"),
        "binary": exe_path,
        "tools": {
            "git": git_ok,
            "jj": jj_ok,
        },
        "settings": {
            "path": settings_path.to_string_lossy(),
            "registered": registered,
            "command": redacted_cmd,
        },
        "launcher": {
            "path": launcher.map(|p| p.to_string_lossy().into_owned()),
            "linked": launcher_linked,
        },
        "config": {
            "global_path": cfg_path.to_string_lossy(),
            "project_path": project_cfg.map(|p| p.to_string_lossy().into_owned()),
            "valid": loaded.problems.is_empty(),
            "problems": loaded.problems,
        },
        "heartbeat": hb.map(|h| serde_json::json!({
            "updated_at_ms": h.updated_at_ms,
            "version": h.version,
        })),
        "remediation": remediations,
    });

    let formatted = serde_json::to_string_pretty(&report)?;
    Ok(vec![formatted])
}

fn run_preview(
    args: &[String],
    cfg_dir: &Path,
    data_dir: &Path,
    home_dir: Option<&Path>,
) -> HudResult<Vec<String>> {
    let mut inline_sets = Vec::new();
    let mut state_arg: Option<String> = None;
    let mut width_override: Option<usize> = None;
    let mut use_last = false;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--last" => use_last = true,
            "--set" => {
                idx += 1;
                let kv = args.get(idx).ok_or_else(|| {
                    HudError::Command("--set requires a key=value argument".to_owned())
                })?;
                inline_sets.push(kv.clone());
            }
            "--state" => {
                idx += 1;
                let st = args.get(idx).ok_or_else(|| {
                    HudError::Command("--state requires JSON text or file path".to_owned())
                })?;
                state_arg = Some(st.clone());
            }
            "--width" => {
                idx += 1;
                let w_raw = args.get(idx).ok_or_else(|| {
                    HudError::Command("--width requires a positive column count".to_owned())
                })?;
                let w = w_raw
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| HudError::Command(format!("invalid --width '{w_raw}'")))?;
                width_override = Some(w);
            }
            other => {
                return Err(HudError::Command(format!(
                    "unknown preview option '{other}'"
                )));
            }
        }
        idx += 1;
    }

    let cwd = std::env::current_dir().ok();
    let project_cfg = find_project_config_path(cwd.as_deref());
    let loaded = load_config_files(Some(&cfg_dir.join("agy-hud.json")), project_cfg.as_deref());
    let mut cfg = loaded.config;

    if !inline_sets.is_empty() {
        let pairs = parse_key_value_pairs(&inline_sets)?;
        let mut patch = Map::new();
        for (k, v) in pairs {
            set_dotted_path(&mut patch, &k, v);
        }
        let mut probs = Vec::new();
        cfg = apply_validated_overrides(cfg, &patch, &mut probs);
        if let Some(first_err) = probs.first() {
            return Err(HudError::Config(first_err.clone()));
        }
    }

    let now_ms = Utc::now().timestamp_millis();
    let (stdin_data, is_synthetic_demo) = if let Some(raw_or_path) = state_arg {
        let p = Path::new(&raw_or_path);
        let json_str = if p.is_file() {
            fs::read_to_string(p).map_err(|source| HudError::Io {
                path: p.to_path_buf(),
                source,
            })?
        } else {
            raw_or_path
        };
        (serde_json::from_str::<StdinData>(&json_str)?, false)
    } else if use_last {
        let hb = read_heartbeat(data_dir).ok_or_else(|| {
            HudError::Command("no saved heartbeat.json found for --last preview".to_owned())
        })?;
        (hb.stdin, false)
    } else {
        (default_preview_stdin(now_ms), true)
    };

    let mut ctx = build_render_context(stdin_data, cfg, None, home_dir, None, now_ms);
    if is_synthetic_demo {
        ctx.git_status = Some(GitStatus {
            branch: "main".to_owned(),
            is_dirty: true,
            ahead: 1,
            behind: 0,
            file_stats: None,
            line_diff: None,
            branch_url: None,
            vcs: VcsKind::Git,
            conflict: false,
            worktree_name: None,
        });
        ctx.transcript.tools.push(ToolEntry {
            id: "demo_1".to_owned(),
            name: "read_file".to_owned(),
            target: Some("DESIGN.md".to_owned()),
            status: ToolStatus::Completed,
            start_ms: now_ms - 1_200,
            end_ms: Some(now_ms - 900),
        });
    }

    let eff_width = width_override.or_else(|| detect_terminal_width(&ctx.stdin));
    Ok(render_hud(&ctx, eff_width, now_ms))
}

fn run_report(args: &[String], cfg_dir: &Path, data_dir: &Path) -> HudResult<Vec<String>> {
    let mut note: Option<String> = None;
    let mut expectations: Vec<String> = Vec::new();

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--note" => {
                idx += 1;
                let n = args
                    .get(idx)
                    .ok_or_else(|| HudError::Command("--note requires text".to_owned()))?;
                note = Some(n.clone());
            }
            "--expect" => {
                idx += 1;
                let ex = args.get(idx).ok_or_else(|| {
                    HudError::Command("--expect requires a rule string".to_owned())
                })?;
                expectations.push(ex.clone());
            }
            other => {
                return Err(HudError::Command(format!(
                    "unknown report option '{other}'"
                )));
            }
        }
        idx += 1;
    }

    let cwd = std::env::current_dir().ok();
    let project_cfg = find_project_config_path(cwd.as_deref());
    let loaded = load_config_files(Some(&cfg_dir.join("agy-hud.json")), project_cfg.as_deref());

    let default_val = serde_json::to_value(HudConfig::default())?;
    let active_val = serde_json::to_value(&loaded.config)?;
    let config_diff = build_masked_config_diff(&default_val, &active_val);

    let masked_heartbeat = read_heartbeat(data_dir).map(|hb| {
        let stdin_val = serde_json::to_value(&hb.stdin).unwrap_or(Value::Null);
        serde_json::json!({
            "updated_at_ms": hb.updated_at_ms,
            "version": hb.version,
            "stdin": mask_stdin_json(&stdin_val, ""),
        })
    });

    let payload = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "note": note,
        "expectations": expectations,
        "config_diff": config_diff,
        "config_problems": loaded.problems.iter().map(|p| mask_equiwidth(p)).collect::<Vec<_>>(),
        "heartbeat": masked_heartbeat,
    });

    Ok(vec![serde_json::to_string_pretty(&payload)?])
}

/// Mask sensitive strings while preserving exact terminal cell widths (`x` for 1-cell, `全` for 2-cell)
/// and structural delimiters (`/`, `\`, `:`, `.`, `-`, `_`, `@`, ` `).
#[must_use]
pub fn mask_equiwidth(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for g in input.graphemes(true) {
        if matches!(g, "/" | "\\" | ":" | "." | "-" | "_" | "@" | " ") {
            out.push_str(g);
            continue;
        }
        let w = grapheme_width(g, true);
        if w >= 2 {
            out.push('全');
        } else if w == 1 {
            out.push('x');
        }
    }
    out
}

/// Redact API keys, Bearer tokens, GitHub PATs, and query/CLI secret assignments from diagnostic strings.
#[must_use]
pub fn redact_secrets(input: &str) -> String {
    let mut step1 = redact_bearer_tokens(input);
    step1 = redact_key_assignments(&step1);
    redact_prefixed_tokens(&step1)
}

fn redact_bearer_tokens(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while let Some(rel) = lower[cursor..].find("bearer ") {
        let start = cursor + rel;
        let val_start = start + "bearer ".len();
        out.push_str(&input[cursor..val_start]);

        let rest = &input[val_start..];
        let val_len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '&'))
            .unwrap_or(rest.len());
        if val_len > 0 {
            out.push_str("***");
        }
        cursor = val_start + val_len;
    }
    out.push_str(&input[cursor..]);
    out
}

fn redact_key_assignments(input: &str) -> String {
    const KEYS: &[&str] = &[
        "api_key=",
        "apikey=",
        "secret=",
        "password=",
        "token=",
        "key=",
    ];
    let mut current = input.to_owned();

    for pat in KEYS {
        let lower = current.to_ascii_lowercase();
        let mut next = String::with_capacity(current.len());
        let mut cursor = 0usize;

        while let Some(rel) = lower[cursor..].find(pat) {
            let start = cursor + rel;
            // Ensure word boundary before short keys like `key=`
            let boundary_ok = start == 0
                || !current[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric());
            let eq_end = start + pat.len();
            if !boundary_ok {
                next.push_str(&current[cursor..eq_end]);
                cursor = eq_end;
                continue;
            }
            next.push_str(&current[cursor..eq_end]);
            let rest = &current[eq_end..];
            let val_len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ';'))
                .unwrap_or(rest.len());
            if val_len > 0 {
                next.push_str("***");
            }
            cursor = eq_end + val_len;
        }
        next.push_str(&current[cursor..]);
        current = next;
    }
    current
}

fn redact_prefixed_tokens(input: &str) -> String {
    const PREFIXES: &[&str] = &["sk-", "ghp_", "gho_", "github_pat_", "AIza", "xoxb-"];
    let mut current = input.to_owned();

    for pfx in PREFIXES {
        let mut next = String::with_capacity(current.len());
        let mut cursor = 0usize;
        while let Some(rel) = current[cursor..].find(pfx) {
            let start = cursor + rel;
            next.push_str(&current[cursor..start]);
            let rest = &current[start..];
            let tok_len = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
                .unwrap_or(rest.len());
            if tok_len > pfx.len() + 3 {
                next.push_str("***");
            } else {
                next.push_str(&rest[..tok_len]);
            }
            cursor = start + tok_len;
        }
        next.push_str(&current[cursor..]);
        current = next;
    }
    current
}

fn build_masked_config_diff(default_val: &Value, active_val: &Value) -> Map<String, Value> {
    let mut flat_def = Map::new();
    let mut flat_act = Map::new();
    flatten_leaves("", default_val, &mut flat_def);
    flatten_leaves("", active_val, &mut flat_act);

    let mut diff = Map::new();
    for (k, v) in flat_act {
        if flat_def.get(&k) == Some(&v) {
            continue;
        }
        let is_free_text = find_schema_entry(&k).is_some_and(|e| e.free_text);
        let safe_val = if is_free_text {
            mask_json_strings(&v)
        } else {
            v
        };
        diff.insert(k, safe_val);
    }
    diff
}

fn flatten_leaves(prefix: &str, val: &Value, out: &mut Map<String, Value>) {
    if let Value::Object(map) = val
        && !map.is_empty()
    {
        for (k, v) in map {
            let path = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            flatten_leaves(&path, v, out);
        }
        return;
    }
    out.insert(prefix.to_owned(), val.clone());
}

fn mask_json_strings(val: &Value) -> Value {
    match val {
        Value::String(s) => Value::String(mask_equiwidth(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(mask_json_strings).collect()),
        Value::Object(map) => {
            let mut m = Map::new();
            for (k, v) in map {
                m.insert(k.clone(), mask_json_strings(v));
            }
            Value::Object(m)
        }
        other => other.clone(),
    }
}

fn mask_stdin_json(val: &Value, path: &str) -> Value {
    const SAFE_ENUM_PATHS: &[&str] = &[
        "product",
        "version",
        "agent_state",
        "cycle_mode",
        "plan_tier",
        "model.id",
        "model.display_name",
        "model.effort",
        "effort.level",
        "vcs.type",
    ];
    match val {
        Value::String(s) => {
            if SAFE_ENUM_PATHS.contains(&path) {
                Value::String(s.clone())
            } else {
                Value::String(mask_equiwidth(s))
            }
        }
        Value::Array(arr) => Value::Array(arr.iter().map(|v| mask_stdin_json(v, path)).collect()),
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let child_path = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                // Quota bucket keys are non-sensitive identifiers (e.g. gemini-5h)
                out.insert(k.clone(), mask_stdin_json(v, &child_path));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn parse_key_value_pairs(raw_pairs: &[String]) -> HudResult<Vec<(String, Value)>> {
    let mut out = Vec::with_capacity(raw_pairs.len());
    for item in raw_pairs {
        let Some((k, raw_v)) = item.split_once('=') else {
            return Err(HudError::Command(format!(
                "expected key=value syntax, got '{item}'"
            )));
        };
        let key = k.trim();
        if key.is_empty() {
            return Err(HudError::Command(format!("empty key in '{item}'")));
        }
        let val = parse_cli_value(raw_v.trim());
        if let Some(problem) = check_value(key, &val) {
            return Err(HudError::Config(problem));
        }
        out.push((key.to_owned(), val));
    }
    Ok(out)
}

fn parse_cli_value(raw: &str) -> Value {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        return v;
    }
    Value::String(raw.to_owned())
}

fn read_optional_json_map(path: &Path) -> HudResult<Map<String, Value>> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let content = fs::read_to_string(path).map_err(|source| HudError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if content.trim().is_empty() {
        return Ok(Map::new());
    }
    let val: Value = serde_json::from_str(&content)?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(HudError::Config(format!(
            "{} must contain a top-level JSON object",
            path.display()
        ))),
    }
}

fn atomic_write_json(path: &Path, val: &Value) -> HudResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| HudError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let serialized = serde_json::to_string_pretty(val)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    fs::write(&tmp, format!("{serialized}\n")).map_err(|source| HudError::Io {
        path: tmp.clone(),
        source,
    })?;
    fs::rename(&tmp, path).map_err(|source| HudError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn is_our_statusline(val: &Value) -> bool {
    if val.get("type").is_some_and(|kind| kind != "command") {
        return false;
    }
    let Some(cmd) = val.get("command").and_then(Value::as_str).map(str::trim) else {
        return false;
    };
    // Match the executable installed by run_install, including quoted paths with spaces.
    // A wrapper mentioning agy-hud in its arguments or directory is a different command.
    let executable = match cmd.chars().next() {
        Some(quote @ ('"' | '\'')) => {
            let Some(path) = cmd.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) else {
                return false;
            };
            if path.contains(quote) {
                return false;
            }
            path
        }
        _ if cmd.contains(char::is_whitespace)
            || cmd.contains([';', '&', '|', '<', '>', '"', '\'']) =>
        {
            return false;
        }
        _ => cmd,
    };
    if executable.contains(['$', '`']) {
        return false;
    }
    matches!(
        Path::new(executable)
            .file_name()
            .and_then(|name| name.to_str()),
        Some("agy-hud" | "agy-hud.exe")
    )
}

fn check_tool_available(program: &str) -> bool {
    let mut cmd = Command::new(program);
    cmd.arg("--version");
    run_command_with_timeout(&mut cmd, Duration::from_millis(800))
        .is_some_and(|o| o.status.success())
}

fn default_preview_stdin(now_ms: i64) -> StdinData {
    let mut quota = BTreeMap::new();
    quota.insert(
        "gemini-5h".to_owned(),
        AgyQuotaBucket {
            remaining_fraction: Some(0.68),
            remaining_amount: None,
            reset_time: None,
            reset_in_seconds: Some(9_000),
            disabled: Some(false),
        },
    );
    let _ = now_ms;
    StdinData {
        product: Some("antigravity".to_owned()),
        version: Some("1.6.2".to_owned()),
        cwd: Some("/workspace/agy-hud".to_owned()),
        plan_tier: Some("Google AI Pro".to_owned()),
        cycle_mode: Some("auto".to_owned()),
        model: Some(ModelPayload {
            id: Some("gemini-4-carbon-high".to_owned()),
            display_name: Some("Gemini 4 Carbon (High)".to_owned()),
            effort: Some("high".to_owned()),
        }),
        context_window: Some(ContextWindowPayload {
            context_window_size: Some(200_000),
            used_percentage: Some(38.0),
            current_usage: Some(CurrentUsagePayload {
                input_tokens: Some(16_000),
                output_tokens: Some(3_200),
                cache_creation_input_tokens: Some(0),
                cache_read_input_tokens: Some(60_000),
            }),
            ..Default::default()
        }),
        quota: Some(quota),
        ..Default::default()
    }
}
