use crate::ansi::paint;
use crate::config::{
    ContextValueMode, HourCycleMode, HudColorValue, PromptCacheFormat, TimeFormatMode,
    UsageValueMode,
};
use crate::i18n::{MessageKey, interpolate, t};
use crate::metrics::{UsagePace, resolve_usage_paces};
use crate::probes::format_bytes;
use crate::render::{
    RenderedElement, bar_cells, format_duration_short, format_tokens_short, render_progress_bar,
};
use crate::stdin::{get_context_usage, is_context_unreported};
use crate::types::RenderContext;
use chrono::{Local, TimeZone, Timelike};

const FIVE_HOUR_MS: i64 = 5 * 3_600_000;
const SEVEN_DAY_MS: i64 = 7 * 86_400_000;
const DEFAULT_CACHE_TTL_MS: i64 = 5 * 60_000;

/// Render the `Context` element (bar + value + optional critical token breakdown).
#[must_use]
pub fn render_context_element(
    ctx: &RenderContext,
    width: Option<usize>,
) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_context_bar && d.context_value == ContextValueMode::Percent {
        // Still render when in elementOrder unless both bar and value are suppressed
    }
    let lang = ctx.config.language;
    let label = t(lang, MessageKey::LabelContext).to_owned();
    let colors = &ctx.config.colors;

    if is_context_unreported(&ctx.stdin) && ctx.transcript.context_tokens.is_none() {
        let dash = paint(&colors.label, "--");
        if d.show_context_bar {
            let empty_bar = render_progress_bar(0, bar_cells(width), &colors.context, colors);
            return Some(RenderedElement::metered(
                label,
                format!("{empty_bar} {dash}"),
                &colors.label,
            ));
        }
        return Some(RenderedElement::plain(format!(
            "{} {dash}",
            paint(&colors.label, &label)
        )));
    }

    let usage = get_context_usage(
        &ctx.stdin,
        d.auto_compact_window,
        ctx.transcript.context_tokens,
    );
    let pct_f = f64::from(usage.percent);
    let bar_color = if pct_f >= d.context_critical_threshold {
        &colors.critical
    } else if pct_f >= d.context_warning_threshold {
        &colors.warning
    } else {
        &colors.context
    };

    let capacity = if usage.size >= 1_000_000 {
        format!("{:.1}M", usage.size as f64 / 1_000_000.0)
    } else {
        format_tokens_short(usage.size)
    };
    let val_str = match d.context_value {
        ContextValueMode::Percent => format!("{}%", usage.percent),
        ContextValueMode::Remaining => format!("{}% left", 100u8.saturating_sub(usage.percent)),
        ContextValueMode::Tokens => {
            if usage.size > 0 {
                format!("{}/{}", format_tokens_short(usage.tokens), capacity)
            } else {
                format_tokens_short(usage.tokens)
            }
        }
        ContextValueMode::Both => {
            if usage.size > 0 {
                format!(
                    "{}% ({}/{})",
                    usage.percent,
                    format_tokens_short(usage.tokens),
                    capacity
                )
            } else {
                format!("{}% ({})", usage.percent, format_tokens_short(usage.tokens))
            }
        }
    };

    let mut rest_parts = Vec::new();
    if d.show_context_bar {
        rest_parts.push(render_progress_bar(
            usage.percent,
            bar_cells(width),
            bar_color,
            colors,
        ));
    }
    rest_parts.push(paint(bar_color, &val_str));

    if ctx.stdin.exceeds_200k_tokens == Some(true) {
        rest_parts.push(paint(&colors.warning, ">200k"));
    }

    if pct_f >= d.context_critical_threshold
        && d.show_token_breakdown
        && let Some(cur) = ctx
            .stdin
            .context_window
            .as_ref()
            .and_then(|cw| cw.current_usage.as_ref())
    {
        let in_tok = cur.input_tokens.unwrap_or(0);
        let cache_tok = cur
            .cache_read_input_tokens
            .unwrap_or(0)
            .saturating_add(cur.cache_creation_input_tokens.unwrap_or(0));
        if in_tok > 0 || cache_tok > 0 {
            let breakdown = format!(
                "({}: {}, {}: {})",
                t(lang, MessageKey::FormatIn),
                format_tokens_short(in_tok),
                t(lang, MessageKey::FormatCache),
                format_tokens_short(cache_tok)
            );
            rest_parts.push(paint(&colors.label, &breakdown));
        }
    }

    let rest = rest_parts.join(" ");
    if d.show_context_bar {
        Some(RenderedElement::metered(label, rest, &colors.label))
    } else {
        Some(RenderedElement::plain(format!(
            "{} {rest}",
            paint(&colors.label, &label)
        )))
    }
}

