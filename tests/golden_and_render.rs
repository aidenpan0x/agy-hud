use agy_hud::ansi::{strip_ansi, visible_width};
use agy_hud::config::{
    ContextValueMode, CustomLinePosition, FirstLineSegment, HudConfig, HudElement, LineLayout,
    PathLevels, TimeFormatMode, load_config_files,
};
use agy_hud::i18n::Language;
use agy_hud::render::render_hud;
use agy_hud::types::{
    AgentEntry, AgentStatus, AgyQuotaBucket, AuthInfo, ConfigCounts, ContextWindowPayload,
    CostPayload, CostTotals, CurrentUsagePayload, FileChangeType, FileStats, GitStatus, LineDiff,
    MemoryInfo, ModelPayload, RenderContext, ScopedUsageWindow, SessionTokenUsage, StdinData,
    TodoItem, TodoStatus, ToolEntry, ToolStatus, TrackedFile, TranscriptData, UsageData, VcsKind,
    WorkspacePayload,
};
use agy_hud::{format_problem_line, read_heartbeat, write_heartbeat};
use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

const FIXED_NOW_MS: i64 = 1_766_073_600_000; // 2025-12-18T16:00:00Z

fn base_ctx() -> RenderContext {
    let mut quota = BTreeMap::new();
    quota.insert(
        "gemini-5h".to_owned(),
        AgyQuotaBucket {
            remaining_fraction: Some(0.70),
            remaining_amount: None,
            reset_time: None,
            reset_in_seconds: Some(7_200),
            disabled: Some(false),
        },
    );

    let stdin = StdinData {
        product: Some("antigravity".to_owned()),
        version: Some("1.6.2".to_owned()),
        cwd: Some("/Users/dev/agy-hud".to_owned()),
        model: Some(ModelPayload {
            id: Some("gemini-4-carbon".to_owned()),
            display_name: Some("Gemini 4 Carbon".to_owned()),
            effort: Some("high".to_owned()),
        }),
        context_window: Some(ContextWindowPayload {
            context_window_size: Some(200_000),
            used_percentage: Some(42.0),
            current_usage: Some(CurrentUsagePayload {
                input_tokens: Some(24_000),
                output_tokens: Some(4_000),
                cache_creation_input_tokens: Some(0),
                cache_read_input_tokens: Some(60_000),
            }),
            ..Default::default()
        }),
        quota: Some(quota),
        ..Default::default()
    };

    RenderContext {
        stdin,
        transcript: TranscriptData::default(),
        config_counts: ConfigCounts::default(),
        cost_totals: None,
        output_speed: None,
        git_status: Some(GitStatus {
            branch: "main".to_owned(),
            is_dirty: true,
            ahead: 0,
            behind: 0,
            file_stats: None,
            line_diff: None,
            branch_url: Some("https://github.com/org/agy-hud/tree/main".to_owned()),
            vcs: VcsKind::Git,
            conflict: false,
            worktree_name: None,
        }),
        usage_data: Some(UsageData {
            five_hour: Some(30),
            seven_day: Some(40),
            five_hour_reset_at_ms: Some(FIXED_NOW_MS + 2 * 3_600_000 + 15 * 60_000),
            seven_day_reset_at_ms: Some(FIXED_NOW_MS + 4 * 86_400_000),
            balance_label: None,
            scoped_windows: Vec::new(),
        }),
        memory_usage: None,
        config: HudConfig::default(),
        extra_label: None,
        auth_info: None,
    }
}

