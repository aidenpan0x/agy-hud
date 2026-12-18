pub mod activity;
pub mod layout;
pub mod meters;
pub mod project;

use crate::ansi::{DIM, RESET, paint};
use crate::config::{HudColorOverrides, HudColorValue, HudConfig, LineLayout};
use crate::types::RenderContext;

#[derive(Debug, Clone)]
pub struct RenderedElement {
    pub bar_label: Option<String>,
    pub bar_rest: String,
    pub inline_text: String,
}

impl RenderedElement {
    #[must_use]
    pub fn plain(text: String) -> Self {
        Self {
            bar_label: None,
            bar_rest: String::new(),
            inline_text: text,
        }
    }

    #[must_use]
    pub fn metered(label: String, rest: String, label_color: &HudColorValue) -> Self {
        let painted_lbl = paint(label_color, &label);
        let inline_text = format!("{painted_lbl} {rest}");
        Self {
            bar_label: Some(label),
            bar_rest: rest,
            inline_text,
        }
    }
}

/// Determine the effective terminal column constraint honoring `forceMaxWidth` and `maxWidth`.
#[must_use]
pub fn effective_width(config: &HudConfig, detected_width: Option<usize>) -> Option<usize> {
    if config.force_max_width && config.max_width.is_some() {
        return config.max_width;
    }
    detected_width.or(config.max_width)
}

/// Choose progress bar cell count (`10`, `6`, or `4`) based on terminal width.
#[must_use]
pub fn bar_cells(width: Option<usize>) -> usize {
    match width {
        None => 10,
        Some(w) if w >= 100 => 10,
        Some(w) if w >= 60 => 6,
        Some(_) => 4,
    }
}

/// Build an ANSI-colored progress bar with `cells` total character slots.
#[must_use]
pub fn render_progress_bar(
    percent: u8,
    cells: usize,
    fill_color: &HudColorValue,
    colors: &HudColorOverrides,
) -> String {
    if cells == 0 {
        return String::new();
    }
    let clamped = f64::from(percent.min(100));
    let filled = ((clamped / 100.0) * (cells as f64)).round() as usize;
    let filled = filled.min(cells);
    let empty = cells.saturating_sub(filled);

    let mut out = String::new();
    if filled > 0 {
        out.push_str(&paint(fill_color, &colors.bar_filled.repeat(filled)));
    }
    if empty > 0 {
        out.push_str(&format!("{DIM}{}{RESET}", colors.bar_empty.repeat(empty)));
    }
    out
}

/// Format token counts compactly (`84k`, `1.2M`, `950`).
#[must_use]
pub fn format_tokens_short(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let millions = tokens as f64 / 1_000_000.0;
        if (millions - millions.round()).abs() < 0.05 {
            format!("{:.0}M", millions.round())
        } else {
            format!("{millions:.1}M")
        }
    } else if tokens >= 1_000 {
        format!("{}k", (tokens + 500) / 1_000)
    } else {
        tokens.to_string()
    }
}

/// Format positive duration in milliseconds (`45s`, `2m 15s`, `2h 15m`, `4d 2h`).
#[must_use]
pub fn format_duration_short(ms: i64) -> String {
    if ms <= 0 {
        return "0s".to_owned();
    }
    let total_secs = ms / 1_000;
    if total_secs == 0 {
        return "<1s".to_owned();
    }
    if total_secs < 60 {
        return format!("{total_secs}s");
    }
    let total_mins = total_secs / 60;
    let rem_secs = total_secs % 60;
    if total_mins < 60 {
        return if rem_secs == 0 {
            format!("{total_mins}m")
        } else {
            format!("{total_mins}m {rem_secs}s")
        };
    }
    let total_hours = total_mins / 60;
    let rem_mins = total_mins % 60;
    if total_hours < 24 {
        return if rem_mins == 0 {
            format!("{total_hours}h")
        } else {
            format!("{total_hours}h {rem_mins}m")
        };
    }
    let days = total_hours / 24;
    let rem_hours = total_hours % 24;
    if rem_hours == 0 {
        format!("{days}d")
    } else {
        format!("{days}d {rem_hours}h")
    }
}

/// Render the full HUD lines for the given immutable `RenderContext`, optional terminal width,
/// and sampled wall-clock timestamp `now_ms`.
#[must_use]
pub fn render_hud(ctx: &RenderContext, terminal_width: Option<usize>, now_ms: i64) -> Vec<String> {
    let width = effective_width(&ctx.config, terminal_width);
    match ctx.config.line_layout {
        LineLayout::Expanded => layout::render_expanded(ctx, width, now_ms),
        LineLayout::Compact => layout::render_compact(ctx, width, now_ms),
    }
}