/// Render compact context summary (`42%`) for `Compact` header mode.
#[must_use]
pub fn render_compact_context(ctx: &RenderContext) -> Option<String> {
    if is_context_unreported(&ctx.stdin) && ctx.transcript.context_tokens.is_none() {
        return None;
    }
    let d = &ctx.config.display;
    let usage = get_context_usage(
        &ctx.stdin,
        d.auto_compact_window,
        ctx.transcript.context_tokens,
    );
    let pct_f = f64::from(usage.percent);
    let col = if pct_f >= d.context_critical_threshold {
        &ctx.config.colors.critical
    } else if pct_f >= d.context_warning_threshold {
        &ctx.config.colors.warning
    } else {
        &ctx.config.colors.context
    };
    Some(format!(
        "{} {}",
        paint(
            &ctx.config.colors.label,
            t(ctx.config.language, MessageKey::LabelContext)
        ),
        paint(col, &format!("{}%", usage.percent))
    ))
}

/// Render `Usage` element(s): primary 5h window, conditional Weekly window, model-scoped windows, and credits.
#[must_use]
pub fn render_usage_elements(
    ctx: &RenderContext,
    width: Option<usize>,
    now_ms: i64,
) -> Vec<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_usage {
        return Vec::new();
    }
    let Some(usage) = &ctx.usage_data else {
        if d.show_model_scoped_usage && crate::stdin::is_antigravity_payload(&ctx.stdin) {
            let label = t(ctx.config.language, MessageKey::LabelUsage);
            return vec![RenderedElement::plain(paint(
                &ctx.config.colors.label,
                &format!("{label} —"),
            ))];
        }
        return Vec::new();
    };

    let paces = resolve_usage_paces(usage, &usage.scoped_windows, d, now_ms);
    let any_pace_alert = paces.five_hour.is_some_and(UsagePace::is_alert)
        || paces.seven_day.is_some_and(UsagePace::is_alert)
        || paces
            .scoped
            .iter()
            .any(|p| p.is_some_and(UsagePace::is_alert));

    let mut elements = Vec::new();
    let lang = ctx.config.language;
    let colors = &ctx.config.colors;
    let cells = bar_cells(width);

    // 1. Primary 5-hour window
    if let Some(pct) = usage.five_hour
        && (f64::from(pct) >= d.usage_threshold || any_pace_alert || pct >= 100)
    {
        let lbl = t(lang, MessageKey::LabelUsage).to_owned();
        let rest = format_quota_window_body(
            ctx,
            pct,
            usage.five_hour_reset_at_ms,
            FIVE_HOUR_MS,
            paces.five_hour,
            cells,
            now_ms,
        );
        if d.usage_bar_enabled && !d.usage_compact {
            elements.push(RenderedElement::metered(lbl, rest, &colors.label));
        } else {
            elements.push(RenderedElement::plain(format!(
                "{} {rest}",
                paint(&colors.label, &lbl)
            )));
        }
    }

    // 2. Weekly window (shown when >= sevenDayThreshold, or pace alert, or when 5h is absent)
    if let Some(pct7) = usage.seven_day {
        let show_weekly = usage.five_hour.is_none()
            || f64::from(pct7) >= d.seven_day_threshold
            || paces.seven_day.is_some_and(UsagePace::is_alert)
            || pct7 >= 100;
        if show_weekly {
            let lbl = if usage.five_hour.is_none() {
                format!(
                    "{} {}",
                    t(lang, MessageKey::LabelUsage),
                    t(lang, MessageKey::LabelWeekly)
                )
            } else {
                t(lang, MessageKey::LabelWeekly).to_owned()
            };
            let rest = format_quota_window_body(
                ctx,
                pct7,
                usage.seven_day_reset_at_ms,
                SEVEN_DAY_MS,
                paces.seven_day,
                cells,
                now_ms,
            );
            if d.usage_bar_enabled && !d.usage_compact {
                elements.push(RenderedElement::metered(lbl, rest, &colors.label));
            } else {
                elements.push(RenderedElement::plain(format!(
                    "{} {rest}",
                    paint(&colors.label, &lbl)
                )));
            }
        }
    }

    // 3. Model-scoped secondary buckets (e.g. `3p 5h 15%`)
    if d.show_model_scoped_usage {
        for (idx, sw) in usage.scoped_windows.iter().enumerate() {
            if let Some(pct) = sw.percent {
                let pace = paces.scoped.get(idx).copied().flatten();
                let col = pick_usage_color(ctx, pct, pace);
                let arrow = if pace.is_some_and(UsagePace::is_alert) {
                    "▲"
                } else {
                    ""
                };
                elements.push(RenderedElement::plain(format!(
                    "{} {}",
                    paint(&colors.label, &sw.label),
                    paint(col, &format!("{pct}%{arrow}"))
                )));
            }
        }
    }

    // 4. Balance / AI Credits bucket
    if let Some(bal) = &usage.balance_label
        && !bal.is_empty()
    {
        elements.push(RenderedElement::plain(paint(&colors.usage, bal)));
    }

    elements
}

