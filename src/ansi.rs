use crate::config::{HudColorName, HudColorValue};
use unicode_segmentation::UnicodeSegmentation;

pub const RESET: &str = "\x1b[0m";
pub const DIM: &str = "\x1b[2m";
const OSC8_CLOSE: &str = "\x1b]8;;\x1b\\";

/// Convert a configured `HudColorValue` into its SGR foreground escape sequence.
#[must_use]
pub fn color_ansi(color: &HudColorValue) -> String {
    match color {
        HudColorValue::Named(HudColorName::Dim) => DIM.to_owned(),
        HudColorValue::Named(HudColorName::Red) => "\x1b[31m".to_owned(),
        HudColorValue::Named(HudColorName::Green) => "\x1b[32m".to_owned(),
        HudColorValue::Named(HudColorName::Yellow) => "\x1b[33m".to_owned(),
        HudColorValue::Named(HudColorName::Magenta) => "\x1b[35m".to_owned(),
        HudColorValue::Named(HudColorName::Cyan) => "\x1b[36m".to_owned(),
        HudColorValue::Named(HudColorName::BrightBlue) => "\x1b[94m".to_owned(),
        HudColorValue::Named(HudColorName::BrightMagenta) => "\x1b[95m".to_owned(),
        HudColorValue::Ansi256(idx) => format!("\x1b[38;5;{idx}m"),
        HudColorValue::Hex(r, g, b) => format!("\x1b[38;2;{r};{g};{b}m"),
    }
}

/// Paint non-empty `text` with `color` and a trailing SGR reset.
#[must_use]
pub fn paint(color: &HudColorValue, text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    format!("{}{text}{RESET}", color_ansi(color))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnsiToken<'a> {
    pub text: &'a str,
    pub is_escape: bool,
}

/// Split an ANSI/OSC-formatted string into escape tokens and plain text tokens.
pub fn tokenize(input: &str) -> Vec<AnsiToken<'_>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == 0x1b
            && let Some(end) = match_escape_end(bytes, i)
        {
            if i > start
                && let Some(plain) = input.get(start..i)
            {
                tokens.push(AnsiToken {
                    text: plain,
                    is_escape: false,
                });
            }
            if let Some(esc) = input.get(i..end) {
                tokens.push(AnsiToken {
                    text: esc,
                    is_escape: true,
                });
            }
            start = end;
            i = end;
            continue;
        }
        i += 1;
    }

    if start < bytes.len()
        && let Some(tail) = input.get(start..)
    {
        tokens.push(AnsiToken {
            text: tail,
            is_escape: false,
        });
    }
    tokens
}

fn match_escape_end(bytes: &[u8], at: usize) -> Option<usize> {
    let next = *bytes.get(at + 1)?;
    if next == b'[' {
        let mut j = at + 2;
        while j < bytes.len() && (0x30..=0x3f).contains(&bytes[j]) {
            j += 1;
        }
        while j < bytes.len() && (0x20..=0x2f).contains(&bytes[j]) {
            j += 1;
        }
        if j < bytes.len() && (0x40..=0x7e).contains(&bytes[j]) {
            return Some(j + 1);
        }
        None
    } else if next == b']' {
        let mut j = at + 2;
        while j < bytes.len() {
            if bytes[j] == 0x07 {
                return Some(j + 1);
            }
            if bytes[j] == 0x1b {
                if bytes.get(j + 1) == Some(&b'\\') {
                    return Some(j + 2);
                }
                return None;
            }
            j += 1;
        }
        None
    } else {
        None
    }
}

fn is_wide(cp: u32) -> bool {
    cp >= 0x1100
        && (cp <= 0x115f
            || cp == 0x2329
            || cp == 0x232a
            || (0x2e80..=0xa4cf).contains(&cp) && cp != 0x303f
            || (0xac00..=0xd7a3).contains(&cp)
            || (0xf900..=0xfaff).contains(&cp)
            || (0xfe10..=0xfe19).contains(&cp)
            || (0xfe30..=0xfe6f).contains(&cp)
            || (0xff00..=0xff60).contains(&cp)
            || (0xffe0..=0xffe6).contains(&cp)
            || (0x1f300..=0x1faff).contains(&cp)
            || (0x20000..=0x3fffd).contains(&cp))
}

fn is_ambiguous(cp: u32) -> bool {
    (0x2010..=0x2027).contains(&cp)
        || (0x2030..=0x205e).contains(&cp)
        || (0x2190..=0x23ff).contains(&cp)
        || (0x2460..=0x24ff).contains(&cp)
        || (0x2500..=0x27bf).contains(&cp)
}

