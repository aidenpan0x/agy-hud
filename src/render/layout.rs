use crate::ansi::{
    paint, separator_line, text_width, truncate_to_width, visible_width, wrap_to_width,
};
use crate::config::HudElement;
use crate::render::RenderedElement;
use crate::render::activity::{
    render_agents_element, render_environment_element, render_mcp_element, render_skills_element,
    render_todos_element, render_tools_element,
};
use crate::render::meters::{
    render_cache_hit_rate_element, render_compact_context, render_compact_usage,
    render_context_element, render_memory_element, render_prompt_cache_element,
    render_session_time_element, render_session_tokens_element, render_usage_elements,
};
use crate::render::project::{
    render_added_dirs_line, render_compactions_segment, render_cost_segment, render_file_details,
    render_project_line,
};
use crate::types::RenderContext;

struct ElementSlot {
    element: HudElement,
    items: Vec<RenderedElement>,
}

/// Render multi-line `Expanded` HUD honoring `elementOrder`, `mergeGroups`, `rightAlign`,
/// CJK vertical bar label alignment, and `showSeparators`.
#[must_use]
pub fn render_expanded(ctx: &RenderContext, width: Option<usize>, now_ms: i64) -> Vec<String> {
    let is_cjk = ctx.config.language.is_cjk();
    let mut slots: Vec<ElementSlot> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for &elem in &ctx.config.element_order {
        if !seen.insert(elem) {
            continue;
        }
        let items = collect_element_items(ctx, elem, width, now_ms);
        if !items.is_empty() {
            slots.push(ElementSlot {
                element: elem,
                items,
            });
        }
    }

    // Group consecutive slots belonging to the same configured `mergeGroups` entry
    let mut rows: Vec<(bool, Vec<ElementSlot>)> = Vec::new();
    while !slots.is_empty() {
        let cur_elem = slots[0].element;
        if cur_elem == HudElement::Project
            && let Some(details) = render_file_details(ctx)
        {
            rows.push((false, vec![slots.remove(0)]));
            rows.push((
                false,
                vec![ElementSlot {
                    element: HudElement::Project,
                    items: vec![RenderedElement::plain(details)],
                }],
            ));
            continue;
        }
        if let Some(group) = ctx
            .config
            .display
            .merge_groups
            .iter()
            .find(|g| g.contains(&cur_elem))
        {
            let mut run = vec![slots.remove(0)];
            while !slots.is_empty() && group.contains(&slots[0].element) {
                run.push(slots.remove(0));
            }
            if run.len() > 1 {
                let merged_text = build_merged_line(ctx, &run, width, is_cjk);
                if let Some(m_line) = merged_text {
                    rows.push((
                        run.iter().any(|s| s.element.is_activity()),
                        vec![ElementSlot {
                            element: cur_elem,
                            items: vec![RenderedElement::plain(m_line)],
                        }],
                    ));
                    continue;
                }
            }
            // Could not fit on a single merged line -> stack each slot vertically
            for single in run {
                rows.push((single.element.is_activity(), vec![single]));
            }
            continue;
        }
        let single = slots.remove(0);
        rows.push((single.element.is_activity(), vec![single]));
    }

    // Compute maximum bar label display width across all standalone metered rows for alignment
    let standalone_bar_count = rows
        .iter()
        .flat_map(|(_, r)| r.iter())
        .flat_map(|s| s.items.iter())
        .filter(|it| it.bar_label.is_some())
        .count();

    let max_bar_label_width = if standalone_bar_count >= 2 {
        rows.iter()
            .flat_map(|(_, r)| r.iter())
            .flat_map(|s| s.items.iter())
            .filter_map(|it| it.bar_label.as_deref())
            .map(|lbl| text_width(lbl, is_cjk))
            .max()
            .unwrap_or(0)
    } else {
        0
    };

    let mut header_lines = Vec::new();
    let mut activity_lines = Vec::new();

    for (is_act, slot_list) in rows {
        for slot in slot_list {
            let line = format_slot_items(ctx, &slot.items, max_bar_label_width, is_cjk);
            if line.is_empty() {
                continue;
            }
            let wrapped = apply_width(&line, width, is_cjk);
            if is_act {
                activity_lines.extend(wrapped);
            } else {
                header_lines.extend(wrapped);
            }
        }
    }

    if ctx.config.show_separators && !header_lines.is_empty() && !activity_lines.is_empty() {
        header_lines.push(separator_line(width.unwrap_or(80), is_cjk));
    }
    header_lines.extend(activity_lines);
    header_lines
}

/// Render single-header `Compact` HUD + optional separator + active activity lines.
#[must_use]
pub fn render_compact(ctx: &RenderContext, width: Option<usize>, now_ms: i64) -> Vec<String> {
    let is_cjk = ctx.config.language.is_cjk();
    let mut header_parts = Vec::new();

    if let Some(proj) = render_project_line(ctx, now_ms) {
        header_parts.push(proj);
    }
    if let Some(ctx_short) = render_compact_context(ctx) {
        header_parts.push(ctx_short);
    }
    if let Some(use_short) = render_compact_usage(ctx, now_ms) {
        header_parts.push(use_short);
    }
    if let Some(chr) = render_cache_hit_rate_element(ctx) {
        header_parts.push(chr.inline_text);
    }
    if let Some(env_el) = render_environment_element(ctx) {
        header_parts.push(env_el.inline_text);
    }

    let mut out = Vec::new();
    if !header_parts.is_empty() {
        let header = header_parts.join(" │ ");
        out.extend(apply_width(&header, width, is_cjk));
    }

    let mut activity_lines = Vec::new();
    for act_el in [
        render_tools_element(ctx),
        render_skills_element(ctx),
        render_mcp_element(ctx),
        render_agents_element(ctx, now_ms),
        render_todos_element(ctx),
    ]
    .into_iter()
    .flatten()
    {
        activity_lines.extend(apply_width(&act_el.inline_text, width, is_cjk));
    }

    if ctx.config.show_separators && !out.is_empty() && !activity_lines.is_empty() {
        out.push(separator_line(width.unwrap_or(80), is_cjk));
    }
    out.extend(activity_lines);
    out
}