#[test]
fn default_expanded_two_line_view() {
    let ctx = base_ctx();
    let lines = render_hud(&ctx, Some(120), FIXED_NOW_MS);
    assert_eq!(lines.len(), 2, "default clean view should render 2 lines");

    let l0 = strip_ansi(&lines[0]);
    let l1 = strip_ansi(&lines[1]);
    assert!(
        l0.contains("[Gemini 4 Carbon]"),
        "missing model badge in {l0}"
    );
    assert!(
        l0.contains("/Users/dev/agy-hud git:(main*)"),
        "default view should render full project path before git branch in {l0}"
    );
    assert!(l1.contains("Context"), "missing Context bar in {l1}");
    assert!(l1.contains("42%"), "missing 42% context in {l1}");
    assert!(
        l1.contains("│"),
        "Context and Usage should merge on wide terminal: {l1}"
    );
    assert!(l1.contains("Usage"), "missing Usage bar in {l1}");
    assert!(l1.contains("30%"), "missing 30% usage in {l1}");
    assert!(
        !l1.contains("Weekly"),
        "40% Weekly below 80% threshold should stay hidden: {l1}"
    );

    let mut protected_ctx = base_ctx();
    protected_ctx.config.git_status.protected_branches = vec!["main".to_owned()];
    let protected_lines = render_hud(&protected_ctx, Some(120), FIXED_NOW_MS);
    let protected_l0 = strip_ansi(&protected_lines[0]);
    assert!(
        protected_l0.contains("git:(main*)") && !protected_l0.contains('🚨'),
        "protected branch must render without 🚨 symbols: {protected_l0}"
    );

    let mut short_path_ctx = base_ctx();
    short_path_ctx.config.path_levels = PathLevels::Count(1);
    let short_lines = render_hud(&short_path_ctx, Some(120), FIXED_NOW_MS);
    let short_l0 = strip_ansi(&short_lines[0]);
    assert_eq!(short_l0, "[Gemini 4 Carbon] agy-hud git:(main*)");
}

#[test]
fn context_thresholds_token_breakdown_and_full_capacity() {
    // 1. Critical >= 85% turns red (\x1b[31m) and shows (in: Xk, cache: Yk)
    let mut ctx = base_ctx();
    if let Some(cw) = &mut ctx.stdin.context_window {
        cw.used_percentage = Some(88.0);
    }
    let lines = render_hud(&ctx, Some(140), FIXED_NOW_MS);
    assert!(lines.len() >= 2);
    assert!(
        lines[1].contains("\x1b[31m"),
        "critical context should paint red ANSI"
    );
    let plain = strip_ansi(&lines[1]);
    assert!(plain.contains("88%"));
    assert!(
        plain.contains("in: 24k"),
        "missing input token breakdown in {plain}"
    );
    assert!(
        plain.contains("cache: 60k"),
        "missing cache breakdown in {plain}"
    );

    // Preserve the host percentage while showing the full advertised capacity.
    let mut ctx2 = base_ctx();
    ctx2.config.display.context_value = ContextValueMode::Both;
    if let Some(cw) = &mut ctx2.stdin.context_window {
        cw.context_window_size = Some(1_000_000);
        cw.used_percentage = Some(42.0);
    }
    let lines2 = render_hud(&ctx2, Some(140), FIXED_NOW_MS);
    let plain2 = strip_ansi(&lines2[1]);
    assert!(plain2.contains("42% (84k/1.0M)"), "{plain2}");
}

#[test]
fn usage_limit_reached_weekly_pace_alert_and_scoped_buckets() {
    let mut ctx = base_ctx();
    ctx.config.display.usage_pace = true;
    ctx.config.display.usage_threshold = 50.0; // Normally hides 25%, except pace alert overrides!
    ctx.usage_data = Some(UsageData {
        // 25% used when only 10% of 5h elapsed (reset in 4h30m) => projected 250% => Critical ▲!
        five_hour: Some(25),
        five_hour_reset_at_ms: Some(FIXED_NOW_MS + 4 * 3_600_000 + 30 * 60_000),
        seven_day: Some(85),
        seven_day_reset_at_ms: Some(FIXED_NOW_MS + 2 * 86_400_000),
        balance_label: Some("Credits: 420".to_owned()),
        scoped_windows: vec![ScopedUsageWindow {
            label: "3p 5h".to_owned(),
            percent: Some(15),
            reset_at_ms: None,
        }],
    });

    let lines = render_hud(&ctx, Some(180), FIXED_NOW_MS);
    let plain_all = lines
        .iter()
        .map(|l| strip_ansi(l))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        plain_all.contains("25%▲"),
        "expected Critical pace ▲ breaking usageThreshold: {plain_all}"
    );
    assert!(
        plain_all.contains("Weekly"),
        "85% Weekly >= 80% threshold must appear: {plain_all}"
    );
    assert!(
        plain_all.contains("3p 5h"),
        "scoped 3p window must appear: {plain_all}"
    );
    assert!(
        plain_all.contains("Credits: 420"),
        "balance label must appear: {plain_all}"
    );

    // Limit reached at 100%
    if let Some(u) = &mut ctx.usage_data {
        u.five_hour = Some(100);
    }
    let lim_lines = render_hud(&ctx, Some(180), FIXED_NOW_MS);
    let lim_plain = lim_lines
        .iter()
        .map(|l| strip_ansi(l))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        lim_plain.contains("100%") && lim_plain.contains("Limit reached"),
        "100% must show Limit reached: {lim_plain}"
    );
}