fn is_extended_pictographic(cp: u32) -> bool {
    matches!(
        cp,
        0x231a..=0x231b
            | 0x23e9..=0x23f3
            | 0x23f8..=0x23fa
            | 0x25fd..=0x25fe
            | 0x2614..=0x2615
            | 0x2648..=0x2653
            | 0x267f
            | 0x2693
            | 0x26a0..=0x26a1
            | 0x26aa..=0x26ab
            | 0x26bd..=0x26be
            | 0x26c4..=0x26c5
            | 0x26ce
            | 0x26d4
            | 0x26ea
            | 0x26f2..=0x26f3
            | 0x26f5
            | 0x26fa
            | 0x26fd
            | 0x2705
            | 0x270a..=0x270b
            | 0x2728
            | 0x274c
            | 0x274e
            | 0x2753..=0x2755
            | 0x2757
            | 0x2795..=0x2797
            | 0x27b0
            | 0x27bf
            | 0x2b1b..=0x2b1c
            | 0x2b50
            | 0x2b55
            | 0x1f000..=0x1faff
    )
}

fn is_combining_mark(cp: u32) -> bool {
    (0x0300..=0x036f).contains(&cp)
        || (0x0483..=0x0489).contains(&cp)
        || (0x0591..=0x05bd).contains(&cp)
        || (0x0610..=0x061a).contains(&cp)
        || (0x064b..=0x065f).contains(&cp)
        || (0x1ab0..=0x1aff).contains(&cp)
        || (0x1dc0..=0x1dff).contains(&cp)
        || (0x20d0..=0x20ff).contains(&cp)
        || (0xfe20..=0xfe2f).contains(&cp)
}

pub fn grapheme_width(grapheme: &str, ambiguous_wide: bool) -> usize {
    if grapheme.chars().all(char::is_control) {
        return 0;
    }
    if grapheme
        .chars()
        .any(|ch| is_extended_pictographic(ch as u32))
    {
        return 2;
    }

    let mut width = 0usize;
    for ch in grapheme.chars() {
        let cp = ch as u32;
        let is_modifier = is_combining_mark(cp)
            || cp == 0x200d
            || (0xfe00..=0xfe0f).contains(&cp)
            || (0xe0100..=0xe01ef).contains(&cp);
        if is_modifier {
            continue;
        }
        let w = if is_wide(cp) || (ambiguous_wide && is_ambiguous(cp)) {
            2
        } else {
            1
        };
        if w > width {
            width = w;
        }
    }
    width
}

/// Terminal cells occupied by plain text (containing no ANSI escape sequences).
pub fn text_width(text: &str, ambiguous_wide: bool) -> usize {
    text.graphemes(true)
        .map(|seg| grapheme_width(seg, ambiguous_wide))
        .sum()
}

/// Terminal cells occupied by an ANSI/OSC-formatted string.
pub fn visible_width(input: &str, ambiguous_wide: bool) -> usize {
    tokenize(input)
        .into_iter()
        .filter(|tok| !tok.is_escape)
        .map(|tok| text_width(tok.text, ambiguous_wide))
        .sum()
}

/// Remove all ANSI CSI and OSC escape sequences from `input`.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for tok in tokenize(input) {
        if !tok.is_escape {
            out.push_str(tok.text);
        }
    }
    out
}

fn slice_to_width(input: &str, width: usize, ambiguous_wide: bool) -> String {
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0usize;
    for tok in tokenize(input) {
        if tok.is_escape {
            result.push_str(tok.text);
            continue;
        }
        for seg in tok.text.graphemes(true) {
            used += grapheme_width(seg, ambiguous_wide);
            if used > width {
                return result;
            }
            result.push_str(seg);
        }
    }
    result
}

fn osc8_url(escape_seq: &str) -> Option<&str> {
    let rest = escape_seq.strip_prefix("\x1b]8;;")?;
    if let Some(url) = rest.strip_suffix("\x07") {
        Some(url)
    } else {
        rest.strip_suffix("\x1b\\")
    }
}

fn close_open_hyperlink(kept: &str) -> &'static str {
    let mut open = false;
    for tok in tokenize(kept) {
        if tok.is_escape
            && let Some(url) = osc8_url(tok.text)
        {
            open = !url.is_empty();
        }
    }
    if open { OSC8_CLOSE } else { "" }
}

