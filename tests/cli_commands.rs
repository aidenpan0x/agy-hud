use agy_hud::ansi::strip_ansi;
use agy_hud::config::{HudConfig, WeeklyCostPeriod, load_config_files};
use agy_hud::metrics::get_cost_totals;
use agy_hud::schema::SCHEMA_ENTRIES;
use agy_hud::types::{CostPayload, ModelPayload, StdinData, WorkspacePayload};
use agy_hud::write_heartbeat;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_sandbox(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("agy_cli_{tag}_{}_{nanos}", std::process::id()));
    let home = root.join("home");
    let cfg = home.join(".gemini").join("antigravity-cli");
    let data = cfg.join("agy-hud-data");
    let _ = fs::create_dir_all(&cfg);
    let _ = fs::create_dir_all(&data);
    (root, home, cfg)
}

fn run_bin(
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    home: &Path,
    extra_env: &[(&str, &str)],
) -> Output {
    let bin = env!("CARGO_BIN_EXE_agy-hud");
    let cfg_dir = home.join(".gemini").join("antigravity-cli");
    let data_dir = cfg_dir.join("agy-hud-data");

    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env("HOME", home)
        .env("AGY_HUD_CONFIG_DIR", &cfg_dir)
        .env("AGY_HUD_DATA_DIR", &data_dir)
        .env_remove("AGY_HUD_DISABLE")
        .env_remove("CLAUDE_HUD_DISABLE")
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for &(k, v) in extra_env {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("failed to spawn agy-hud: {e}"));
    if let (Some(bytes), Some(mut pipe)) = (stdin_bytes, child.stdin.take()) {
        let _ = pipe.write_all(bytes);
    }
    child
        .wait_with_output()
        .unwrap_or_else(|e| panic!("failed waiting on agy-hud: {e}"))
}

fn collect_config_leaf_keys(prefix: &str, val: &Value, out: &mut BTreeSet<String>) {
    if let Value::Object(map) = val
        && !map.is_empty()
    {
        for (k, v) in map {
            let path = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            collect_config_leaf_keys(&path, v, out);
        }
        return;
    }
    out.insert(prefix.to_owned());
}