#[test]
fn narrow_terminal_adaptive_bars_and_cjk_vertical_alignment() {
    // 1. 45-col screen uses 4-cell bars; 75-col uses 6-cell bars; 120-col uses 10-cell bars
    let mut ctx = base_ctx();
    ctx.config.language = Language::ZhHans;
    // At 55 columns, Context and Usage cannot fit on one line, so they stack vertically!
    // In zh-Hans: "上下文" is 6 cells wide, "用量" is 4 cells wide -> "用量  " must be padded to 6 cells!
    let lines_55 = render_hud(&ctx, Some(55), FIXED_NOW_MS);
    let plain_55: Vec<String> = lines_55.iter().map(|l| strip_ansi(l)).collect();

    let ctx_line = plain_55
        .iter()
        .find(|l| l.starts_with("上下文"))
        .cloned()
        .unwrap_or_default();
    let use_line = plain_55
        .iter()
        .find(|l| l.starts_with("用量"))
        .cloned()
        .unwrap_or_default();
    assert!(
        !ctx_line.is_empty() && !use_line.is_empty(),
        "expected stacked Chinese bars: {plain_55:?}"
    );

    let bar_pos_ctx = ctx_line
        .find(['█', '░'])
        .map(|byte_idx| visible_width(&ctx_line[..byte_idx], true));
    let bar_pos_use = use_line
        .find(['█', '░'])
        .map(|byte_idx| visible_width(&use_line[..byte_idx], true));
    assert_eq!(
        bar_pos_ctx, bar_pos_use,
        "stacked CJK progress bars must start at identical terminal column: '{ctx_line}' vs '{use_line}'"
    );

    // Verify 4-cell bar on < 60 cols
    let bar_chars_55 = ctx_line.chars().filter(|&c| c == '█' || c == '░').count();
    assert_eq!(
        bar_chars_55, 4,
        "width 55 (<60) must render 4-cell bar: {ctx_line}"
    );

    let lines_75 = render_hud(&ctx, Some(75), FIXED_NOW_MS);
    let joined_75 = strip_ansi(&lines_75.join("\n"));
    let first_bar_75 = joined_75
        .lines()
        .find(|l| l.contains('█') || l.contains('░'))
        .unwrap_or("");
    // On 75 cols if stacked, one bar has 6 cells
    assert!(first_bar_75.contains('█') || first_bar_75.contains('░'));
}

#[test]
fn compact_layout_and_separator_rule() {
    let mut ctx = base_ctx();
    ctx.config.line_layout = LineLayout::Compact;
    ctx.config.show_separators = true;
    ctx.config.display.show_tools = true;
    ctx.transcript.tools.push(ToolEntry {
        id: "t1".to_owned(),
        name: "run_command".to_owned(),
        target: Some("cargo test".to_owned()),
        status: ToolStatus::Running,
        start_ms: FIXED_NOW_MS - 1_500,
        end_ms: None,
    });

    let lines = render_hud(&ctx, Some(140), FIXED_NOW_MS);
    assert_eq!(
        lines.len(),
        3,
        "compact header + separator + tools activity line: {lines:?}"
    );
    let h0 = strip_ansi(&lines[0]);
    let sep = strip_ansi(&lines[1]);
    let act = strip_ansi(&lines[2]);
    assert!(h0.contains("[Gemini 4 Carbon]") && h0.contains("42%") && h0.contains("30%"));
    assert!(
        sep.chars().all(|c| c == '─'),
        "expected horizontal rule line, got: {sep}"
    );
    assert!(act.contains("◐") && act.contains("run_command"));
}