/// Render compact usage summary (`Usage 30%`) for `Compact` header mode.
#[must_use]
pub fn render_compact_usage(ctx: &RenderContext, now_ms: i64) -> Option<String> {
    let d = &ctx.config.display;
    if !d.show_usage {
        return None;
    }
    let usage = ctx.usage_data.as_ref()?;
    let paces = resolve_usage_paces(usage, &usage.scoped_windows, d, now_ms);

    if let Some(pct) = usage.five_hour.or(usage.seven_day) {
        let pace = if usage.five_hour.is_some() {
            paces.five_hour
        } else {
            paces.seven_day
        };
        let col = pick_usage_color(ctx, pct, pace);
        let arrow = if pace.is_some_and(UsagePace::is_alert) {
            "▲"
        } else {
            ""
        };
        let text = if pct >= 100 {
            t(ctx.config.language, MessageKey::StatusLimitReached).to_owned()
        } else {
            format!("{pct}%{arrow}")
        };
        return Some(format!(
            "{} {}",
            paint(
                &ctx.config.colors.label,
                t(ctx.config.language, MessageKey::LabelUsage)
            ),
            paint(col, &text)
        ));
    }

    usage
        .balance_label
        .as_deref()
        .map(|b| paint(&ctx.config.colors.usage, b))
}

fn pick_usage_color(ctx: &RenderContext, pct: u8, pace: Option<UsagePace>) -> &HudColorValue {
    let d = &ctx.config.display;
    let c = &ctx.config.colors;
    let pf = f64::from(pct);
    if pct >= 100 || pace == Some(UsagePace::Critical) || pf >= d.usage_critical_threshold {
        &c.critical
    } else if pace == Some(UsagePace::Warning) || pf >= d.usage_warning_threshold {
        &c.usage_warning
    } else if d.usage_caution_threshold > 0.0 && pf >= d.usage_caution_threshold {
        &c.usage_caution
    } else {
        &c.usage
    }
}