#[test]
fn statusline_pipe_never_returns_nonzero_exit_code() {
    let (root, home, cfg) = temp_sandbox("pipe_zero");

    // 1. AGY_HUD_DISABLE=1 -> silent exit 0
    let out_dis = run_bin(&[], Some(b"{}"), &home, &[("AGY_HUD_DISABLE", "1")]);
    assert!(out_dis.status.success());
    assert!(
        out_dis.stdout.is_empty(),
        "disabled HUD must emit zero bytes"
    );

    // 2. Empty stdin -> init banner, exit 0
    let out_empty = run_bin(&[], Some(b""), &home, &[]);
    assert!(out_empty.status.success());
    let empty_text = strip_ansi(&String::from_utf8_lossy(&out_empty.stdout));
    assert!(
        empty_text.contains("[agy-hud] Initializing..."),
        "got: {empty_text}"
    );

    // 3. Corrupted stdin JSON -> diagnostic warning line, exit 0
    let out_bad_json = run_bin(&[], Some(b"{not-valid-json"), &home, &[]);
    assert!(out_bad_json.status.success());
    let bad_text = strip_ansi(&String::from_utf8_lossy(&out_bad_json.stdout));
    assert!(bad_text.contains("invalid stdin JSON"), "got: {bad_text}");

    // 4. Invalid agy-hud.json -> normal HUD + config problem footer, exit 0
    let _ = fs::write(cfg.join("agy-hud.json"), r#"{"language": "mars-lang"}"#);
    let valid_stdin = br#"{"product":"antigravity","cwd":"/tmp/demo","model":{"display_name":"Gemini 4 Carbon"}}"#;
    let out_cfg_warn = run_bin(&[], Some(valid_stdin), &home, &[]);
    assert!(out_cfg_warn.status.success());
    let warn_text = strip_ansi(&String::from_utf8_lossy(&out_cfg_warn.stdout));
    assert!(
        warn_text.contains("[Gemini 4 Carbon]") && warn_text.contains("⚠ [agy-hud] config:"),
        "got: {warn_text}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn schema_covers_all_leaf_config_keys_and_filters() {
    let default_json = serde_json::to_value(HudConfig::default()).unwrap_or(Value::Null);
    let mut struct_keys = BTreeSet::new();
    collect_config_leaf_keys("", &default_json, &mut struct_keys);

    let schema_keys: BTreeSet<String> = SCHEMA_ENTRIES.iter().map(|e| e.key.to_owned()).collect();
    assert_eq!(
        SCHEMA_ENTRIES.len(),
        struct_keys.len(),
        "each key must have exactly one schema entry"
    );
    assert_eq!(
        struct_keys, schema_keys,
        "HudConfig leaf keys and SCHEMA_ENTRIES diverged"
    );

    let (root, home, _) = temp_sandbox("schema_cli");
    let out = run_bin(&["schema", "usagePace"], None, &home, &[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("display.usagePace"),
        "schema filter failed: {stdout}"
    );
    assert!(!stdout.contains("gitStatus.enabled"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn uninstall_rejects_arguments_before_restoring_a_backup() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("uninstall_args");
    let settings = cfg.join("settings.json");
    let backup = cfg.join("agy-hud.backup.json");
    fs::write(&settings, r#"{"statusLine":{"command":"other"}}"#)?;
    assert!(
        run_bin(&["install", "--replace"], None, &home, &[])
            .status
            .success()
    );
    let installed = fs::read(&settings)?;
    let saved = fs::read(&backup)?;
    for arg in ["--dry-run", "unexpected"] {
        let out = run_bin(&["uninstall", arg], None, &home, &[]);
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("uninstall"));
        assert_eq!(fs::read(&settings)?, installed);
        assert_eq!(fs::read(&backup)?, saved);
    }
    fs::remove_dir_all(root)
}

#[test]
fn uninstall_preserves_third_party_commands_and_stale_backups() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("uninstall_foreign");
    let settings = cfg.join("settings.json");
    let backup = cfg.join("agy-hud.backup.json");
    for command in [
        "third-party",
        "/opt/agy-hud/other",
        "agy-hud-wrapper",
        "echo agy-hud",
        "other&&/opt/agy-hud",
        r#""other" "/opt/agy-hud""#,
    ] {
        let foreign =
            serde_json::json!({"statusLine":{"type":"command", "command":command}}).to_string();
        fs::write(&settings, &foreign)?;
        assert_eq!(
            run_bin(&["uninstall"], None, &home, &[]).status.code(),
            Some(1)
        );
        assert_eq!(fs::read_to_string(&settings)?, foreign);
        fs::write(&backup, r#"{"command":"older"}"#)?;
        assert_eq!(
            run_bin(&["uninstall"], None, &home, &[]).status.code(),
            Some(1)
        );
        assert_eq!(fs::read_to_string(&settings)?, foreign);
        assert_eq!(fs::read_to_string(&backup)?, r#"{"command":"older"}"#);
        fs::remove_file(&backup)?;
    }
    fs::write(
        &settings,
        r#"{"statusLine":{"command":"\"/opt/My Tools/agy-hud\""},"theme":"dark"}"#,
    )?;
    assert!(run_bin(&["uninstall"], None, &home, &[]).status.success());
    let cleaned = fs::read_to_string(&settings)?;
    assert_eq!(
        serde_json::from_str::<Value>(&cleaned)?,
        serde_json::json!({"theme":"dark"})
    );
    assert!(run_bin(&["uninstall"], None, &home, &[]).status.success());
    assert_eq!(fs::read_to_string(&settings)?, cleaned);
    fs::remove_dir_all(root)
}

#[test]
fn full_hud_estimates_mixed_models_and_reconciles_native_cost() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("full_hud");
    let log = root.join("transcript.jsonl");
    fs::write(
        &log,
        concat!(
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","model":"gemini-4-carbon-high","input_tokens":100000,"cache_read_tokens":500000,"output_tokens":25000}"#,
            "\n",
            r#"{"step_index":2,"type":"PLANNER_RESPONSE","model":"gemini-4-neon","input_tokens":100000,"output_tokens":20000}"#,
            "\n"
        ),
    )?;
    fs::copy("examples/full-zh-hans.json", cfg.join("agy-hud.json"))?;
    let mut state = serde_json::json!({
        "conversation_id":"test-id","product":"antigravity","plan_tier":"Gemini Enterprise Plus",
        "email":"long-account@example.org","cost":null,"quota":null,"transcript_path":log,
        "cwd":"/some/absolute/path/to/repo","workspace":{"project_dir":"/some/absolute/path"},
        "model":{"id":"gemini-4-carbon-high"}
    });
    let render = |input: &Value| {
        let out = run_bin(&[], Some(input.to_string().as_bytes()), &home, &[]);
        assert!(out.status.success());
        strip_ansi(&String::from_utf8_lossy(&out.stdout))
    };
    for _ in 0..2 {
        let hud = render(&state);
        for part in [
            "Gemini Enterprise Plus · long-account@example.org",
            "/some/absolute/path/to/repo",
            "用量 —",
            "费用 ~$1.60",
            "今日 ~$1.60",
            "本周 ~$1.60",
        ] {
            assert!(hud.contains(part), "missing {part} in {hud}");
        }
    }
    state["cost"] = serde_json::json!({"total_cost_usd":0.7});
    let hud = render(&state);
    assert!(
        hud.contains("费用 $0.70") && hud.contains("今日 $0.70") && hud.contains("本周 $0.70"),
        "{hud}"
    );
    assert!(!hud.contains("~$"));
    fs::write(
        &log,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","model":"unknown","input_tokens":99000}"#,
    )?;
    state["cost"] = Value::Null;
    state["conversation_id"] = Value::from("unknown-session");
    let unknown = render(&state);
    assert!(
        !unknown.contains("~$") && unknown.contains("今日 $0.70"),
        "{unknown}"
    );
    fs::write(
        &log,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2020-01-01T00:00:00Z","model":"gemini-4-carbon-medium","input_tokens":1000000}"#,
    )?;
    state["conversation_id"] = Value::from("old-session");
    let historic = render(&state);
    assert!(
        historic.contains("费用 ~$4.00")
            && historic.contains("今日 $0.70")
            && historic.contains("本周 $0.70"),
        "{historic}"
    );
    fs::remove_dir_all(root)
}

#[test]
fn estimate_prices_tokens_with_configured_cost_rates() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("cost_rates");
    let log = root.join("transcript.jsonl");
    fs::write(
        &log,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","model":"gemini-4-carbon-high","input_tokens":1000000,"output_tokens":100000}"#,
    )?;
    let mut config: Value =
        serde_json::from_str(&fs::read_to_string("examples/full-zh-hans.json")?)?;
    config["display"]["costRates"] = serde_json::json!([]);
    fs::write(cfg.join("agy-hud.json"), config.to_string())?;
    let state = serde_json::json!({
        "conversation_id":"rates-session","product":"antigravity","cost":null,"quota":null,
        "transcript_path":log,"cwd":"/some/absolute/path/to/repo",
        "model":{"id":"gemini-4-carbon-high"}
    });
    let render = || {
        let out = run_bin(&[], Some(state.to_string().as_bytes()), &home, &[]);
        assert!(out.status.success());
        strip_ansi(&String::from_utf8_lossy(&out.stdout))
    };
    let set_rates = |rates: &str| {
        let pair = format!("display.costRates={rates}");
        let out = run_bin(&["set", &pair], None, &home, &[]);
        assert!(
            out.status.success(),
            "set {pair} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let unpriced = render();
    assert!(
        unpriced.contains("费用 —") && !unpriced.contains("~$"),
        "no configured rate must leave the estimate unavailable: {unpriced}"
    );

    // A rate for the base model also prices its effort variant: 1M * $2 + 0.1M * $10.
    set_rates(
        r#"[{"model":"Gemini 4 Carbon","input":2.0,"cacheRead":0.5,"output":10.0,"cacheCreation":2.5}]"#,
    );
    let base = render();
    assert!(base.contains("费用 ~$3.00"), "{base}");

    // An entry naming the variant itself wins over the base model: 1M * $5 + 0.1M * $20.
    set_rates(concat!(
        r#"[{"model":"Gemini 4 Carbon","input":2.0,"cacheRead":0.5,"output":10.0,"cacheCreation":2.5},"#,
        r#"{"model":"gemini-4-carbon-high","input":5.0,"cacheRead":0.5,"output":20.0,"cacheCreation":5.0}]"#
    ));
    let exact = render();
    assert!(exact.contains("费用 ~$7.00"), "{exact}");

    set_rates(
        r#"[{"model":"gemini-4-neon","input":3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75}]"#,
    );
    let other_model = render();
    assert!(
        other_model.contains("费用 —") && !other_model.contains("费用 ~$"),
        "a rate for another model must not price this session: {other_model}"
    );
    fs::remove_dir_all(root)
}

#[test]
fn malformed_cost_rates_are_rejected_by_set_and_dropped_on_load() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("cost_rates_invalid");
    let cfg_file = cfg.join("agy-hud.json");
    let valid = r#"display.costRates=[{"model":"gemini-4-neon","input":3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75}]"#;
    let accepted = run_bin(&["set", valid], None, &home, &[]);
    assert!(
        accepted.status.success(),
        "valid rates rejected: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    let saved = fs::read_to_string(&cfg_file)?;
    assert!(saved.contains("gemini-4-neon"), "{saved}");

    for (reason, rates) in [
        (
            "not an array",
            r#"{"model":"gemini-4-neon","input":3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75}"#,
        ),
        (
            "missing cacheCreation",
            r#"[{"model":"gemini-4-neon","input":3.0,"cacheRead":0.15,"output":15.0}]"#,
        ),
        (
            "negative price",
            r#"[{"model":"gemini-4-neon","input":-3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75}]"#,
        ),
        (
            "non-numeric price",
            r#"[{"model":"gemini-4-neon","input":"3.0","cacheRead":0.15,"output":15.0,"cacheCreation":3.75}]"#,
        ),
        (
            "unknown field",
            r#"[{"model":"gemini-4-neon","input":3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75,"currency":"EUR"}]"#,
        ),
        (
            "blank model",
            r#"[{"model":"  ","input":3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75}]"#,
        ),
        (
            "same model listed twice",
            concat!(
                r#"[{"model":"gemini-4-neon","input":3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75},"#,
                r#"{"model":"Gemini 4 Neon","input":1.0,"cacheRead":0.1,"output":5.0,"cacheCreation":1.25}]"#
            ),
        ),
    ] {
        let pair = format!("display.costRates={rates}");
        let out = run_bin(&["set", &pair], None, &home, &[]);
        assert!(!out.status.success(), "{reason} must be rejected");
        assert_eq!(
            fs::read_to_string(&cfg_file)?,
            saved,
            "{reason} must leave the config untouched"
        );
    }

    fs::write(
        &cfg_file,
        r#"{"display":{"estimateCost":true,"costRates":[{"model":"gemini-4-neon","input":-3.0,"cacheRead":0.15,"output":15.0,"cacheCreation":3.75}]}}"#,
    )?;
    let loaded = load_config_files(Some(&cfg_file), None);
    assert!(
        loaded
            .problems
            .iter()
            .any(|problem| problem.contains("display.costRates")),
        "invalid rates in the file must be reported: {:?}",
        loaded.problems
    );
    assert!(loaded.config.display.estimate_cost);
    assert!(loaded.config.display.cost_rates.is_empty());
    fs::remove_dir_all(root)
}

#[test]
fn doctor_rejects_unexpected_arguments() -> std::io::Result<()> {
    let (root, home, _) = temp_sandbox("doctor_args");
    for arg in ["--bad-option", "unexpected"] {
        let out = run_bin(&["doctor", arg], None, &home, &[]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("doctor"));
    }
    fs::remove_dir_all(root)
}

#[test]
fn install_backup_migrate_and_uninstall_roundtrip() {
    let (root, home, cfg) = temp_sandbox("install_rt");
    let settings_path = cfg.join("settings.json");

    // 1. Fresh install with --padding 1 --stack-with-default
    let out1 = run_bin(
        &["install", "--padding", "1", "--stack-with-default"],
        None,
        &home,
        &[],
    );
    assert!(
        out1.status.success(),
        "fresh install failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let s1: Value = serde_json::from_str(&fs::read_to_string(&settings_path).unwrap_or_default())
        .unwrap_or(Value::Null);
    assert_eq!(s1["statusLine"]["type"], "command");
    assert_eq!(s1["statusLine"]["enabled"], true);
    assert_eq!(s1["statusLine"]["padding"], 1);
    assert_eq!(s1["statusLine"]["stack_with_default"], true);
    assert!(
        s1["statusLine"]["command"]
            .as_str()
            .is_some_and(|c| c.contains("agy-hud"))
    );

    // 2. Third-party statusLine without --replace must fail with exit code 1
    let third_party = serde_json::json!({
        "theme": "dark",
        "statusLine": { "type": "command", "command": "/usr/local/bin/other-status" }
    });
    let _ = fs::write(
        &settings_path,
        serde_json::to_string_pretty(&third_party).unwrap_or_default(),
    );
    let out_refuse = run_bin(&["install"], None, &home, &[]);
    assert!(
        !out_refuse.status.success(),
        "install without --replace must refuse overwriting 3rd-party statusLine"
    );

    // 3. --replace --migrate-claude-hud backs up 3rd-party statusLine and migrates config
    let claude_cfg_dir = home.join(".claude").join("plugins").join("claude-hud");
    let _ = fs::create_dir_all(&claude_cfg_dir);
    let _ = fs::write(
        claude_cfg_dir.join("config.json"),
        r#"{"language":"zh-Hans","display":{"usagePace":true}}"#,
    );

    let out_rep = run_bin(
        &["install", "--replace", "--migrate-claude-hud"],
        None,
        &home,
        &[],
    );
    assert!(
        out_rep.status.success(),
        "replace install failed: {}",
        String::from_utf8_lossy(&out_rep.stderr)
    );
    assert!(
        cfg.join("agy-hud.backup.json").is_file(),
        "backup file must be created"
    );
    let migrated = fs::read_to_string(cfg.join("agy-hud.json")).unwrap_or_default();
    assert!(
        migrated.contains("zh-Hans"),
        "claude-hud config was not migrated: {migrated}"
    );

    // 4. uninstall restores original 3rd-party statusLine and preserves sibling keys ("theme": "dark")
    let out_un = run_bin(&["uninstall"], None, &home, &[]);
    assert!(out_un.status.success());
    let restored: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).unwrap_or_default())
            .unwrap_or(Value::Null);
    assert_eq!(restored["theme"], "dark");
    assert_eq!(
        restored["statusLine"]["command"],
        "/usr/local/bin/other-status"
    );
    assert!(
        !cfg.join("agy-hud.backup.json").exists(),
        "backup file should be cleaned up after restore"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn set_validates_persists_and_supports_undo() {
    let (root, home, cfg) = temp_sandbox("set_undo");
    let cfg_file = cfg.join("agy-hud.json");

    let out1 = run_bin(
        &[
            "set",
            "language=zh-Hans",
            "display.usagePace=true",
            "colors.context=#112233",
        ],
        None,
        &home,
        &[],
    );
    assert!(
        out1.status.success(),
        "valid set failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let v1: Value = serde_json::from_str(&fs::read_to_string(&cfg_file).unwrap_or_default())
        .unwrap_or(Value::Null);
    assert_eq!(v1["language"], "zh-Hans");
    assert_eq!(v1["display"]["usagePace"], true);
    assert_eq!(v1["colors"]["context"], "#112233");

    // Second change so we have a previous state to undo back to
    let out2 = run_bin(&["set", "language=pt-BR"], None, &home, &[]);
    assert!(out2.status.success());

    // Invalid value must return non-zero and leave pt-BR intact
    let out_bad = run_bin(&["set", "language=invalid_lang"], None, &home, &[]);
    assert!(
        !out_bad.status.success(),
        "invalid set must return exit code 1"
    );
    let v_after_bad: Value =
        serde_json::from_str(&fs::read_to_string(&cfg_file).unwrap_or_default())
            .unwrap_or(Value::Null);
    assert_eq!(v_after_bad["language"], "pt-BR");

    // Undo restores zh-Hans
    let out_undo = run_bin(&["set", "--undo"], None, &home, &[]);
    assert!(out_undo.status.success());
    let v_undone: Value = serde_json::from_str(&fs::read_to_string(&cfg_file).unwrap_or_default())
        .unwrap_or(Value::Null);
    assert_eq!(v_undone["language"], "zh-Hans");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn doctor_outputs_valid_json_and_redacts_secrets() {
    let (root, home, cfg) = temp_sandbox("doctor_sec");
    let leaky_settings = serde_json::json!({
        "statusLine": {
            "type": "command",
            "command": "agy-hud --extra-cmd 'curl -H \"Authorization: Bearer my_bearer_999\" https://x.io?key=secret_q_123&token=tok_abc' # sk-proj1234567890 ghp_pat987654321"
        }
    });
    let _ = fs::write(
        cfg.join("settings.json"),
        serde_json::to_string_pretty(&leaky_settings).unwrap_or_default(),
    );

    let out = run_bin(&["doctor"], None, &home, &[]);
    assert!(
        out.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let parsed: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("doctor must emit valid JSON ({e}): {text}"));
    assert!(parsed.is_object());

    for secret in [
        "my_bearer_999",
        "secret_q_123",
        "tok_abc",
        "sk-proj1234567890",
        "ghp_pat987654321",
    ] {
        assert!(
            !text.contains(secret),
            "doctor leaked secret '{secret}' in output: {text}"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn install_puts_the_binary_in_the_agy_directory_and_links_a_launcher() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("install_layout");
    let built = fs::read(env!("CARGO_BIN_EXE_agy-hud"))?;
    let installed = cfg.join("bin").join("agy-hud");
    let launcher = home.join(".local").join("bin").join("agy-hud");

    let out = run_bin(&["install", "--stack-with-default"], None, &home, &[]);
    assert!(
        out.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(&installed)?, built);
    assert_eq!(fs::read_link(&launcher)?, installed);
    let settings: Value = serde_json::from_str(&fs::read_to_string(cfg.join("settings.json"))?)?;
    assert_eq!(
        settings["statusLine"]["command"].as_str().map(Path::new),
        Some(installed.as_path())
    );

    // The launcher runs the installed copy, and installing again through it keeps both intact.
    let via_launcher = |args: &[&str]| {
        Command::new(&launcher)
            .args(args)
            .env("HOME", &home)
            .env("AGY_HUD_CONFIG_DIR", &cfg)
            .env("AGY_HUD_DATA_DIR", cfg.join("agy-hud-data"))
            .output()
    };
    let version = via_launcher(&["--version"])?;
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("agy-hud "));
    let again = via_launcher(&["install", "--stack-with-default"])?;
    assert!(
        again.status.success(),
        "install through the launcher failed: {}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_eq!(fs::read(&installed)?, built);
    assert_eq!(fs::read_link(&launcher)?, installed);

    let doctor: Value = serde_json::from_slice(&run_bin(&["doctor"], None, &home, &[]).stdout)?;
    assert_eq!(doctor["launcher"]["linked"], true);
    assert_eq!(doctor["remediation"], serde_json::json!([]));

    assert!(run_bin(&["uninstall"], None, &home, &[]).status.success());
    assert!(
        !installed.exists(),
        "uninstall must remove the installed binary"
    );
    assert!(
        fs::symlink_metadata(&launcher).is_err(),
        "uninstall must remove the launcher"
    );
    fs::remove_dir_all(root)
}

#[cfg(unix)]
#[test]
fn install_and_uninstall_leave_a_foreign_launcher_alone() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("install_foreign_launcher");
    let installed = cfg.join("bin").join("agy-hud");
    let launcher_dir = home.join(".local").join("bin");
    let launcher = launcher_dir.join("agy-hud");
    fs::create_dir_all(&launcher_dir)?;

    // An install refused over a third-party statusLine copies and links nothing.
    let settings = cfg.join("settings.json");
    fs::write(
        &settings,
        r#"{"statusLine":{"type":"command","command":"other-status"}}"#,
    )?;
    assert_eq!(
        run_bin(&["install"], None, &home, &[]).status.code(),
        Some(1)
    );
    assert!(!installed.exists() && fs::symlink_metadata(&launcher).is_err());
    fs::remove_file(&settings)?;

    for foreign_is_link in [false, true] {
        if foreign_is_link {
            std::os::unix::fs::symlink("/bin/sh", &launcher)?;
        } else {
            fs::write(&launcher, "#!/bin/sh\n")?;
        }
        let out = run_bin(&["install"], None, &home, &[]);
        let notes = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && notes.contains("left unchanged"),
            "install must succeed and report the foreign launcher: {notes}"
        );
        assert!(installed.is_file());
        let doctor: Value = serde_json::from_slice(&run_bin(&["doctor"], None, &home, &[]).stdout)?;
        assert_eq!(doctor["launcher"]["linked"], false);

        assert!(run_bin(&["uninstall"], None, &home, &[]).status.success());
        assert!(!installed.exists());
        if foreign_is_link {
            assert_eq!(fs::read_link(&launcher)?, Path::new("/bin/sh"));
        } else {
            assert_eq!(fs::read_to_string(&launcher)?, "#!/bin/sh\n");
        }
        fs::remove_file(&launcher)?;
    }
    fs::remove_dir_all(root)
}

#[test]
fn preview_never_exports_usage_but_live_render_does() -> std::io::Result<()> {
    let (root, home, cfg) = temp_sandbox("preview_snapshot");
    let snapshot = root.join("usage.json");
    let option = format!("display.externalUsageWritePath={}", snapshot.display());
    let demo = run_bin(&["preview", "--set", &option], None, &home, &[]);
    assert!(demo.status.success());
    assert!(!snapshot.exists());

    let config = serde_json::json!({"display":{"externalUsageWritePath":snapshot}});
    fs::write(cfg.join("agy-hud.json"), config.to_string())?;
    let state = r#"{"product":"antigravity","quota":{"gemini-5h":{"remaining_fraction":0.75,"reset_in_seconds":9000}}}"#;
    assert!(
        run_bin(&[], Some(state.as_bytes()), &home, &[])
            .status
            .success()
    );
    let live: Value = serde_json::from_slice(&fs::read(&snapshot)?)?;
    assert_eq!(live["five_hour"]["used_percentage"].as_f64(), Some(25.0));

    fs::write(&snapshot, "{}")?;
    for args in [&["preview", "--state", state][..], &["preview", "--last"]] {
        let out = run_bin(args, None, &home, &[]);
        assert!(out.status.success());
        assert_eq!(fs::read_to_string(&snapshot)?, "{}");
    }
    fs::remove_dir_all(root)
}

#[test]
fn preview_supports_inline_set_custom_state_and_last_heartbeat() {
    let (root, home, cfg) = temp_sandbox("preview_cli");
    let data_dir = cfg.join("agy-hud-data");

    // 1. Default preview with inline --set language=zh-Hans --width 90
    let out1 = run_bin(
        &["preview", "--set", "language=zh-Hans", "--width", "90"],
        None,
        &home,
        &[],
    );
    assert!(
        out1.status.success(),
        "preview failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let p1 = strip_ansi(&String::from_utf8_lossy(&out1.stdout));
    assert!(
        p1.contains("上下文"),
        "preview --set language=zh-Hans did not take effect: {p1}"
    );
    assert!(
        !cfg.join("agy-hud.json").exists(),
        "preview must not mutate disk config"
    );

    // 2. --last replays saved heartbeat
    let hb_stdin = StdinData {
        product: Some("antigravity".to_owned()),
        cwd: Some("/Users/dev/replay-target-repo".to_owned()),
        model: Some(ModelPayload {
            display_name: Some("Gemini 4 Neon".to_owned()),
            ..Default::default()
        }),
        ..Default::default()
    };
    write_heartbeat(
        &data_dir,
        &hb_stdin,
        &["cached".to_owned()],
        1_766_073_600_000,
    );
    let out_last = run_bin(&["preview", "--last"], None, &home, &[]);
    assert!(out_last.status.success());
    let p_last = strip_ansi(&String::from_utf8_lossy(&out_last.stdout));
    assert!(
        p_last.contains("Gemini 4 Neon") && p_last.contains("replay-target-repo"),
        "got: {p_last}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn report_masks_ascii_and_cjk_equiwidth_without_leaking_paths() {
    let (root, home, cfg) = temp_sandbox("report_mask");
    let data_dir = cfg.join("agy-hud-data");

    let _ = fs::write(
        cfg.join("agy-hud.json"),
        r#"{"display":{"customLine":"alice@quantfund.com","showSessionName":true}}"#,
    );
    let sensitive_stdin = StdinData {
        product: Some("antigravity".to_owned()),
        conversation_title: Some("核心Alpha策略回测".to_owned()),
        cwd: Some("/Users/alice/量化机密/secret-alpha".to_owned()),
        workspace: Some(WorkspacePayload {
            branch: Some("feat/绝密因子".to_owned()),
            ..Default::default()
        }),
        model: Some(ModelPayload {
            display_name: Some("Gemini 4 Carbon".to_owned()),
            ..Default::default()
        }),
        ..Default::default()
    };
    write_heartbeat(
        &data_dir,
        &sensitive_stdin,
        &["line".to_owned()],
        1_766_073_600_000,
    );

    let out = run_bin(
        &["report", "--note", "测试备注", "--expect", "bars align"],
        None,
        &home,
        &[],
    );
    assert!(
        out.status.success(),
        "report failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let raw = String::from_utf8_lossy(&out.stdout);
    let parsed: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("report must be valid JSON ({e}): {raw}"));
    assert_eq!(parsed["note"], "测试备注");

    for forbidden in [
        "alice",
        "quantfund",
        "量化机密",
        "secret-alpha",
        "绝密因子",
        "核心Alpha",
    ] {
        assert!(
            !raw.contains(forbidden),
            "report leaked sensitive token '{forbidden}': {raw}"
        );
    }
    assert!(
        raw.contains('全'),
        "CJK wide characters in masked paths/titles must map to '全': {raw}"
    );
    assert!(
        raw.contains('/'),
        "masked paths should preserve '/' hierarchy skeleton: {raw}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn daily_and_weekly_cost_ledger_rolls_over_cleanly() {
    let (root, _, cfg) = temp_sandbox("ledger_roll");
    let data_dir = cfg.join("agy-hud-data");
    let day1_ms = 1_766_020_000_000i64; // Day 1
    let seven_day_reset = day1_ms + 5 * 86_400_000;

    let mut s = StdinData {
        session_id: Some("sess-alpha".to_owned()),
        cost: Some(CostPayload {
            total_usd: Some(0.40),
            ..Default::default()
        }),
        ..Default::default()
    };

    let t1 = get_cost_totals(
        &s,
        false,
        Some(seven_day_reset),
        WeeklyCostPeriod::Quota,
        &data_dir,
        day1_ms,
    )
    .unwrap_or_default();
    assert!((t1.today_usd - 0.40).abs() < 1e-6);

    // Same session grows to $1.00 on Day 1
    if let Some(c) = &mut s.cost {
        c.total_usd = Some(1.00);
    }
    let t2 = get_cost_totals(
        &s,
        false,
        Some(seven_day_reset),
        WeeklyCostPeriod::Quota,
        &data_dir,
        day1_ms + 60_000,
    )
    .unwrap_or_default();
    assert!((t2.today_usd - 1.00).abs() < 1e-6);
    assert!((t2.week_usd.unwrap_or(0.0) - 1.00).abs() < 1e-6);

    // Roll over to Day 2 (+25 hours, within 24h? Wait: +20 hours crosses local midnight or use +23h;
    // Let's step +18 hours then +10 hours so session stays active < 24h idle while crossing midnight!)
    let mid_ms = day1_ms + 14 * 3_600_000;
    let _ = get_cost_totals(
        &s,
        false,
        Some(seven_day_reset),
        WeeklyCostPeriod::Quota,
        &data_dir,
        mid_ms,
    );

    let day2_ms = day1_ms + 26 * 3_600_000; // Definitely next calendar day, only 12h after mid_ms!
    if let Some(c) = &mut s.cost {
        c.total_usd = Some(1.35);
    }
    let t3 = get_cost_totals(
        &s,
        false,
        Some(seven_day_reset),
        WeeklyCostPeriod::Quota,
        &data_dir,
        day2_ms,
    )
    .unwrap_or_default();
    assert!(
        (t3.today_usd - 0.35).abs() < 1e-6,
        "Day 2 today_usd should be delta 0.35, got {}",
        t3.today_usd
    );
    assert!(
        (t3.week_usd.unwrap_or(0.0) - 1.35).abs() < 1e-6,
        "Week total should remain 1.35, got {:?}",
        t3.week_usd
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugin_manifest_skill_and_examples_are_valid() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // 1. Validate plugin.json conforms strictly to Antigravity native plugin manifest spec
    let plugin_raw = fs::read_to_string(manifest_dir.join("plugin.json")).unwrap_or_default();
    let plugin_val: Value = serde_json::from_str(&plugin_raw).unwrap_or(Value::Null);
    let obj = plugin_val
        .as_object()
        .unwrap_or_else(|| panic!("plugin.json must be a JSON object"));
    const ALLOWED_PLUGIN_KEYS: &[&str] = &["name", "author", "homepage", "repository", "disabled"];
    for key in obj.keys() {
        assert!(
            ALLOWED_PLUGIN_KEYS.contains(&key.as_str()),
            "unsupported or non-native key '{key}' in plugin.json"
        );
    }
    assert_eq!(obj.get("name").and_then(Value::as_str), Some("agy-hud"));

    // 2. Validate skills/hud/SKILL.md exists with proper YAML frontmatter and subcommand guidance
    let skill_path = manifest_dir.join("skills").join("hud").join("SKILL.md");
    assert!(skill_path.is_file(), "skills/hud/SKILL.md must exist");
    let skill_text = fs::read_to_string(&skill_path).unwrap_or_default();
    assert!(
        skill_text.starts_with("---\n"),
        "SKILL.md must start with YAML frontmatter"
    );
    assert!(skill_text.contains("name: hud"));
    assert!(skill_text.contains("agy-hud install") && skill_text.contains("agy-hud doctor"));

    // 3. Validate example configurations pass 100% strict schema validation
    for ex_name in ["minimal-en.json", "full-zh-hans.json"] {
        let ex_path = manifest_dir.join("examples").join(ex_name);
        assert!(
            ex_path.is_file(),
            "missing example config {}",
            ex_path.display()
        );
        let loaded = load_config_files(Some(&ex_path), None);
        assert!(
            loaded.problems.is_empty(),
            "example {ex_name} had validation errors: {:?}",
            loaded.problems
        );
    }
}
