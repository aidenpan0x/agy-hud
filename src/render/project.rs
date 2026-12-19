use crate::ansi::paint;
use crate::config::{
    AddedDirsLayout, BranchOverflow, CustomLinePosition, FirstLineSegment, HudColorName,
    HudColorValue, LineLayout, PathLevels,
};
use crate::i18n::{MessageKey, t};
use crate::metrics::{format_auth_segment, format_usd, session_cost};
use crate::render::format_duration_short;
use crate::sanitize::{display_label, get_file_href, safe_hyperlink, sanitize_display_text};
use crate::stdin::{
    format_effort, format_model_name, get_provider_label, is_antigravity_payload,
    resolve_effort_level, resolve_model_name, stdin_text, strip_redundant_effort_suffix,
};
use crate::types::{AgentStatus, FileChangeType, GitStatus, OpenTaskKind, RenderContext, VcsKind};
use std::path::Path;

const DEFAULT_SEGMENTS: &[FirstLineSegment] = &[
    FirstLineSegment::Model,
    FirstLineSegment::Project,
    FirstLineSegment::Advisor,
    FirstLineSegment::SessionName,
    FirstLineSegment::Version,
    FirstLineSegment::Extra,
    FirstLineSegment::Duration,
    FirstLineSegment::Cost,
    FirstLineSegment::Speed,
    FirstLineSegment::Auth,
    FirstLineSegment::Compactions,
    FirstLineSegment::AgentCount,
    FirstLineSegment::WorkflowCount,
];

/// Build the ordered first-line header string for `Expanded` or `Compact` mode.
#[must_use]
pub fn render_project_line(ctx: &RenderContext, now_ms: i64) -> Option<String> {
    let order = ordered_first_line_segments(&ctx.config.project_line_order);
    let mut rendered: Vec<(FirstLineSegment, String)> = Vec::new();

    for seg in order {
        if let Some(piece) = render_first_line_segment(ctx, seg, now_ms)
            && !piece.is_empty()
        {
            rendered.push((seg, piece));
        }
    }

    let custom_badge = render_custom_badge(ctx);
    let mut out = String::new();

    if ctx.config.display.custom_line_position == CustomLinePosition::First
        && let Some(badge) = &custom_badge
    {
        out.push_str(badge);
    }

    for (idx, (seg, piece)) in rendered.iter().enumerate() {
        if !out.is_empty() {
            let prev_is_model = idx > 0 && rendered[idx - 1].0 == FirstLineSegment::Model;
            let sep = if prev_is_model && *seg == FirstLineSegment::Project {
                " "
            } else {
                " │ "
            };
            out.push_str(sep);
        }
        out.push_str(piece);
    }

    if ctx.config.display.custom_line_position == CustomLinePosition::Last
        && let Some(badge) = &custom_badge
    {
        if !out.is_empty() {
            out.push_str(" │ ");
        }
        out.push_str(badge);
    }

    (!out.is_empty()).then_some(out)
}

/// Render standalone `AddedDirs` line when `display.addedDirsLayout == "line"`.
#[must_use]
pub fn render_added_dirs_line(ctx: &RenderContext) -> Option<String> {
    if !ctx.config.display.show_added_dirs
        || ctx.config.display.added_dirs_layout != AddedDirsLayout::Line
    {
        return None;
    }
    let formatted = format_added_dirs(ctx)?;
    Some(paint(
        &ctx.config.colors.label,
        &format!("Added dirs: {formatted}"),
    ))
}