fn format_quota_window_body(
    ctx: &RenderContext,
    pct: u8,
    reset_at_ms: Option<i64>,
    window_ms: i64,
    pace: Option<UsagePace>,
    cells: usize,
    now_ms: i64,
) -> String {
    let d = &ctx.config.display;
    let colors = &ctx.config.colors;
    let lang = ctx.config.language;
    let col = pick_usage_color(ctx, pct, pace);

    let reset_suffix = reset_at_ms
        .and_then(|r| format_reset_clause(ctx, r, window_ms, now_ms))
        .map(|s| paint(&colors.label, &format!("({s})")));

    let arrow = if pace.is_some_and(UsagePace::is_alert) {
        "▲"
    } else {
        ""
    };
    let val_text = match d.usage_value {
        UsageValueMode::Percent => format!("{pct}%{arrow}"),
        UsageValueMode::Remaining => format!("{}% left{arrow}", 100u8.saturating_sub(pct)),
    };

    let mut parts = Vec::new();
    if d.usage_bar_enabled && !d.usage_compact {
        parts.push(render_progress_bar(pct, cells, col, colors));
    }
    parts.push(paint(col, &val_text));
    if pct >= 100 {
        parts.push(paint(
            &colors.critical,
            t(lang, MessageKey::StatusLimitReached),
        ));
    }
    if !d.usage_compact
        && let Some(suf) = reset_suffix
    {
        parts.push(suf);
    }
    parts.join(" ")
}

fn format_reset_clause(
    ctx: &RenderContext,
    reset_at_ms: i64,
    window_ms: i64,
    now_ms: i64,
) -> Option<String> {
    let remaining_ms = reset_at_ms - now_ms;
    if remaining_ms <= 0 {
        return None;
    }
    let d = &ctx.config.display;
    let lang = ctx.config.language;
    let rel_str = format_duration_short(remaining_ms);
    let abs_clock = format_wall_clock(reset_at_ms, d.hour_cycle, d.show_clock_seconds);
    let abs_phrase = interpolate(
        t(lang, MessageKey::FormatAbsoluteTime),
        &[("time", &abs_clock)],
    );
    let elapsed_pct = if window_ms > 0 {
        let elapsed = (window_ms - remaining_ms).clamp(0, window_ms);
        ((elapsed as f64 / window_ms as f64) * 100.0).round() as u64
    } else {
        0
    };
    let elapsed_phrase = interpolate(
        t(lang, MessageKey::FormatElapsed),
        &[("value", &elapsed_pct.to_string())],
    );

    let out = match d.time_format {
        TimeFormatMode::Relative => {
            if d.show_reset_label {
                format!("{} {rel_str}", t(lang, MessageKey::FormatResetsIn))
            } else {
                rel_str
            }
        }
        TimeFormatMode::Absolute => {
            if d.show_reset_label {
                format!("{} {abs_phrase}", t(lang, MessageKey::FormatResets))
            } else {
                abs_clock
            }
        }
        TimeFormatMode::Both => {
            if d.show_reset_label {
                format!(
                    "{} {rel_str}, {abs_phrase}",
                    t(lang, MessageKey::FormatResetsIn)
                )
            } else {
                format!("{rel_str}, {abs_clock}")
            }
        }
        TimeFormatMode::Elapsed => elapsed_phrase,
        TimeFormatMode::ElapsedAndAbsolute => format!("{elapsed_phrase}, {abs_phrase}"),
    };
    Some(out)
}

fn format_wall_clock(ts_ms: i64, cycle: HourCycleMode, show_seconds: bool) -> String {
    let Some(dt) = Local.timestamp_millis_opt(ts_ms).single() else {
        return "--:--".to_owned();
    };
    let h24 = dt.hour();
    let m = dt.minute();
    let s = dt.second();

    match cycle {
        HourCycleMode::H12 | HourCycleMode::H11 => {
            let suffix = if h24 >= 12 { "PM" } else { "AM" };
            let h = if cycle == HourCycleMode::H11 {
                h24 % 12
            } else {
                let rem = h24 % 12;
                if rem == 0 { 12 } else { rem }
            };
            if show_seconds {
                format!("{h}:{m:02}:{s:02} {suffix}")
            } else {
                format!("{h}:{m:02} {suffix}")
            }
        }
        HourCycleMode::Auto | HourCycleMode::H23 | HourCycleMode::H24 => {
            let h = if cycle == HourCycleMode::H24 && h24 == 0 {
                24
            } else {
                h24
            };
            if show_seconds {
                format!("{h:02}:{m:02}:{s:02}")
            } else {
                format!("{h:02}:{m:02}")
            }
        }
    }
}

