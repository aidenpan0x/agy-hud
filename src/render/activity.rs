use crate::ansi::paint;
use crate::config::HudColorName;
use crate::config::HudColorValue;
use crate::i18n::{MessageKey, t};
use crate::render::{RenderedElement, format_duration_short};
use crate::sanitize::{display_label, sanitize_display_text};
use crate::stdin::{effort_symbol, stdin_text};
use crate::types::{AgentStatus, RenderContext, TodoStatus, ToolStatus};

/// Render `Environment` element: customization file counts, `cycle_mode` / `output_style`,
/// `sandbox`, and `tool_confirmation_pending` alert.
#[must_use]
pub fn render_environment_element(ctx: &RenderContext) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    let lang = ctx.config.language;
    let colors = &ctx.config.colors;
    let mut parts = Vec::new();

    if d.show_config_counts {
        let cc = &ctx.config_counts;
        let total = cc.instruction_md_count + cc.rules_count + cc.mcp_count + cc.hooks_count;
        if total >= d.environment_threshold && total > 0 {
            let mut counts = Vec::new();
            if cc.instruction_md_count > 0 {
                if cc.instruction_md_count == 1 {
                    counts.push(cc.instruction_label.to_owned());
                } else {
                    counts.push(format!(
                        "{} {}",
                        cc.instruction_md_count, cc.instruction_label
                    ));
                }
            }
            if cc.rules_count > 0 {
                counts.push(format!(
                    "{} {}",
                    cc.rules_count,
                    t(lang, MessageKey::LabelRules)
                ));
            }
            if cc.mcp_count > 0 {
                counts.push(format!("{} MCPs", cc.mcp_count));
            }
            if cc.hooks_count > 0 {
                counts.push(format!(
                    "{} {}",
                    cc.hooks_count,
                    t(lang, MessageKey::LabelHooks)
                ));
            }
            if !counts.is_empty() {
                parts.push(paint(&colors.label, &counts.join(" · ")));
            }
        }
    }

    if d.show_output_style {
        if let Some(state) = stdin_text(ctx.stdin.agent_state.as_deref(), 24)
            && state != "error"
        {
            let (icon, col) = match state.as_str() {
                "working" => ("●", &colors.context),
                "tool_use" => ("◐", &colors.warning),
                "reviewing" => ("◈", &colors.model),
                "initializing" | "authenticating" => ("◌", &colors.label),
                _ => ("○", &colors.label),
            };
            parts.push(paint(col, &format!("{icon} {state}")));
        }
        if let Some(style) = ctx
            .stdin
            .output_style
            .as_ref()
            .and_then(|s| stdin_text(s.name.as_deref(), 24))
        {
            parts.push(paint(&colors.label, &format!("style: {style}")));
        }
        if let Some(mode) = stdin_text(ctx.stdin.cycle_mode.as_deref(), 24) {
            parts.push(paint(&colors.label, &format!("mode: {mode}")));
        }
        if let Some(perm) = stdin_text(ctx.stdin.tool_permission.as_deref(), 28) {
            parts.push(paint(&colors.label, &format!("perm: {perm}")));
        }
        if ctx
            .stdin
            .sandbox
            .as_ref()
            .and_then(|s| s.enabled)
            .unwrap_or(false)
        {
            parts.push(paint(&colors.label, "sandbox"));
        }
    }

    if ctx.stdin.agent_state.as_deref() == Some("error") {
        parts.push(paint(&colors.critical, "⚠ error"));
    }

    if ctx.stdin.tool_confirmation_pending.unwrap_or(false) {
        parts.push(paint(&colors.critical, "⚠ confirm"));
    }

    (!parts.is_empty()).then(|| RenderedElement::plain(parts.join(" │ ")))
}

/// Render `Tools` activity line: running tools (`◐ name: target`) followed by collapsed
/// recent completed/error tools (`✓ read_file ×2`, `✗ bash`).
#[must_use]
pub fn render_tools_element(ctx: &RenderContext) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_tools || ctx.transcript.tools.is_empty() {
        return None;
    }
    let colors = &ctx.config.colors;
    let max_vis = d.tools_max_visible.max(1);
    let max_name = d.tool_name_max_length;

    let mut items = Vec::new();

    // 1. Running tools first (most recent first)
    for tool in ctx
        .transcript
        .tools
        .iter()
        .rev()
        .filter(|t| t.status == ToolStatus::Running)
    {
        if items.len() >= max_vis {
            break;
        }
        let name = format_tool_name(&tool.name, max_name);
        let text = match &tool.target {
            Some(tgt) if !tgt.is_empty() => {
                let short_t = display_label(Some(tgt), 28, "…");
                format!("◐ {name}: {short_t}")
            }
            _ => format!("◐ {name}"),
        };
        items.push(paint(&colors.warning, &text));
    }

    // 2. Collapse finished tools by (name, status) preserving most-recent order
    let mut groups: Vec<(String, ToolStatus, usize)> = Vec::new();
    for tool in ctx
        .transcript
        .tools
        .iter()
        .rev()
        .filter(|t| t.status != ToolStatus::Running)
    {
        let name = format_tool_name(&tool.name, max_name);
        if let Some(existing) = groups
            .iter_mut()
            .find(|(n, st, _)| n == &name && *st == tool.status)
        {
            existing.2 += 1;
        } else {
            groups.push((name, tool.status, 1));
        }
    }

    let total = groups.len()
        + ctx
            .transcript
            .tools
            .iter()
            .filter(|t| t.status == ToolStatus::Running)
            .count();
    let green = HudColorValue::Named(HudColorName::Green);
    for (name, status, count) in groups {
        if items.len() >= max_vis {
            break;
        }
        let suffix = if count > 1 {
            format!(" ×{count}")
        } else {
            String::new()
        };
        if status == ToolStatus::Error {
            items.push(paint(&colors.critical, &format!("✗ {name}{suffix}")));
        } else {
            items.push(format!(
                "{} {}",
                paint(&green, "✓"),
                paint(&colors.label, &format!("{name}{suffix}"))
            ));
        }
    }

    if total > items.len() {
        items.push(paint(
            &colors.label,
            &format!("+{} more", total - items.len()),
        ));
    }
    (!items.is_empty()).then(|| RenderedElement::plain(items.join(" │ ")))
}