/// Render standalone `Cost` element string (reused in both first line and `HudElement::Cost`).
#[must_use]
pub fn render_cost_segment(ctx: &RenderContext) -> Option<String> {
    let d = &ctx.config.display;
    if !d.show_cost && !d.show_daily_cost && !d.show_weekly_cost {
        return None;
    }
    let lang = ctx.config.language;
    let mut parts = Vec::new();

    let amount = |usd, estimated| {
        let prefix = if estimated { "~" } else { "" };
        format!("{prefix}{}", format_usd(usd))
    };
    if d.show_cost
        && let Some(cost) = session_cost(&ctx.stdin, &ctx.transcript, d)
    {
        let mut s = format!(
            "{} {}",
            t(lang, MessageKey::LabelCost),
            amount(cost.usd, cost.estimated)
        );
        if let Some(sub) = ctx.stdin.cost.as_ref().and_then(|c| c.subagent_usd)
            && sub.is_finite()
            && sub > 0.0
        {
            s.push_str(&format!(" (sub: {})", format_usd(sub)));
        }
        parts.push(s);
    } else if d.show_cost && d.estimate_cost {
        parts.push(format!("{} —", t(lang, MessageKey::LabelCost)));
    }

    if let Some(totals) = &ctx.cost_totals {
        if d.show_daily_cost {
            parts.push(format!(
                "{} {}",
                t(lang, MessageKey::LabelToday),
                amount(totals.today_usd, totals.today_estimated)
            ));
        }
        if d.show_weekly_cost
            && let Some(week) = totals.week_usd
        {
            parts.push(format!(
                "{} {}",
                t(lang, MessageKey::LabelWeek),
                amount(week, totals.week_estimated)
            ));
        }
    }

    if parts.is_empty() {
        return None;
    }
    Some(paint(&ctx.config.colors.label, &parts.join(" │ ")))
}

/// Render standalone `Compactions` badge.
#[must_use]
pub fn render_compactions_segment(ctx: &RenderContext) -> Option<String> {
    if !ctx.config.display.show_compactions || ctx.transcript.compaction_count == 0 {
        return None;
    }
    let lbl = t(ctx.config.language, MessageKey::LabelCompactions);
    Some(paint(
        &ctx.config.colors.label,
        &format!("{lbl}: {}", ctx.transcript.compaction_count),
    ))
}

fn ordered_first_line_segments(configured: &[FirstLineSegment]) -> Vec<FirstLineSegment> {
    let mut out = Vec::with_capacity(DEFAULT_SEGMENTS.len());
    for &seg in configured {
        if !out.contains(&seg) {
            out.push(seg);
        }
    }
    for &seg in DEFAULT_SEGMENTS {
        if !out.contains(&seg) {
            out.push(seg);
        }
    }
    out
}

fn render_custom_badge(ctx: &RenderContext) -> Option<String> {
    let text = display_label(Some(&ctx.config.display.custom_line), 80, "");
    (!text.is_empty()).then(|| paint(&ctx.config.colors.custom, &text))
}