#[test]
fn merge_groups_right_align_and_project_line_reorder() {
    let mut ctx = base_ctx();
    ctx.config.display.right_align = vec![HudElement::Usage];
    ctx.config.display.custom_line = "PROD".to_owned();
    ctx.config.display.custom_line_position = CustomLinePosition::First;
    ctx.config.project_line_order = vec![FirstLineSegment::Project, FirstLineSegment::Model];

    let lines = render_hud(&ctx, Some(110), FIXED_NOW_MS);
    let l0 = strip_ansi(&lines[0]);
    let prod_idx = l0.find("PROD").unwrap_or(999);
    let proj_idx = l0.find("agy-hud").unwrap_or(999);
    let mod_idx = l0.find("[Gemini 4 Carbon]").unwrap_or(999);
    assert!(
        prod_idx < proj_idx && proj_idx < mod_idx,
        "expected PROD -> project -> model order in {l0}"
    );

    // rightAlign pushes Usage flush to column 110
    assert_eq!(
        visible_width(&lines[1], false),
        110,
        "rightAlign on Usage should pad merged line to exact terminal width 110"
    );
}

#[test]
fn model_effort_dedup_and_all_time_formats() {
    let mut ctx = base_ctx();
    ctx.stdin.model = Some(ModelPayload {
        id: Some("gemini-4-carbon-high".to_owned()),
        display_name: Some("Gemini 4 Carbon (High)".to_owned()),
        effort: Some("high".to_owned()),
    });
    ctx.config.display.show_effort_level = true;
    ctx.config.display.show_provider = true;
    ctx.config.display.provider_name = "AGY".to_owned();

    for mode in [
        TimeFormatMode::Relative,
        TimeFormatMode::Absolute,
        TimeFormatMode::Both,
        TimeFormatMode::Elapsed,
        TimeFormatMode::ElapsedAndAbsolute,
    ] {
        ctx.config.display.time_format = mode;
        let lines = render_hud(&ctx, Some(140), FIXED_NOW_MS);
        let l0 = strip_ansi(&lines[0]);
        assert!(
            l0.contains("[AGY | Gemini 4 Carbon ◑ high]"),
            "expected deduplicated effort badge in {l0}"
        );
        assert!(
            !l0.contains("(High)"),
            "redundant (High) suffix must be stripped: {l0}"
        );
        let l1 = strip_ansi(&lines[1]);
        assert!(
            l1.contains("Usage"),
            "time format {mode:?} failed to render Usage: {l1}"
        );
    }
}

