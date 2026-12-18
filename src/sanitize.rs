use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;

/// Strip ANSI escape sequences (CSI, OSC, two-byte ESC), C0/C1 control codes,
/// and Unicode bidirectional overrides/isolates/marks from untrusted display text.
pub fn sanitize_display_text(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut cleaned = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() {
                let next = bytes[i + 1];
                if next == b'[' {
                    // CSI: ESC [ [0-?]* [ -/]* [@-~]
                    let mut j = i + 2;
                    while j < bytes.len() && (0x30..=0x3f).contains(&bytes[j]) {
                        j += 1;
                    }
                    while j < bytes.len() && (0x20..=0x2f).contains(&bytes[j]) {
                        j += 1;
                    }
                    if j < bytes.len() && (0x40..=0x7e).contains(&bytes[j]) {
                        i = j + 1;
                        continue;
                    }
                } else if next == b']' {
                    // OSC: ESC ] ... (BEL or ESC \)
                    let mut j = i + 2;
                    let mut closed = false;
                    while j < bytes.len() {
                        if bytes[j] == 0x07 {
                            i = j + 1;
                            closed = true;
                            break;
                        }
                        if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                            i = j + 2;
                            closed = true;
                            break;
                        }
                        if bytes[j] == 0x1b {
                            break;
                        }
                        j += 1;
                    }
                    if closed {
                        continue;
                    }
                } else if (0x40..=0x5f).contains(&next) {
                    // 2-byte ESC sequence: ESC [@-_]
                    i += 2;
                    continue;
                }
            }
            // Drop bare ESC
            i += 1;
            continue;
        }

        let Some(rest) = input.get(i..) else {
            break;
        };
        let Some(ch) = rest.chars().next() else {
            break;
        };
        if !is_control_or_bidi(ch) {
            cleaned.push(ch);
        }
        i += ch.len_utf8();
    }

    cleaned
}

fn is_control_or_bidi(ch: char) -> bool {
    let cp = ch as u32;
    cp <= 0x1f
        || (0x7f..=0x9f).contains(&cp)
        || cp == 0x061c
        || cp == 0x200e
        || cp == 0x200f
        || (0x202a..=0x202e).contains(&cp)
        || (0x2066..=0x2069).contains(&cp)
        || (0x206a..=0x206f).contains(&cp)
}

/// Truncate a string on grapheme cluster boundaries, appending `suffix` when cut.
pub fn truncate_graphemes(input: &str, max_length: usize, suffix: &str) -> String {
    if max_length == 0 {
        return String::new();
    }
    let graphemes: Vec<&str> = input.graphemes(true).collect();
    if graphemes.len() <= max_length {
        return input.to_owned();
    }
    let suffix_len = suffix.graphemes(true).count();
    if suffix_len >= max_length {
        return graphemes.into_iter().take(max_length).collect();
    }
    let keep = max_length - suffix_len;
    let mut out: String = graphemes.into_iter().take(keep).collect();
    out.push_str(suffix);
    out
}

/// Truncate with default `...` ellipsis when `input` exceeds `max_length` graphemes.
pub fn truncate_ellipsis(input: &str, max_length: usize) -> String {
    truncate_graphemes(input, max_length, "...")
}

/// Sanitize, trim, and truncate an optional untrusted label.
pub fn display_label(value: Option<&str>, max_length: usize, suffix: &str) -> String {
    let Some(raw) = value else {
        return String::new();
    };
    let sanitized = sanitize_display_text(raw);
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    truncate_graphemes(trimmed, max_length, suffix)
}

/// Convert an absolute file path into an RFC 8089 `file://` URL.
pub fn get_file_href(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    let sanitized = sanitize_display_text(raw);
    if sanitized.is_empty() {
        return None;
    }

    let normalized = sanitized.replace('\\', "/");
    let with_root = if normalized.starts_with('/') {
        normalized
    } else if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        // Windows drive path such as C:/Users/...
        format!("/{normalized}")
    } else {
        return None;
    };

    let mut encoded = String::from("file://");
    if cfg!(windows) {
        // Keep non-ASCII UTF-8 bytes unescaped on Windows to match claude-hud's rawNonAscii.
        for ch in with_root.chars() {
            if ch.is_ascii() {
                push_percent_encoded_ascii(&mut encoded, ch as u8);
            } else {
                encoded.push(ch);
            }
        }
    } else {
        for byte in with_root.as_bytes() {
            push_percent_encoded_ascii(&mut encoded, *byte);
        }
    }
    Some(encoded)
}

fn push_percent_encoded_ascii(out: &mut String, byte: u8) {
    let unreserved = byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'/' | b'-'
                | b'_'
                | b'.'
                | b'~'
                | b':'
                | b'@'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
        );
    if unreserved {
        out.push(byte as char);
    } else {
        let hi = char::from_digit(u32::from(byte >> 4), 16)
            .unwrap_or('0')
            .to_ascii_uppercase();
        let lo = char::from_digit(u32::from(byte & 0x0f), 16)
            .unwrap_or('0')
            .to_ascii_uppercase();
        out.push('%');
        out.push(hi);
        out.push(lo);
    }
}

/// Wrap `text` in an OSC 8 terminal hyperlink if `uri` is a safe `https://` or `file://` URL.
pub fn safe_hyperlink(uri: Option<&str>, text: &str) -> String {
    let Some(raw_uri) = uri else {
        return text.to_owned();
    };
    let cleaned = sanitize_display_text(raw_uri);
    let trimmed = cleaned.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("file://")) {
        return text.to_owned();
    }
    if trimmed.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return text.to_owned();
    }
    format!("\x1b]8;;{trimmed}\x1b\\{text}\x1b]8;;\x1b\\")
}