fn render_first_line_segment(
    ctx: &RenderContext,
    seg: FirstLineSegment,
    now_ms: i64,
) -> Option<String> {
    let d = &ctx.config.display;
    let lang = ctx.config.language;
    let label_col = &ctx.config.colors.label;

    match seg {
        FirstLineSegment::Model => render_model_badge(ctx),
        FirstLineSegment::Project => render_project_and_vcs(ctx),
        FirstLineSegment::Advisor => {
            if !d.show_advisor {
                return None;
            }
            let raw = if !d.advisor_override.trim().is_empty() {
                Some(d.advisor_override.as_str())
            } else {
                ctx.transcript
                    .advisor_model
                    .as_deref()
                    .or_else(|| ctx.stdin.agent.as_ref().and_then(|a| a.name.as_deref()))
            };
            let adv = stdin_text(raw, 48)?;
            Some(paint(
                label_col,
                &format!("{}: {adv}", t(lang, MessageKey::LabelAdvisor)),
            ))
        }
        FirstLineSegment::SessionName => {
            if !d.show_session_name {
                return None;
            }
            let raw = ctx
                .stdin
                .session_name
                .as_deref()
                .or(ctx.stdin.conversation_title.as_deref())
                .or(ctx.transcript.custom_title.as_deref());
            let title = stdin_text(raw, 40)?;
            Some(paint(label_col, &format!("\"{title}\"")))
        }
        FirstLineSegment::Version => {
            if !d.show_claude_code_version {
                return None;
            }
            let ver = stdin_text(ctx.stdin.version.as_deref(), 24)?;
            let prefix = if is_antigravity_payload(&ctx.stdin) {
                "AGY"
            } else {
                "CC"
            };
            let clean_ver = ver.strip_prefix('v').unwrap_or(&ver);
            Some(paint(label_col, &format!("{prefix} v{clean_ver}")))
        }
        FirstLineSegment::Extra => ctx
            .extra_label
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| paint(label_col, s)),
        FirstLineSegment::Duration => {
            if !d.show_duration {
                return None;
            }
            let dur_ms = ctx
                .stdin
                .cost
                .as_ref()
                .and_then(|c| c.total_duration_ms)
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v.round() as i64)
                .or_else(|| {
                    ctx.transcript
                        .session_start_ms
                        .map(|start| now_ms.saturating_sub(start))
                        .filter(|&ms| ms > 0)
                })?;
            Some(paint(
                label_col,
                &format!("⏱ {}", format_duration_short(dur_ms)),
            ))
        }
        FirstLineSegment::Cost => {
            if ctx.config.line_layout == LineLayout::Expanded
                && ctx
                    .config
                    .element_order
                    .contains(&crate::config::HudElement::Cost)
                && !ctx
                    .config
                    .project_line_order
                    .contains(&FirstLineSegment::Cost)
            {
                None
            } else {
                render_cost_segment(ctx)
            }
        }
        FirstLineSegment::Speed => {
            if !d.show_speed {
                return None;
            }
            let spd = ctx.output_speed.filter(|v| v.is_finite() && *v > 0.0)?;
            let unit = t(lang, MessageKey::FormatTokPerSec);
            Some(paint(
                label_col,
                &format!("{}: {spd:.1} {unit}", t(lang, MessageKey::FormatOut)),
            ))
        }
        FirstLineSegment::Auth => {
            format_auth_segment(ctx.auth_info.as_ref(), d).map(|s| paint(label_col, &s))
        }
        FirstLineSegment::Compactions => {
            if ctx.config.line_layout == LineLayout::Expanded
                && ctx
                    .config
                    .element_order
                    .contains(&crate::config::HudElement::Compactions)
                && !ctx
                    .config
                    .project_line_order
                    .contains(&FirstLineSegment::Compactions)
            {
                None
            } else {
                render_compactions_segment(ctx)
            }
        }
        FirstLineSegment::AgentCount => {
            if !d.show_agent_count {
                return None;
            }
            let running = ctx
                .transcript
                .agents
                .iter()
                .filter(|a| a.status == AgentStatus::Running)
                .count();
            (running > 0).then(|| {
                paint(
                    label_col,
                    &format!("{}: {running}", t(lang, MessageKey::LabelAgents)),
                )
            })
        }
        FirstLineSegment::WorkflowCount => {
            if !d.show_workflow_count {
                return None;
            }
            let wf = ctx
                .transcript
                .open_tasks
                .iter()
                .filter(|tk| tk.kind == OpenTaskKind::Workflow)
                .count()
                .max(ctx.stdin.task_count.unwrap_or(0));
            (wf > 0).then(|| {
                paint(
                    label_col,
                    &format!("{}: {wf}", t(lang, MessageKey::LabelWorkflows)),
                )
            })
        }
    }
}

fn render_model_badge(ctx: &RenderContext) -> Option<String> {
    let d = &ctx.config.display;
    if !d.show_model {
        return None;
    }
    let raw_name = resolve_model_name(&ctx.stdin, Some(&ctx.transcript), d.model_source);
    let effort = resolve_effort_level(&ctx.stdin, ctx.transcript.ultracode_active);

    let deduped = if d.show_effort_level {
        strip_redundant_effort_suffix(&raw_name, effort.as_ref().map(|e| e.level.as_str()))
    } else {
        raw_name
    };
    let model_text = format_model_name(&deduped, d.model_format, &d.model_override);

    let provider = if d.show_provider {
        let manual = display_label(Some(&d.provider_name), 32, "");
        if !manual.is_empty() {
            Some(manual)
        } else {
            get_provider_label(&ctx.stdin).map(ToOwned::to_owned)
        }
    } else {
        None
    };

    let mut inner = String::new();
    if let Some(prov) = provider {
        inner.push_str(&prov);
        inner.push_str(" | ");
    }
    inner.push_str(&sanitize_display_text(&model_text));

    if d.show_effort_level
        && let Some(eff) = &effort
    {
        let eff_str = format_effort(eff, d.effort_format);
        if !eff_str.is_empty() {
            inner.push(' ');
            inner.push_str(&eff_str);
        }
    }

    Some(paint(&ctx.config.colors.model, &format!("[{inner}]")))
}