fn collect_element_items(
    ctx: &RenderContext,
    elem: HudElement,
    width: Option<usize>,
    now_ms: i64,
) -> Vec<RenderedElement> {
    match elem {
        HudElement::Project => render_project_line(ctx, now_ms)
            .into_iter()
            .map(RenderedElement::plain)
            .collect(),
        HudElement::AddedDirs => render_added_dirs_line(ctx)
            .into_iter()
            .map(RenderedElement::plain)
            .collect(),
        HudElement::Context => render_context_element(ctx, width).into_iter().collect(),
        HudElement::Usage => render_usage_elements(ctx, width, now_ms),
        HudElement::PromptCache => render_prompt_cache_element(ctx, now_ms)
            .into_iter()
            .collect(),
        HudElement::CacheHitRate => render_cache_hit_rate_element(ctx).into_iter().collect(),
        HudElement::Memory => render_memory_element(ctx, width).into_iter().collect(),
        HudElement::Environment => render_environment_element(ctx).into_iter().collect(),
        HudElement::Tools => render_tools_element(ctx).into_iter().collect(),
        HudElement::Skills => render_skills_element(ctx).into_iter().collect(),
        HudElement::Mcp => render_mcp_element(ctx).into_iter().collect(),
        HudElement::Agents => render_agents_element(ctx, now_ms).into_iter().collect(),
        HudElement::Todos => render_todos_element(ctx).into_iter().collect(),
        HudElement::SessionTime => render_session_time_element(ctx, now_ms)
            .into_iter()
            .collect(),
        HudElement::SessionTokens => render_session_tokens_element(ctx).into_iter().collect(),
        HudElement::Cost => {
            if ctx
                .config
                .project_line_order
                .contains(&crate::config::FirstLineSegment::Cost)
            {
                Vec::new()
            } else {
                render_cost_segment(ctx)
                    .into_iter()
                    .map(RenderedElement::plain)
                    .collect()
            }
        }
        HudElement::Compactions => render_compactions_segment(ctx)
            .into_iter()
            .map(RenderedElement::plain)
            .collect(),
    }
}

fn build_merged_line(
    ctx: &RenderContext,
    run: &[ElementSlot],
    width: Option<usize>,
    is_cjk: bool,
) -> Option<String> {
    let mut slot_strings: Vec<(HudElement, String)> = Vec::with_capacity(run.len());
    for slot in run {
        let joined = slot
            .items
            .iter()
            .map(|it| it.inline_text.as_str())
            .collect::<Vec<_>>()
            .join(" │ ");
        if !joined.is_empty() {
            slot_strings.push((slot.element, joined));
        }
    }
    if slot_strings.len() <= 1 {
        return slot_strings.into_iter().next().map(|(_, s)| s);
    }

    // Check if any element after index 0 is anchored via `rightAlign`
    let right_idx = slot_strings
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, (el, _))| ctx.config.display.right_align.contains(el))
        .map(|(idx, _)| idx);

    if let (Some(split_at), Some(w)) = (right_idx, width) {
        let left = slot_strings[..split_at]
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join(" │ ");
        let right = slot_strings[split_at..]
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join(" │ ");
        let lw = visible_width(&left, is_cjk);
        let rw = visible_width(&right, is_cjk);
        if lw + 2 + rw <= w {
            let spaces = " ".repeat(w - lw - rw);
            return Some(format!("{left}{spaces}{right}"));
        }
        return None;
    }

    let candidate = slot_strings
        .iter()
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join(" │ ");
    if let Some(w) = width
        && visible_width(&candidate, is_cjk) > w
    {
        return None;
    }
    Some(candidate)
}

fn format_slot_items(
    ctx: &RenderContext,
    items: &[RenderedElement],
    max_bar_label_width: usize,
    is_cjk: bool,
) -> String {
    if items.is_empty() {
        return String::new();
    }
    if items.len() == 1
        && max_bar_label_width > 0
        && let Some(lbl) = &items[0].bar_label
    {
        let cur_w = text_width(lbl, is_cjk);
        let pad = " ".repeat(max_bar_label_width.saturating_sub(cur_w));
        return format!(
            "{}{pad} {}",
            paint(&ctx.config.colors.label, lbl),
            items[0].bar_rest
        );
    }
    items
        .iter()
        .map(|it| {
            if max_bar_label_width > 0
                && items.len() == 1
                && let Some(lbl) = &it.bar_label
            {
                let pad = " ".repeat(max_bar_label_width.saturating_sub(text_width(lbl, is_cjk)));
                format!(
                    "{}{pad} {}",
                    paint(&ctx.config.colors.label, lbl),
                    it.bar_rest
                )
            } else {
                it.inline_text.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" │ ")
}

fn apply_width(line: &str, width: Option<usize>, is_cjk: bool) -> Vec<String> {
    let Some(w) = width else {
        return vec![line.to_owned()];
    };
    if w == 0 {
        return vec![line.to_owned()];
    }
    if visible_width(line, is_cjk) <= w {
        return vec![line.to_owned()];
    }
    let wrapped = wrap_to_width(line, w, is_cjk);
    wrapped
        .into_iter()
        .map(|l| truncate_to_width(&l, w, is_cjk))
        .collect()
}