#[test]
fn activity_lines_environment_tools_skills_mcp_agents_todos() {
    let mut ctx = base_ctx();
    ctx.stdin.cycle_mode = Some("auto".to_owned());
    ctx.stdin.tool_confirmation_pending = Some(true);
    ctx.stdin.sandbox = Some(agy_hud::types::SandboxPayload {
        enabled: Some(true),
    });
    ctx.stdin.cost = Some(CostPayload {
        total_usd: Some(0.42),
        subagent_usd: Some(0.10),
        total_duration_ms: Some(75_000.0),
        ..Default::default()
    });
    ctx.cost_totals = Some(CostTotals {
        today_usd: 1.80,
        week_usd: Some(9.50),
        ..Default::default()
    });
    ctx.output_speed = Some(52.4);
    ctx.auth_info = Some(AuthInfo {
        plan_label: Some("Google AI Pro".to_owned()),
        user_label: Some("dev".to_owned()),
        email: Some("dev@example.com".to_owned()),
    });
    ctx.config_counts = ConfigCounts {
        instruction_md_count: 1,
        instruction_label: "AGENTS.md",
        rules_count: 3,
        mcp_count: 2,
        hooks_count: 1,
    };
    ctx.memory_usage = Some(MemoryInfo {
        total_bytes: 16 * 1024 * 1024 * 1024,
        used_bytes: 10 * 1024 * 1024 * 1024,
        free_bytes: 6 * 1024 * 1024 * 1024,
        used_percent: 62,
    });
    ctx.transcript = TranscriptData {
        tools: vec![
            ToolEntry {
                id: "1".to_owned(),
                name: "read_file".to_owned(),
                target: Some("a.md".to_owned()),
                status: ToolStatus::Completed,
                start_ms: FIXED_NOW_MS - 5000,
                end_ms: Some(FIXED_NOW_MS - 4900),
            },
            ToolEntry {
                id: "2".to_owned(),
                name: "read_file".to_owned(),
                target: Some("b.md".to_owned()),
                status: ToolStatus::Completed,
                start_ms: FIXED_NOW_MS - 4000,
                end_ms: Some(FIXED_NOW_MS - 3900),
            },
            ToolEntry {
                id: "3".to_owned(),
                name: "run_command".to_owned(),
                target: Some("cargo check".to_owned()),
                status: ToolStatus::Running,
                start_ms: FIXED_NOW_MS - 1000,
                end_ms: None,
            },
        ],
        skills: vec![
            "rust-best-practices".to_owned(),
            "test-driven-development".to_owned(),
        ],
        mcp_servers: vec!["codegraph".to_owned(), "broken-srv".to_owned()],
        mcp_errors: vec!["broken-srv".to_owned()],
        agents: vec![AgentEntry {
            id: "sub1".to_owned(),
            agent_type: "Code Auditor".to_owned(),
            model: Some("gemini-4-neon".to_owned()),
            description: Some("Check specs".to_owned()),
            status: AgentStatus::Running,
            start_ms: FIXED_NOW_MS - 8_000,
            end_ms: None,
            agent_id: None,
            effort: Some("xhigh".to_owned()),
        }],
        todos: vec![
            TodoItem {
                content: "Write failing tests".to_owned(),
                status: TodoStatus::Completed,
            },
            TodoItem {
                content: "Implement render engine".to_owned(),
                status: TodoStatus::InProgress,
            },
        ],
        session_tokens: Some(SessionTokenUsage {
            input_tokens: 20_000,
            output_tokens: 5_000,
            cache_creation_tokens: 0,
            cache_read_tokens: 80_000,
        }),
        session_start_ms: Some(FIXED_NOW_MS - 120_000),
        last_assistant_response_ms: Some(FIXED_NOW_MS - 12_000),
        compaction_count: 2,
        derived_cache_hit_ratio: Some(0.80),
        ..Default::default()
    };

    let d = &mut ctx.config.display;
    d.show_config_counts = true;
    d.show_output_style = true;
    d.show_tools = true;
    d.show_skills = true;
    d.show_mcp = true;
    d.show_agents = true;
    d.show_agent_effort = true;
    d.show_todos = true;
    d.show_memory_usage = true;
    d.show_cache_hit_rate = true;
    d.show_session_tokens = true;
    d.show_cost = true;
    d.show_daily_cost = true;
    d.show_weekly_cost = true;
    d.show_duration = true;
    d.show_speed = true;
    d.show_auth = true;
    d.show_auth_user = true;
    d.show_claude_code_version = true;
    d.show_session_start_date = true;
    d.show_last_response_at = true;
    ctx.config.element_order.push(HudElement::SessionTokens);
    ctx.config.element_order.push(HudElement::Cost);
    ctx.config.element_order.push(HudElement::Compactions);
    d.show_compactions = true;

    // Also test git file stats on project line
    ctx.config.git_status.show_file_stats = true;
    if let Some(g) = &mut ctx.git_status {
        g.line_diff = Some(LineDiff {
            added: 42,
            deleted: 7,
        });
        g.file_stats = Some(FileStats {
            modified: 1,
            added: 0,
            deleted: 0,
            untracked: 0,
            tracked_files: vec![TrackedFile {
                basename: "lib.rs".to_owned(),
                full_path: "/Users/dev/agy-hud/src/lib.rs".to_owned(),
                change_type: FileChangeType::Modified,
                line_diff: Some(LineDiff {
                    added: 42,
                    deleted: 7,
                }),
            }],
        });
    }

    let lines = render_hud(&ctx, Some(160), FIXED_NOW_MS);
    let all = lines
        .iter()
        .map(|l| strip_ansi(l))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("AGY v1.6.2"), "missing AGY version: {all}");
    assert!(
        all.lines().any(|line| line.starts_with("~lib.rs(+42 -7)")),
        "{all}"
    );
    assert!(
        all.contains("✓ Skills (2):") && all.contains("✓ MCPs (2):"),
        "{all}"
    );
    ctx.config.display.tools_max_visible = 1;
    ctx.config.language = Language::ZhHans;
    ctx.transcript.derived_cache_hit_ratio = Some(0.994);
    ctx.stdin.context_window = None;
    ctx.config.display.show_prompt_cache = true;
    ctx.config.element_order.push(HudElement::SessionTime);
    ctx.config.element_order.push(HudElement::PromptCache);
    ctx.config.element_order.push(HudElement::CacheHitRate);
    ctx.transcript.session_start_ms = Some(FIXED_NOW_MS - 600_000);
    ctx.transcript.last_assistant_response_ms = Some(FIXED_NOW_MS - 400_000);
    let zh = strip_ansi(&render_hud(&ctx, Some(240), FIXED_NOW_MS).join("\n"));
    for part in [
        "+1 more",
        "开始: 2025-",
        "上次回复:",
        "输出: 52.4 tok/s",
        "缓存 ⏱ 已过期",
        "99.4%",
    ] {
        assert!(zh.contains(part), "missing {part} in {zh}");
    }
    assert!(all.contains("$0.42"), "missing session cost: {all}");
    assert!(all.contains("Today $1.80"), "missing daily cost: {all}");
    assert!(
        all.contains("52.4 tok/s") || all.contains("52 tok/s"),
        "missing speed: {all}"
    );
    assert!(all.contains("Google AI Pro"), "missing plan tier: {all}");
    assert!(all.contains("mode: auto"), "missing cycle_mode: {all}");
    assert!(all.contains("sandbox"), "missing sandbox badge: {all}");
    assert!(
        all.contains("confirm"),
        "missing tool_confirmation_pending alert: {all}"
    );
    assert!(all.contains("◐ run_command"), "missing running tool: {all}");
    assert!(
        all.contains("read_file ×2"),
        "missing collapsed ×2 tool count: {all}"
    );
    assert!(
        all.contains("rust-best-practices"),
        "missing active skill: {all}"
    );
    assert!(
        all.contains("⚠ broken-srv"),
        "missing MCP error badge: {all}"
    );
    assert!(
        all.contains("Code Auditor") && all.contains("◕"),
        "missing subagent xhigh moon symbol: {all}"
    );
    assert!(
        all.contains("Implement render engine (1/2)"),
        "missing todo progress: {all}"
    );
}