fn render_project_and_vcs(ctx: &RenderContext) -> Option<String> {
    let mut parts = Vec::new();
    let d = &ctx.config.display;

    if d.show_project
        && let Some(cwd_str) = ctx.stdin.cwd.as_deref().or_else(|| {
            ctx.stdin
                .workspace
                .as_ref()
                .and_then(|w| w.current_dir.as_deref())
        })
    {
        let formatted_path = format_project_path(
            cwd_str,
            ctx.stdin
                .workspace
                .as_ref()
                .and_then(|w| w.project_dir.as_deref()),
            ctx.config.path_levels,
            d.show_launch_dir,
        );
        if !formatted_path.is_empty() {
            let href = get_file_href(Path::new(cwd_str));
            let linked = safe_hyperlink(href.as_deref(), &formatted_path);
            parts.push(paint(&ctx.config.colors.project, &linked));
        }
    }

    if d.show_added_dirs
        && d.added_dirs_layout == AddedDirsLayout::Inline
        && let Some(added) = format_added_dirs(ctx)
    {
        parts.push(paint(&ctx.config.colors.label, &format!("({added})")));
    }

    if let Some(git_st) = &ctx.git_status
        && let Some(vcs_str) = render_vcs_block(ctx, git_st)
    {
        if !parts.is_empty() && ctx.config.git_status.branch_overflow == BranchOverflow::Wrap {
            let joined = parts.join(" ");
            return Some(format!("{joined} │ {vcs_str}"));
        }
        parts.push(vcs_str);
    }

    (!parts.is_empty()).then(|| parts.join(" "))
}

fn format_project_path(
    cwd: &str,
    project_dir: Option<&str>,
    levels: PathLevels,
    show_launch_dir: bool,
) -> String {
    let clean_cwd = sanitize_display_text(cwd);
    if levels != PathLevels::Full
        && show_launch_dir
        && let Some(proj_raw) = project_dir
    {
        let clean_proj = sanitize_display_text(proj_raw);
        let p_cwd = Path::new(&clean_cwd);
        let p_proj = Path::new(&clean_proj);
        if p_cwd != p_proj
            && let Ok(rel) = p_cwd.strip_prefix(p_proj)
            && let Some(root_name) = p_proj.file_name().and_then(|n| n.to_str())
        {
            return format!("{root_name}/{}", rel.to_string_lossy().replace('\\', "/"));
        }
    }

    let norm = clean_cwd.replace('\\', "/");
    if levels == PathLevels::Full {
        return norm;
    }
    let count = match levels {
        PathLevels::Count(n) => n.max(1),
        PathLevels::Full => 1,
    };
    let trimmed = norm.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_owned();
    }
    let segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return "/".to_owned();
    }
    let start = segs.len().saturating_sub(count);
    segs[start..].join("/")
}

fn format_added_dirs(ctx: &RenderContext) -> Option<String> {
    let dirs = ctx.stdin.workspace.as_ref()?.added_dirs.as_ref()?;
    if dirs.is_empty() {
        return None;
    }
    let mut labels = Vec::new();
    for dir_str in dirs.iter().take(5) {
        let clean = sanitize_display_text(dir_str);
        let p = Path::new(&clean);
        let base = p.file_name().and_then(|n| n.to_str()).unwrap_or(&clean);
        let short = display_label(Some(base), 24, "…");
        if short.is_empty() {
            continue;
        }
        let href = get_file_href(p);
        labels.push(safe_hyperlink(href.as_deref(), &format!("+{short}")));
    }
    if dirs.len() > 5 {
        labels.push(format!("+{} more", dirs.len() - 5));
    }
    (!labels.is_empty()).then(|| labels.join(", "))
}