fn format_tool_name(raw: &str, max_len: usize) -> String {
    let clean = sanitize_display_text(raw);
    if max_len == 0 {
        clean
    } else {
        display_label(Some(&clean), max_len, "…")
    }
}

/// Render the count before applying the visible skills limit.
#[must_use]
pub fn render_skills_element(ctx: &RenderContext) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_skills || ctx.transcript.skills.is_empty() {
        return None;
    }
    let colors = &ctx.config.colors;
    let max_vis = d.skills_max_visible.max(1);
    let total = ctx.transcript.skills.len();
    let shown: Vec<String> = ctx
        .transcript
        .skills
        .iter()
        .take(max_vis)
        .map(|s| sanitize_display_text(s))
        .collect();
    let mut text = format!("✓ Skills ({total}): {}", shown.join(", "));
    if total > max_vis {
        text.push_str(&format!(" │ +{} more", total - max_vis));
    }
    Some(RenderedElement::plain(paint(&colors.model, &text)))
}

/// Keep per-server errors visible alongside the server count.
#[must_use]
pub fn render_mcp_element(ctx: &RenderContext) -> Option<RenderedElement> {
    if !ctx.config.display.show_mcp || ctx.transcript.mcp_servers.is_empty() {
        return None;
    }
    let colors = &ctx.config.colors;
    let mut rendered = Vec::new();
    for srv in &ctx.transcript.mcp_servers {
        let clean = sanitize_display_text(srv);
        if ctx.transcript.mcp_errors.iter().any(|e| e == srv) {
            rendered.push(paint(&colors.critical, &format!("⚠ {clean}")));
        } else {
            rendered.push(paint(&colors.label, &clean));
        }
    }
    Some(RenderedElement::plain(format!(
        "✓ MCPs ({}): {}",
        rendered.len(),
        rendered.join(", ")
    )))
}

/// Render `Agents` subagent activity line (`◉ Role [model ◕] (8s)`).
#[must_use]
pub fn render_agents_element(ctx: &RenderContext, now_ms: i64) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_agents || ctx.transcript.agents.is_empty() {
        return None;
    }
    let colors = &ctx.config.colors;
    let green = HudColorValue::Named(HudColorName::Green);
    let mut parts = Vec::new();

    for agent in ctx.transcript.agents.iter().rev().take(4) {
        let role = display_label(Some(&agent.agent_type), 28, "…");
        let mut meta = String::new();
        if let Some(m) = &agent.model {
            let clean_m = display_label(Some(m), 24, "…");
            if d.show_agent_effort
                && let Some(eff) = &agent.effort
            {
                let sym = effort_symbol(eff);
                if !sym.is_empty() {
                    meta = format!(" [{clean_m} {sym}]");
                } else {
                    meta = format!(" [{clean_m} {eff}]");
                }
            } else {
                meta = format!(" [{clean_m}]");
            }
        } else if d.show_agent_effort
            && let Some(eff) = &agent.effort
        {
            let sym = effort_symbol(eff);
            meta = if !sym.is_empty() {
                format!(" [{sym}]")
            } else {
                format!(" [{eff}]")
            };
        }

        let end = agent.end_ms.unwrap_or(now_ms);
        let dur = if agent.start_ms > 0 && end >= agent.start_ms {
            format!(" ({})", format_duration_short(end - agent.start_ms))
        } else {
            String::new()
        };

        if agent.status == AgentStatus::Running {
            parts.push(paint(&colors.usage, &format!("◉ {role}{meta}{dur}")));
        } else {
            parts.push(format!(
                "{} {}",
                paint(&green, "✓"),
                paint(&colors.label, &format!("{role}{meta}{dur}"))
            ));
        }
    }

    (!parts.is_empty()).then(|| RenderedElement::plain(parts.join(" │ ")))
}

/// Render `Todos` checklist progress (`▸ Active step (1/2)` or `✓ All todos complete (2/2)`).
#[must_use]
pub fn render_todos_element(ctx: &RenderContext) -> Option<RenderedElement> {
    if !ctx.config.display.show_todos || ctx.transcript.todos.is_empty() {
        return None;
    }
    let total = ctx.transcript.todos.len();
    let done = ctx
        .transcript
        .todos
        .iter()
        .filter(|td| td.status == TodoStatus::Completed)
        .count();
    let colors = &ctx.config.colors;
    let lang = ctx.config.language;

    if done == total {
        let green = HudColorValue::Named(HudColorName::Green);
        let msg = format!(
            "✓ {} ({done}/{total})",
            t(lang, MessageKey::StatusAllTodosComplete)
        );
        return Some(RenderedElement::plain(paint(&green, &msg)));
    }

    let current = ctx
        .transcript
        .todos
        .iter()
        .find(|td| td.status == TodoStatus::InProgress)
        .or_else(|| {
            ctx.transcript
                .todos
                .iter()
                .find(|td| td.status == TodoStatus::Pending)
        })?;

    let title = display_label(Some(&current.content), 48, "…");
    Some(RenderedElement::plain(format!(
        "{} {}",
        paint(&colors.warning, &format!("▸ {title}")),
        paint(&colors.label, &format!("({done}/{total})"))
    )))
}
