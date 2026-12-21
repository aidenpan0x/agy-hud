use agy_hud::ansi::strip_ansi;
use agy_hud::build_render_context;
use agy_hud::config::{ContextValueMode, HudConfig, WeeklyCostPeriod};
use agy_hud::metrics::{
    format_auth_segment, get_cost_totals, parse_crm_org_response, parse_crm_project_response,
    resolve_auth_info,
};
use agy_hud::probes::{count_configs, run_extra_cmd};
use agy_hud::render::render_hud;
use agy_hud::stdin::get_usage_from_stdin;
use agy_hud::transcript::{parse_transcript, parse_transcript_cached};
use agy_hud::types::{AgentStatus, StdinData, TodoStatus, ToolStatus};
use agy_hud::vcs::collect_vcs_status;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("agy_hud_{prefix}_{}_{nanos}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    dir
}

#[test]
fn agy_workspace_credits_and_blank_session_isolation() {
    // 1. Workspace PAYG / AI Credits bucket with remaining_amount and no 5h/weekly reset window
    let raw = r#"{
        "product": "antigravity",
        "conversation_id": "   ",
        "session_id": "",
        "plan_tier": "Workspace Pay-As-You-Go",
        "model": { "display_name": "Gemini 4 Carbon (High)", "effort": "high" },
        "quota": {
            "workspace-credits": {
                "remaining_amount": 420.0,
                "disabled": false
            }
        },
        "cost": { "total_usd": 1.25 }
    }"#;
    let stdin: StdinData = serde_json::from_str(raw).unwrap_or_default();
    let usage = get_usage_from_stdin(&stdin, 1_766_000_000_000);
    assert!(usage.is_some(), "expected Workspace AI Credits usage data");
    let u = usage.unwrap_or_default();
    assert_eq!(u.balance_label.as_deref(), Some("Credits: 420"));

    // 2. Blank session_id & conversation_id must NOT merge distinct unstarted sessions in ledger
    let data_dir = unique_temp_dir("blank_sess");
    let first = get_cost_totals(
        &stdin,
        false,
        None,
        WeeklyCostPeriod::Quota,
        &data_dir,
        1_766_000_000_000,
    );
    assert!(first.is_some());
    assert!(
        !data_dir.join("cost-ledger.json").exists(),
        "blank session IDs must not persist dirty ledger keys"
    );
    let _ = fs::remove_dir_all(&data_dir);
}