/// Render `PromptCache` TTL / warm state element.
#[must_use]
pub fn render_prompt_cache_element(ctx: &RenderContext, now_ms: i64) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_prompt_cache {
        return None;
    }
    let lang = ctx.config.language;
    let lbl = &format!("{} ⏱", t(lang, MessageKey::LabelPromptCache));
    let colors = &ctx.config.colors;

    let expires_ms = ctx
        .stdin
        .prompt_cache
        .as_ref()
        .and_then(|pc| pc.expires_at)
        .filter(|e| e.is_finite() && *e > 0.0)
        .map(|e| {
            if e > 1_000_000_000_000.0 {
                e as i64
            } else {
                (e * 1000.0) as i64
            }
        })
        .or_else(|| {
            let observed = ctx
                .stdin
                .context_window
                .as_ref()
                .and_then(|w| w.current_usage.as_ref())
                .and_then(|u| u.cache_read_input_tokens)
                .unwrap_or(0)
                > 0
                || ctx.transcript.derived_cache_hit_ratio.is_some();
            if observed {
                ctx.transcript
                    .last_assistant_response_ms
                    .map(|last| last + DEFAULT_CACHE_TTL_MS)
            } else {
                None
            }
        })?;

    let rem = expires_ms - now_ms;
    if rem <= 0 {
        return Some(RenderedElement::plain(format!(
            "{} {}",
            paint(&colors.label, lbl),
            paint(&colors.warning, t(lang, MessageKey::StatusExpired))
        )));
    }

    let detail = match d.prompt_cache_format {
        PromptCacheFormat::Relative => format_duration_short(rem),
        PromptCacheFormat::Absolute => {
            let clk = format_wall_clock(expires_ms, d.hour_cycle, d.show_clock_seconds);
            interpolate(t(lang, MessageKey::FormatUntilTime), &[("time", &clk)])
        }
    };
    Some(RenderedElement::plain(format!(
        "{} {}",
        paint(&colors.label, lbl),
        paint(&colors.context, &detail)
    )))
}

/// Render `CacheHitRate` percentage element.
#[must_use]
pub fn render_cache_hit_rate_element(ctx: &RenderContext) -> Option<RenderedElement> {
    if !ctx.config.display.show_cache_hit_rate {
        return None;
    }
    let ratio = ctx
        .stdin
        .prompt_cache
        .as_ref()
        .and_then(|pc| pc.hit_ratio)
        .filter(|r| r.is_finite() && *r >= 0.0)
        .or_else(|| {
            let cur = ctx
                .stdin
                .context_window
                .as_ref()
                .and_then(|w| w.current_usage.as_ref())?;
            let cr = cur.cache_read_input_tokens.unwrap_or(0);
            let denom = cur
                .input_tokens
                .unwrap_or(0)
                .saturating_add(cur.cache_creation_input_tokens.unwrap_or(0))
                .saturating_add(cr);
            if denom > 0 && cr > 0 {
                Some(cr as f64 / denom as f64)
            } else {
                None
            }
        })
        .or(ctx.transcript.derived_cache_hit_ratio)?;

    let pct = ratio.clamp(0.0, 1.0) * 100.0;
    let lbl = t(ctx.config.language, MessageKey::LabelCacheHitRate);
    Some(RenderedElement::plain(format!(
        "{} {}",
        paint(&ctx.config.colors.label, lbl),
        paint(&ctx.config.colors.context, &format!("{pct:.1}%"))
    )))
}

/// Render `Memory` (`Approx RAM`) progress bar element.
#[must_use]
pub fn render_memory_element(ctx: &RenderContext, width: Option<usize>) -> Option<RenderedElement> {
    if !ctx.config.display.show_memory_usage {
        return None;
    }
    let mem = ctx.memory_usage?;
    let colors = &ctx.config.colors;
    let lbl = t(ctx.config.language, MessageKey::LabelApproxRam).to_owned();
    let col = if mem.used_percent >= 90 {
        &colors.critical
    } else if mem.used_percent >= 75 {
        &colors.warning
    } else {
        &colors.usage
    };
    let bar = render_progress_bar(mem.used_percent, bar_cells(width), col, colors);
    let detail = format!(
        "{} / {} ({}%)",
        format_bytes(mem.used_bytes),
        format_bytes(mem.total_bytes),
        mem.used_percent
    );
    Some(RenderedElement::metered(
        lbl,
        format!("{bar} {}", paint(col, &detail)),
        &colors.label,
    ))
}