/// Truncate an ANSI/OSC string to fit within `width` cells, safely closing open OSC 8 links.
pub fn truncate_to_width(input: &str, width: usize, ambiguous_wide: bool) -> String {
    if width == 0 || visible_width(input, ambiguous_wide) <= width {
        return input.to_owned();
    }
    let suffix = if width >= 3 {
        "...".to_owned()
    } else {
        ".".repeat(width)
    };
    let kept = slice_to_width(input, width.saturating_sub(suffix.len()), ambiguous_wide);
    let close_link = close_open_hyperlink(&kept);
    format!("{kept}{close_link}{suffix}{RESET}")
}

#[derive(Debug, Clone)]
struct WrapPart {
    separator: String,
    text: String,
}

fn split_at_separators(line: &str) -> Vec<WrapPart> {
    let mut parts: Vec<WrapPart> = Vec::new();
    let mut separator = String::new();
    let mut part_start = 0usize;
    let mut offset = 0usize;
    let mut in_link = false;

    for tok in tokenize(line) {
        if tok.is_escape {
            if let Some(url) = osc8_url(tok.text) {
                in_link = !url.is_empty();
            }
        } else if !in_link {
            let mut search_from = 0usize;
            while let Some((rel_pos, sep)) = find_next_separator(&tok.text[search_from..]) {
                let at = offset + search_from + rel_pos;
                if let Some(slice) = line.get(part_start..at) {
                    parts.push(WrapPart {
                        separator,
                        text: slice.to_owned(),
                    });
                }
                separator = sep.to_owned();
                part_start = at + sep.len();
                search_from += rel_pos + sep.len();
            }
        }
        offset += tok.text.len();
    }

    if let Some(tail) = line.get(part_start..) {
        parts.push(WrapPart {
            separator,
            text: tail.to_owned(),
        });
    }

    // Keep a leading "[Provider | Model]" badge intact without splitting inside `[...]`.
    if let Some(first_part) = parts.first() {
        let first_plain = strip_ansi(&first_part.text);
        if first_plain.trim_start().starts_with('[') && !first_plain.contains(']') {
            let mut end = 1usize;
            while end < parts.len() && !strip_ansi(&parts[end - 1].text).contains(']') {
                end += 1;
            }
            let mut badge = String::new();
            for p in &parts[..end] {
                badge.push_str(&p.separator);
                badge.push_str(&p.text);
            }
            let mut merged = Vec::with_capacity(parts.len() - end + 1);
            merged.push(WrapPart {
                separator: String::new(),
                text: badge,
            });
            merged.extend_from_slice(&parts[end..]);
            return merged;
        }
    }

    parts
}

fn find_next_separator(haystack: &str) -> Option<(usize, &'static str)> {
    let a = haystack.find(" | ").map(|pos| (pos, " | "));
    let b = haystack.find(" │ ").map(|pos| (pos, " │ "));
    match (a, b) {
        (Some(pa), Some(pb)) => {
            if pa.0 <= pb.0 {
                Some(pa)
            } else {
                Some(pb)
            }
        }
        (Some(pa), None) => Some(pa),
        (None, Some(pb)) => Some(pb),
        (None, None) => None,
    }
}

/// Wrap `line` at HUD segment separators (` | ` or ` │ `) so each line fits within `width` cells.
pub fn wrap_to_width(line: &str, width: usize, ambiguous_wide: bool) -> Vec<String> {
    if width == 0 || visible_width(line, ambiguous_wide) <= width {
        return vec![line.to_owned()];
    }
    let parts = split_at_separators(line);
    if parts.len() <= 1 {
        return vec![truncate_to_width(line, width, ambiguous_wide)];
    }

    let mut lines = Vec::new();
    let mut current = parts[0].text.clone();
    for part in &parts[1..] {
        let candidate = format!("{current}{}{}", part.separator, part.text);
        if visible_width(&candidate, ambiguous_wide) <= width {
            current = candidate;
        } else {
            lines.push(truncate_to_width(&current, width, ambiguous_wide));
            current = part.text.clone();
        }
    }
    if !current.is_empty() {
        lines.push(truncate_to_width(&current, width, ambiguous_wide));
    }
    lines
}

/// Render a dim horizontal separator rule `width` cells wide (`─` is 2 cells wide on CJK locales).
pub fn separator_line(width: usize, ambiguous_wide: bool) -> String {
    let cells_per_dash = if ambiguous_wide { 2 } else { 1 };
    let count = (width / cells_per_dash).max(1);
    format!("{DIM}{}{RESET}", "─".repeat(count))
}