#[test]
fn agy_native_hooks_and_disabled_plugins_counting() {
    let root = unique_temp_dir("hooks_cfg");
    let home = root.join("home");
    let ws = root.join("workspace");
    let _ = fs::create_dir_all(ws.join(".git"));
    let _ = fs::create_dir_all(ws.join("_agents").join("rules"));
    let _ = fs::write(ws.join("AGENTS.md"), "# Workspace Rules\n");
    let _ = fs::write(ws.join("_agents").join("rules").join("r1.md"), "# Rule 1\n");

    // Antigravity native two-level hooks.json (one enabled named hook with 2 handlers, one disabled)
    let native_hooks = r#"{
        "enforce-codegraph": {
            "PreToolUse": [
                {
                    "matcher": "run_command",
                    "hooks": [
                        { "type": "command", "command": "./check1.sh" },
                        { "type": "command", "command": "./check2.sh" }
                    ]
                }
            ],
            "SessionStart": [
                { "type": "command", "command": "./init.sh" }
            ]
        },
        "disabled-gate": {
            "enabled": false,
            "Stop": [
                { "type": "command", "command": "./never.sh" }
            ]
        }
    }"#;
    let _ = fs::write(ws.join("_agents").join("hooks.json"), native_hooks);

    // Global ~/.gemini/config with 2 plugins: one active, one disabled in config.json
    let gemini_cfg = home.join(".gemini").join("config");
    let active_plug = gemini_cfg.join("plugins").join("active-plug");
    let disabled_plug = gemini_cfg.join("plugins").join("disabled-plug");
    let _ = fs::create_dir_all(active_plug.join("rules"));
    let _ = fs::create_dir_all(disabled_plug.join("rules"));
    let _ = fs::write(active_plug.join("rules").join("p1.md"), "# Active\n");
    let _ = fs::write(disabled_plug.join("rules").join("p2.md"), "# Disabled\n");
    let _ = fs::write(
        gemini_cfg.join("config.json"),
        r#"{"plugins": {"disabled-plug": {"enabled": false}}}"#,
    );

    let counts = count_configs(Some(&ws), Some(&home), true);
    assert_eq!(counts.instruction_md_count, 1);
    assert_eq!(
        counts.rules_count, 2,
        "expected 1 _agents rule + 1 active plugin rule (excluding disabled plugin)"
    );
    assert_eq!(
        counts.hooks_count, 3,
        "expected 2 PreToolUse handlers + 1 SessionStart handler (excluding disabled hook)"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn extra_cmd_parses_json_label_and_enforces_timeout() {
    // Safety: single-threaded env setup for extra-cmd gate
    unsafe {
        std::env::set_var("AGY_HUD_ALLOW_EXTRA_CMD", "1");
    }

    let json_out = run_extra_cmd(Some(r#"printf '{"label":"build:green"}\n'"#), None);
    assert_eq!(json_out.as_deref(), Some("build:green"));

    let start = Instant::now();
    let timed_out = run_extra_cmd(Some("sleep 5"), None);
    let elapsed = start.elapsed();
    assert!(
        timed_out.is_none(),
        "hanging extra-cmd must time out and return None"
    );
    assert!(
        elapsed.as_millis() < 2500,
        "timeout must kill hanging command well below 5s host kill limit, took {elapsed:?}"
    );
}

#[test]
fn vcs_skips_unsupported_hg_and_reads_real_git_repo() {
    let dir = unique_temp_dir("vcs_check");

    // 1. Non-git directory with stdin vcs.type = "hg" skips subprocesses cleanly
    let raw_hg = serde_json::json!({
        "cwd": dir.to_string_lossy(),
        "vcs": { "type": "hg" }
    });
    let stdin_hg: StdinData = serde_json::from_value(raw_hg).unwrap_or_default();
    let cfg = HudConfig::default();
    assert!(collect_vcs_status(&cfg, &stdin_hg).is_none());

    // 2. Real git repository status + dirty + line diff
    let repo = dir.join("real_repo");
    let _ = fs::create_dir_all(&repo);
    let _ = Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(&repo)
        .output();
    let _ = Command::new("git")
        .args(["config", "user.email", "dev@example.com"])
        .current_dir(&repo)
        .output();
    let _ = Command::new("git")
        .args(["config", "user.name", "Dev"])
        .current_dir(&repo)
        .output();
    let file_a = repo.join("alpha.rs");
    let _ = fs::write(&file_a, "fn one() {}\nfn two() {}\n");
    let _ = Command::new("git")
        .args(["add", "."])
        .current_dir(&repo)
        .output();
    let _ = Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(&repo)
        .output();
    let _ = fs::write(
        &file_a,
        "fn one() {}\nfn two_modified() {}\nfn three() {}\n",
    );

    let mut cfg_stats = HudConfig::default();
    cfg_stats.git_status.show_file_stats = true;
    let raw_git = serde_json::json!({
        "cwd": repo.to_string_lossy(),
        "vcs": { "type": "git" },
        "task_count": 2
    });
    let stdin_git: StdinData = serde_json::from_value(raw_git).unwrap_or_default();
    let status = collect_vcs_status(&cfg_stats, &stdin_git);
    assert!(status.is_some());
    let st = status.unwrap_or_default();
    assert_eq!(st.branch, "main");
    assert!(st.is_dirty);
    let diff = st.line_diff.unwrap_or_default();
    assert_eq!(diff.added, 2);
    assert_eq!(diff.deleted, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn transcript_incremental_cache_matches_full_parse_and_advances_offset() {
    let dir = unique_temp_dir("trans_cache");
    let cache_dir = dir.join("cache");
    let log_path = dir.join("transcript.jsonl");

    // Build a realistic > 70 KiB Antigravity transcript with closed tool pairs
    let mut lines = Vec::new();
    lines.push(r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-18T15:00:00Z","content":"Initial task"}"#.to_owned());
    let padding = "x".repeat(1800);
    let mut step = 1u64;
    for i in 0..40 {
        let p = serde_json::json!({
            "step_index": step,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": format!("2026-12-18T15:01:{:02}Z", i % 60),
            "model": "gemini-4-carbon-high",
            "input_tokens": 1000 + i * 10,
            "cache_read_tokens": 5000,
            "output_tokens": 120,
            "thinking": padding,
            "tool_calls": [{
                "name": "read_file",
                "args": { "Path": format!("\"/workspace/file_{i}.md\"") }
            }]
        });
        lines.push(p.to_string());
        step += 1;

        let g = serde_json::json!({
            "step_index": step,
            "source": "MODEL",
            "type": "GENERIC",
            "status": "DONE",
            "created_at": format!("2026-12-18T15:01:{:02}Z", (i + 1) % 60),
            "content": "Completed At: 2026-12-18T15:01:30Z\nOK"
        });
        lines.push(g.to_string());
        step += 1;
    }

    let initial_blob = format!("{}\n", lines.join("\n"));
    assert!(
        initial_blob.len() > 70_000,
        "fixture must exceed 64 KiB threshold"
    );
    let _ = fs::write(&log_path, &initial_blob);

    // First cached parse creates the cache file
    let first_cached = parse_transcript_cached(&log_path, false, Some(&cache_dir));
    let first_full = parse_transcript(&log_path, false);
    assert_eq!(first_cached.tools.len(), first_full.tools.len());
    let cache_files: Vec<_> = fs::read_dir(&cache_dir)
        .map(|it| it.flatten().collect())
        .unwrap_or_default();
    assert_eq!(
        cache_files.len(),
        1,
        "expected incremental cache JSON to be written for >64KiB transcript"
    );

    // Append new skill activation + running tool call at the tail
    let tail_steps = [
        serde_json::json!({
            "step_index": step,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-12-18T15:10:00Z",
            "model": "gemini-4-carbon-high",
            "input_tokens": 3000,
            "cache_read_tokens": 20000,
            "output_tokens": 250,
            "tool_calls": [
                { "name": "read_file", "args": { "Path": "\"/Users/dev/.agents/skills/rust-best-practices/SKILL.md\"" } },
                { "name": "run_command", "args": { "CommandLine": "\"cargo test\"" } }
            ]
        }).to_string(),
        serde_json::json!({
            "step_index": step + 1,
            "source": "MODEL",
            "type": "GENERIC",
            "status": "DONE",
            "created_at": "2026-12-18T15:10:02Z",
            "content": "OK"
        }).to_string(),
    ];
    let updated_blob = format!("{initial_blob}{}\n", tail_steps.join("\n"));
    let _ = fs::write(&log_path, &updated_blob);

    // Second cached parse seeks from safe_offset and must match full parse 1:1
    let second_cached = parse_transcript_cached(&log_path, false, Some(&cache_dir));
    let second_full = parse_transcript(&log_path, false);
    assert_eq!(second_cached.tools.len(), second_full.tools.len());
    assert_eq!(second_cached.skills, vec!["rust-best-practices".to_owned()]);
    assert_eq!(
        second_cached.session_tokens.map(|t| t.total()),
        second_full.session_tokens.map(|t| t.total())
    );
    assert_eq!(
        second_cached.tools.last().map(|t| t.status),
        Some(ToolStatus::Running)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn agy_step_stream_end_to_end_pairing() {
    let root = unique_temp_dir("agy_stream");
    let main_id = "11111111-2222-3333-4444-555555555555";
    let sub_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let main_log_dir = root
        .join("brain")
        .join(main_id)
        .join(".system_generated")
        .join("logs");
    let sub_log_dir = root
        .join("brain")
        .join(sub_id)
        .join(".system_generated")
        .join("logs");
    let _ = fs::create_dir_all(&main_log_dir);
    let _ = fs::create_dir_all(&sub_log_dir);

    let sub_log = sub_log_dir.join("transcript.jsonl");
    let _ = fs::write(
        &sub_log,
        r#"{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-18T15:00:05Z","model":"gemini-4-neon-xhigh","output_tokens":50}"#,
    );

    let main_log = main_log_dir.join("transcript.jsonl");
    let records = [
        r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-18T15:00:00Z","content":"Run checks with ultracode"}"#,
        r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-18T15:00:02Z","model":"gemini-4-carbon-high","input_tokens":5000,"cache_read_tokens":15000,"output_tokens":300,"tool_calls":[{"name":"update_steps","args":{"steps":"[{\"status\":\"done\",\"title\":\"Step A\"},{\"status\":\"in_progress\",\"title\":\"Step B\"}]"}},{"name":"call_mcp_tool","args":{"ServerName":"\"codegraph\"","ToolName":"\"codegraph_explore\""}},{"name":"invoke_subagent","args":{"TypeName":"\"research\"","Role":"\"Spec Auditor\"","Prompt":"\"Audit\""}}]}"#,
        r#"{"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-18T15:00:03Z","content":"OK"}"#,
        r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"ERROR","created_at":"2026-12-18T15:00:04Z","content":"MCP connection failed"}"#,
        r#"{"step_index":4,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-18T15:00:04Z","content":"Launched subagent conversationId: aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"}"#,
    ];
    let _ = fs::write(&main_log, format!("{}\n", records.join("\n")));

    let parsed = parse_transcript_cached(&main_log, true, None);
    assert!(parsed.ultracode_active);
    assert_eq!(parsed.todos.len(), 2);
    assert_eq!(parsed.todos[0].status, TodoStatus::Completed);
    assert_eq!(parsed.todos[1].status, TodoStatus::InProgress);
    assert_eq!(parsed.mcp_servers, vec!["codegraph".to_owned()]);
    assert_eq!(parsed.mcp_errors, vec!["codegraph".to_owned()]);
    assert_eq!(parsed.agents.len(), 1);
    assert_eq!(parsed.agents[0].status, AgentStatus::Running);
    assert_eq!(parsed.agents[0].effort.as_deref(), Some("xhigh"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn agy_cli_transcript_path_fallback_and_native_telemetry_fields() {
    let root = unique_temp_dir("agy_live_full");
    let home = root.join("home");
    let conv_id = "22222222-3333-4444-5555-666666666666";

    // Real CLI writes transcript under `antigravity-cli`, while agy v1.6.0 passes `antigravity` in stdin
    let actual_log_dir = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("brain")
        .join(conv_id)
        .join(".system_generated")
        .join("logs");
    let _ = fs::create_dir_all(&actual_log_dir);
    let actual_log = actual_log_dir.join("transcript.jsonl");
    let log_lines = [
        r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-18T15:30:58Z","content":"Check HUD"}"#,
        r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-18T15:31:02Z","model":"gemini-4-carbon-high","input_tokens":2697,"cache_read_tokens":397242,"output_tokens":1282,"tool_calls":[{"name":"read_file","args":{"Path":"\"/Users/dev/.agents/skills/rust-best-practices/SKILL.md\""}},{"name":"update_steps","args":{"steps":"[{\"status\":\"in_progress\",\"title\":\"Verify all AGY fields\"}]"}}]}"#,
        r#"{"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-18T15:31:03Z","content":"OK"}"#,
    ];
    let _ = fs::write(&actual_log, format!("{}\n", log_lines.join("\n")));

    // Enterprise GCP + toolPermission in ~/.gemini/antigravity-cli/settings.json
    let cli_cfg_dir = home.join(".gemini").join("antigravity-cli");
    let _ = fs::write(
        cli_cfg_dir.join("settings.json"),
        r#"{
            "gcp": { "project": "acme-enterprise-gcp", "location": "global" },
            "toolPermission": "always-proceed"
        }"#,
    );

    // Uncommitted fresh git repo (no HEAD yet, 1 untracked file)
    let ws = root.join("agy-hud");
    let _ = fs::create_dir_all(&ws);
    let _ = Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(&ws)
        .output();
    let _ = fs::write(ws.join("new_file.rs"), "pub fn demo() {}\n");

    let buggy_stdin_transcript = home
        .join(".gemini")
        .join("antigravity")
        .join("brain")
        .join(conv_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");

    let stdin_json = serde_json::json!({
        "session_id": conv_id,
        "conversation_id": conv_id,
        "conversation_title": "Verify HUD Telemetry",
        "version": "1.6.0",
        "product": "antigravity",
        "transcript_path": buggy_stdin_transcript.to_string_lossy(),
        "cwd": ws.to_string_lossy(),
        "terminal_width": 200,
        "exceeds_200k_tokens": true,
        "agent_state": "working",
        "cycle_mode": "accept-edits",
        "plan_tier": "Gemini Enterprise Plus",
        "model": {
            "id": "Gemini 4 Carbon (High)",
            "display_name": "Gemini 4 Carbon (High)",
            "effort": "high"
        },
        "sandbox": { "enabled": true },
        "vcs": { "type": "git" },
        "context_window": {
            "context_window_size": 1048576,
            "total_input_tokens": 402330,
            "total_output_tokens": 194568,
            "current_usage": {
                "input_tokens": 2697,
                "output_tokens": 1282,
                "cache_creation_input_tokens": 0,
                "cache_read_input_tokens": 397242
            },
            "used_percentage": 78.58,
            "remaining_percentage": 21.42
        }
    });
    let stdin: StdinData = serde_json::from_value(stdin_json).unwrap_or_default();

    let mut cfg = HudConfig::default();
    cfg.git_status.show_file_stats = true;
    cfg.display.show_effort_level = true;
    cfg.display.context_value = ContextValueMode::Both;
    cfg.display.show_auth = true;
    cfg.display.show_auth_user = true;
    cfg.display.show_output_style = true;
    cfg.display.show_tools = true;
    cfg.display.show_skills = true;
    cfg.display.show_todos = true;
    cfg.display.show_duration = true;
    cfg.display.show_speed = true;
    cfg.display.show_session_tokens = true;
    cfg.display.show_last_turn_tokens = true;
    cfg.display.show_session_start_date = true;
    cfg.display.show_last_response_at = true;
    cfg.display.show_prompt_cache = true;

    let real_2026_now_ms = 1_797_607_920_000i64;
    let data_dir = cli_cfg_dir.join("agy-hud-data");
    let ctx = build_render_context(
        stdin,
        cfg,
        Some(&data_dir),
        Some(&home),
        None,
        real_2026_now_ms,
    );
    let lines = render_hud(&ctx, Some(200), real_2026_now_ms);
    let rendered = lines
        .iter()
        .map(|l| strip_ansi(l))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        rendered.contains("rust-best-practices"),
        "must auto-heal antigravity -> antigravity-cli transcript path:\n{rendered}"
    );
    assert!(
        rendered.contains("Verify all AGY fields"),
        "must load todos from healed transcript:\n{rendered}"
    );
    assert!(
        rendered.contains(">200k"),
        "must render exceeds_200k_tokens badge:\n{rendered}"
    );
    assert!(
        rendered.contains("working"),
        "must render live agent_state:\n{rendered}"
    );
    assert!(
        rendered.contains("acme-enterprise-gcp"),
        "must render enterprise GCP project from settings.json:\n{rendered}"
    );
    assert!(
        rendered.contains("always-proceed"),
        "must render toolPermission from settings.json:\n{rendered}"
    );
    assert!(
        rendered.contains("?1"),
        "must render untracked file count on fresh repo:\n{rendered}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn agy_auth_renders_email_and_gcp_org_project_together() {
    let root = unique_temp_dir("agy_auth_org_proj");
    let home = root.join("home");
    let cli_cfg_dir = home.join(".gemini").join("antigravity-cli");
    let data_dir = cli_cfg_dir.join("agy-hud-data");
    let _ = fs::create_dir_all(&data_dir);

    let _ = fs::write(
        cli_cfg_dir.join("settings.json"),
        r#"{
            "gcp": { "project": "antigravity-teamgroup-org", "location": "us" }
        }"#,
    );
    let _ = fs::write(
        data_dir.join("gcp-projects-cache.json"),
        r#"{
            "projects": {
                "antigravity-teamgroup-org": {
                    "display_name": "Antigravity-TeamGroup",
                    "org_name": "blazetec.org",
                    "updated_at_ms": 1797854468000
                }
            }
        }"#,
    );

    let stdin_json = serde_json::json!({
        "product": "antigravity",
        "plan_tier": "Gemini Enterprise Plus",
        "email": "ai_google@blazetec.org",
        "model": {
            "id": "Gemini Argon (Medium)",
            "display_name": "Gemini Argon (Medium)",
            "effort": "medium"
        }
    });
    let stdin: StdinData = serde_json::from_value(stdin_json).unwrap_or_default();

    let mut cfg = HudConfig::default();
    cfg.display.show_auth = true;
    cfg.display.show_auth_user = true;
    cfg.display.auth_user_full_email = true;
    cfg.display.auth_user_length = 0;

    let now_ms = 1_797_854_468_930i64;
    let ctx = build_render_context(stdin, cfg, Some(&data_dir), Some(&home), None, now_ms);
    let lines = render_hud(&ctx, Some(200), now_ms);
    let rendered = lines
        .iter()
        .map(|l| strip_ansi(l))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        rendered.contains(
            "Gemini Enterprise Plus · ai_google@blazetec.org · Org:blazetec.org · Project:Antigravity-TeamGroup (us)"
        ),
        "must render plan tier, full email, Org:org, and Project:project (location) together:\n{rendered}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn agy_auth_resolves_org_from_stored_token_and_cli_log_fallback() {
    let root = unique_temp_dir("agy_auth_token_log");
    let home = root.join("home");
    let cli_cfg_dir = home.join(".gemini").join("antigravity-cli");
    let _ = fs::create_dir_all(&cli_cfg_dir);

    let _ = fs::write(
        cli_cfg_dir.join("cli.log"),
        "I1221 19:46:22.302179 325 server_oauth.go:385] applyAuthResult: email=ai_google@blazetec.org, authMethod=gcp, quotaProject=antigravity-teamgroup-org\n",
    );
    let _ = fs::write(
        cli_cfg_dir.join("antigravity-oauth-token-unified"),
        "go-keyring-base64:eyJ0b2tlbiI6eyJhY2Nlc3NfdG9rZW4iOiJ5YTI5LmRlbW8ifX0=\n",
    );
    let _ = fs::write(
        cli_cfg_dir.join("antigravity-oauth-token"),
        "go-keyring-base64:eyJhdXRoX21ldGhvZCI6ImdjcCIsInByb2plY3RfaWQiOiJhbnRpZ3Jhdml0eS10ZWFtZ3JvdXAtb3JnIiwicmVnaW9uIjoidXMiLCJvcmdhbml6YXRpb25fbmFtZSI6ImJsYXpldGVjLm9yZyJ9\n",
    );

    let stdin_json = serde_json::json!({
        "product": "antigravity",
        "plan_tier": "Gemini Enterprise Plus",
        "email": "ai_google@blazetec.org"
    });
    let stdin: StdinData = serde_json::from_value(stdin_json).unwrap_or_default();

    let mut cfg = HudConfig::default();
    cfg.display.show_auth = true;
    cfg.display.show_auth_user = true;
    cfg.display.auth_user_full_email = true;
    cfg.display.auth_user_length = 0;

    let auth = resolve_auth_info(&stdin, Some(&home));
    let formatted = format_auth_segment(auth.as_ref(), &cfg.display);
    assert_eq!(
        formatted.as_deref(),
        Some(
            "Gemini Enterprise Plus · ai_google@blazetec.org · Org:blazetec.org · Project:antigravity-teamgroup-org (us)"
        )
    );

    let mut stdin_no_tier = stdin.clone();
    stdin_no_tier.plan_tier = None;
    let auth_no_tier = resolve_auth_info(&stdin_no_tier, Some(&home));
    let formatted_no_tier = format_auth_segment(auth_no_tier.as_ref(), &cfg.display);
    assert_eq!(
        formatted_no_tier.as_deref(),
        Some("ai_google@blazetec.org · Org:blazetec.org · Project:antigravity-teamgroup-org (us)")
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn crm_project_and_org_parsers_match_exact_project_id_and_org_display_name() {
    let crm_search_body = r#"{
        "projects": [
            {
                "name": "projects/999999",
                "projectId": "open-ai-adt-gem3-flash-0011",
                "state": "ACTIVE",
                "displayName": "open-ai-adt-gem3-flash-0011"
            },
            {
                "name": "projects/760278136784",
                "parent": "organizations/888",
                "projectId": "antigravity-teamgroup",
                "state": "DELETE_REQUESTED",
                "displayName": "Antigravity-TeamGroup-Deleted"
            },
            {
                "name": "projects/111",
                "parent": "organizations/999",
                "projectId": "antigravity-teamgroup-org-staging",
                "state": "ACTIVE",
                "displayName": "Wrong Staging Project"
            },
            {
                "name": "projects/222",
                "parent": "organizations/888",
                "projectId": "antigravity-teamgroup-org",
                "state": "ACTIVE",
                "displayName": "Antigravity-TeamGroup"
            }
        ]
    }"#;

    let (disp, parent) = parse_crm_project_response(crm_search_body, "antigravity-teamgroup-org");
    assert_eq!(disp.as_deref(), Some("Antigravity-TeamGroup"));
    assert_eq!(parent.as_deref(), Some("organizations/888"));

    let (miss_disp, miss_parent) =
        parse_crm_project_response(crm_search_body, "nonexistent-project-id");
    assert_eq!(
        miss_disp, None,
        "must not pick an unrelated prefix-matched project from search results"
    );
    assert_eq!(miss_parent, None);

    let (shadow_disp, shadow_parent) =
        parse_crm_project_response(crm_search_body, "open-ai-adt-gem3-flash-0011");
    assert_eq!(
        shadow_disp.as_deref(),
        Some("Antigravity-TeamGroup"),
        "Google-managed shadow project open-ai-adt-* should resolve to user's Antigravity GCP project"
    );
    assert_eq!(shadow_parent.as_deref(), Some("organizations/888"));

    let crm_org_body = r#"{
        "name": "organizations/888",
        "displayName": "blazetec.org"
    }"#;
    assert_eq!(
        parse_crm_org_response(crm_org_body).as_deref(),
        Some("blazetec.org")
    );

    let crm_v1_body = r#"{
        "projectNumber": "222",
        "projectId": "antigravity-teamgroup-org",
        "lifecycleState": "ACTIVE",
        "name": "Antigravity-TeamGroup",
        "parent": {
            "type": "organization",
            "id": "888"
        }
    }"#;
    let (v1_disp, v1_parent) = parse_crm_project_response(crm_v1_body, "antigravity-teamgroup-org");
    assert_eq!(v1_disp.as_deref(), Some("Antigravity-TeamGroup"));
    assert_eq!(v1_parent.as_deref(), Some("organizations/888"));
}