fn render_vcs_block(ctx: &RenderContext, st: &GitStatus) -> Option<String> {
    let colors = &ctx.config.colors;
    if st.vcs == VcsKind::Jj {
        let mut inner = sanitize_display_text(&st.branch);
        if ctx.config.jj_status.show_dirty && st.is_dirty {
            inner.push('*');
        }
        if ctx.config.jj_status.show_conflicts && st.conflict {
            inner.push_str(" !conflict");
        }
        let open = paint(&colors.git, "jj:(");
        let body = paint(&colors.git_branch, &inner);
        let close = paint(&colors.git, ")");
        return Some(format!("{open}{body}{close}"));
    }

    let gcfg = &ctx.config.git_status;
    if !gcfg.enabled || st.branch.is_empty() {
        return None;
    }

    let clean_branch = sanitize_display_text(&st.branch);
    let is_protected = gcfg
        .protected_branches
        .iter()
        .any(|b| b.trim() == clean_branch);

    let linked_branch = safe_hyperlink(st.branch_url.as_deref(), &clean_branch);
    let mut body = if is_protected {
        paint(&colors.critical, &format!("🚨{linked_branch}🚨"))
    } else {
        paint(&colors.git_branch, &linked_branch)
    };

    if gcfg.show_dirty && st.is_dirty {
        body.push_str(&paint(&colors.git_branch, "*"));
    }

    if gcfg.show_worktree
        && let Some(wt) = &st.worktree_name
    {
        let clean_wt = sanitize_display_text(wt);
        if !clean_wt.is_empty() {
            body.push(' ');
            body.push_str(&paint(&colors.git, &format!("⎇ {clean_wt}")));
        }
    }

    if gcfg.show_ahead_behind {
        if st.ahead > 0 {
            let ahead_col = if gcfg.push_critical_threshold > 0
                && st.ahead >= gcfg.push_critical_threshold
            {
                &colors.critical
            } else if gcfg.push_warning_threshold > 0 && st.ahead >= gcfg.push_warning_threshold {
                &colors.warning
            } else {
                &colors.git_branch
            };
            body.push(' ');
            body.push_str(&paint(ahead_col, &format!("↑{}", st.ahead)));
        }
        if st.behind > 0 {
            body.push(' ');
            body.push_str(&paint(&colors.git_branch, &format!("↓{}", st.behind)));
        }
    }

    if gcfg.show_file_stats {
        if ctx.config.line_layout == LineLayout::Compact {
            if let Some(fs) = &st.file_stats
                && let Some(summary) = format_file_counts(fs)
            {
                body.push(' ');
                body.push_str(&paint(&colors.label, &summary));
            }
        } else if let Some(diff) = &st.line_diff
            && (diff.added > 0 || diff.deleted > 0)
        {
            let green = HudColorValue::Named(HudColorName::Green);
            let add_part = paint(&green, &format!("+{}", diff.added));
            let del_part = paint(&colors.critical, &format!("-{}", diff.deleted));
            body.push_str(&format!(" [{add_part} {del_part}]"));
        }
    }

    let open = paint(&colors.git, "git:(");
    let close = paint(&colors.git, ")");
    Some(format!("{open}{body}{close}"))
}

pub(super) fn render_file_details(ctx: &RenderContext) -> Option<String> {
    const LIMIT: usize = 5;
    if !ctx.config.git_status.enabled || !ctx.config.git_status.show_file_stats {
        return None;
    }
    let stats = ctx.git_status.as_ref()?.file_stats.as_ref()?;
    let mut parts = Vec::new();
    for file in stats.tracked_files.iter().take(LIMIT) {
        let marker = match file.change_type {
            FileChangeType::Modified => "~",
            FileChangeType::Added => "+",
            FileChangeType::Deleted => "-",
        };
        let name = sanitize_display_text(&file.basename);
        let mut item = format!("{marker}{name}");
        if let Some(diff) = file.line_diff {
            item.push_str(&format!("(+{} -{})", diff.added, diff.deleted));
        }
        parts.push(item);
    }
    if stats.tracked_files.len() > LIMIT {
        parts.push(format!("+{} more", stats.tracked_files.len() - LIMIT));
    }
    if stats.untracked > 0 {
        parts.push(format!("?{}", stats.untracked));
    }
    (!parts.is_empty()).then(|| paint(&ctx.config.colors.label, &parts.join(" ")))
}

fn format_file_counts(fs: &crate::types::FileStats) -> Option<String> {
    let mut counts = Vec::new();
    if fs.modified > 0 {
        counts.push(format!("!{}", fs.modified));
    }
    if fs.added > 0 {
        counts.push(format!("+{}", fs.added));
    }
    if fs.deleted > 0 {
        counts.push(format!("✘{}", fs.deleted));
    }
    if fs.untracked > 0 {
        counts.push(format!("?{}", fs.untracked));
    }
    (!counts.is_empty()).then(|| counts.join(" "))
}