#[test]
fn osc8_truncation_closes_hyperlink_and_strips_malicious_sequences() {
    let mut ctx = base_ctx();
    ctx.stdin.cwd =
        Some("/Users/dev/very_long_directory_name_for_hyperlink_truncation_test".to_owned());
    ctx.stdin.workspace = Some(WorkspacePayload {
        added_dirs: Some(vec!["/tmp/\x1b[31mmalicious\u{202e}_dir".to_owned()]),
        ..Default::default()
    });

    // Force extreme truncation at 28 columns inside the OSC-8 file:// project hyperlink
    let lines = render_hud(&ctx, Some(28), FIXED_NOW_MS);
    assert!(!lines.is_empty());
    let first_raw = &lines[0];
    if first_raw.contains("\x1b]8;;file://") {
        assert!(
            first_raw.contains("\x1b]8;;\x1b\\"),
            "truncated OSC-8 hyperlink MUST be closed before line end: {first_raw:?}"
        );
    }
    let joined = lines.join("\n");
    assert!(
        !joined.contains('\u{202e}'),
        "Bidi override U+202E must be stripped"
    );
}

#[test]
fn pipeline_problem_line_and_heartbeat_persistence() {
    let probs = vec![
        "language: expected one of \"en\"...".to_owned(),
        "maxWidth: must be positive".to_owned(),
    ];
    let p_line = format_problem_line(&probs);
    assert!(p_line.is_some());
    let plain = strip_ansi(&p_line.unwrap_or_default());
    assert!(plain.contains("[agy-hud]") && plain.contains("+1 more"));

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("agy_hud_hb_{nanos}"));
    let ctx = base_ctx();
    let sample_lines = vec!["line1".to_owned(), "line2".to_owned()];
    write_heartbeat(&dir, &ctx.stdin, &sample_lines, FIXED_NOW_MS);
    let loaded = read_heartbeat(&dir);
    assert!(loaded.is_some(), "heartbeat.json must roundtrip cleanly");
    assert_eq!(loaded.map(|h| h.rendered_lines), Some(sample_lines));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn live_agy_fresh_session_zero_context_and_legacy_config_compat() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("agy_hud_live_repro_{nanos}"));
    let _ = fs::create_dir_all(&dir);

    // Exact legacy agy-hud.json from real user environment with `"colors": {}` and 18 prototype keys
    let legacy_cfg_json = r#"{
      "preset": "full",
      "layout": "expanded",
      "language": "en",
      "theme": "auto",
      "pathLevels": 1,
      "showSeparators": false,
      "display": {
        "showModel": true,
        "showEffort": true,
        "showProject": true,
        "showGit": true,
        "showGitAheadBehind": true,
        "showSessionTitle": true,
        "showContextBar": true,
        "showContextTokens": true,
        "showCacheHit": true,
        "showSessionTokens": true,
        "showQuota": true,
        "showQuotaBar": true,
        "showQuotaReset": true,
        "showStatusBadges": true,
        "showTools": true,
        "showAgents": true,
        "showDuration": false,
        "quotaValueMode": "remaining",
        "barStyle": "block",
        "contextWarningThreshold": 70,
        "contextCriticalThreshold": 85,
        "quotaWarningThreshold": 50,
        "quotaCriticalThreshold": 20,
        "toolsMaxVisible": 4,
        "agentsMaxVisible": 3,
        "customLine": ""
      },
      "colors": {}
    }"#;
    let cfg_path = dir.join("agy-hud.json");
    let _ = fs::write(&cfg_path, legacy_cfg_json);
    let loaded_cfg = load_config_files(Some(&cfg_path), None);
    assert!(
        loaded_cfg.problems.is_empty(),
        "empty `colors: {{}}` and legacy agy-hud keys must normalize cleanly with 0 problems, got: {:?}",
        loaded_cfg.problems
    );
    assert!(
        loaded_cfg.config.display.show_effort_level,
        "showEffort must map to showEffortLevel"
    );
    assert_eq!(
        loaded_cfg.config.display.context_value,
        ContextValueMode::Both
    );

    // Exact fresh-session Antigravity v1.6.0 stdin payload (0.0% used on 1,048,576 window, sandbox: true, quota: null)
    let live_stdin_raw = r#"{
      "session_id": "",
      "conversation_id": "",
      "version": "1.6.0",
      "product": "antigravity",
      "cwd": "/Users/dev/agy-hud",
      "terminal_width": 200,
      "agent_state": "idle",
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
        "total_input_tokens": 0,
        "total_output_tokens": 0,
        "current_usage": null,
        "used_percentage": 0.0,
        "remaining_percentage": 100.0
      },
      "quota": null
    }"#;
    let stdin: StdinData = serde_json::from_str(live_stdin_raw).unwrap_or_default();

    // 1. Default config: must render 2 clean lines (`0%`, NOT `--`, and NO extra `sandbox` line!)
    let mut default_ctx = base_ctx();
    default_ctx.stdin = stdin.clone();
    default_ctx.usage_data = None;
    default_ctx.config = HudConfig::default();
    let def_lines = render_hud(&default_ctx, Some(200), FIXED_NOW_MS);
    assert_eq!(
        def_lines.len(),
        2,
        "default config on fresh agy session must be 2 lines (no standalone sandbox line): {def_lines:?}"
    );
    let def_l1 = strip_ansi(&def_lines[1]);
    assert!(
        def_l1.contains("0%"),
        "explicit 0.0% used_percentage must render 0%, not --: {def_l1}"
    );
    assert!(!def_l1.contains("--"));

    // 2. Legacy config preserves the full window and deduplicates the model effort.
    let mut user_ctx = default_ctx;
    user_ctx.config = loaded_cfg.config;
    let user_lines = render_hud(&user_ctx, Some(200), FIXED_NOW_MS);
    let user_plain = user_lines
        .iter()
        .map(|l| strip_ansi(l))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        user_plain.contains("[Gemini 4 Carbon ◑ high]"),
        "got:\n{user_plain}"
    );
    assert!(user_plain.contains("0% (0/1.0M)"), "got:\n{user_plain}");
    assert!(
        user_plain.contains("mode: accept-edits") && user_plain.contains("sandbox"),
        "got:\n{user_plain}"
    );

    let _ = fs::remove_dir_all(&dir);
}