/// Render `SessionTokens` (and optional `Last turn` tokens).
#[must_use]
pub fn render_session_tokens_element(ctx: &RenderContext) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_session_tokens && !d.show_last_turn_tokens {
        return None;
    }
    let lang = ctx.config.language;
    let colors = &ctx.config.colors;
    let mut parts = Vec::new();

    if d.show_session_tokens {
        if let Some(st) = ctx.transcript.session_tokens {
            let tot = format_tokens_short(st.total());
            let cache = st
                .cache_read_tokens
                .saturating_add(st.cache_creation_tokens);
            let seg = format!(
                "{} {tot} ({}: {}, {}: {}, {}: {})",
                t(lang, MessageKey::LabelTokens),
                t(lang, MessageKey::FormatIn),
                format_tokens_short(st.input_tokens),
                t(lang, MessageKey::FormatCache),
                format_tokens_short(cache),
                t(lang, MessageKey::FormatOut),
                format_tokens_short(st.output_tokens)
            );
            parts.push(paint(&colors.label, &seg));
        } else if let Some(cw) = &ctx.stdin.context_window {
            let tot_in = cw.total_input_tokens.unwrap_or(0);
            let tot_out = cw.total_output_tokens.unwrap_or(0);
            let sum = tot_in.saturating_add(tot_out);
            if sum > 0 {
                let seg = format!(
                    "{} {} ({}: {}, {}: {})",
                    t(lang, MessageKey::LabelTokens),
                    format_tokens_short(sum),
                    t(lang, MessageKey::FormatIn),
                    format_tokens_short(tot_in),
                    t(lang, MessageKey::FormatOut),
                    format_tokens_short(tot_out)
                );
                parts.push(paint(&colors.label, &seg));
            }
        }
    }

    if d.show_last_turn_tokens
        && let Some(lt) = ctx.transcript.last_turn_tokens
    {
        let seg = format!(
            "{} {}",
            t(lang, MessageKey::LabelLastTurn),
            format_tokens_short(lt.total())
        );
        parts.push(paint(&colors.label, &seg));
    }

    (!parts.is_empty()).then(|| RenderedElement::plain(parts.join(" │ ")))
}

/// Render `SessionTime` (`Started HH:MM │ Last reply 12s ago`).
#[must_use]
pub fn render_session_time_element(ctx: &RenderContext, now_ms: i64) -> Option<RenderedElement> {
    let d = &ctx.config.display;
    if !d.show_session_start_date && !d.show_last_response_at {
        return None;
    }
    let lang = ctx.config.language;
    let colors = &ctx.config.colors;
    let mut parts = Vec::new();

    if d.show_session_start_date
        && let Some(start_ms) = ctx.transcript.session_start_ms
    {
        let clk = Local
            .timestamp_millis_opt(start_ms)
            .single()
            .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "—".to_owned());
        parts.push(paint(
            &colors.label,
            &format!("{}: {clk}", t(lang, MessageKey::LabelSessionStarted)),
        ));
    }

    if d.show_last_response_at
        && let Some(last_ms) = ctx.transcript.last_assistant_response_ms
    {
        let delta = now_ms.saturating_sub(last_ms);
        let rel = if delta < 5_000 {
            t(lang, MessageKey::FormatJustNow).to_owned()
        } else {
            interpolate(
                t(lang, MessageKey::FormatRelativeTime),
                &[("value", &format_duration_short(delta))],
            )
        };
        parts.push(paint(
            &colors.label,
            &format!("{}: {rel}", t(lang, MessageKey::LabelLastReply)),
        ));
    }

    (!parts.is_empty()).then(|| RenderedElement::plain(parts.join(" │ ")))
}
