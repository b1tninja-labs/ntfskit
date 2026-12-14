//! Making volume text safe for a terminal: names come from the image, so control characters
//! (which carry escape sequences) and bidirectional controls (which reorder what is shown) are
//! never written raw.

use std::borrow::Cow;

/// C0, DEL, C1 and the bidirectional controls.
pub fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

/// `s` with every unsafe character written as `\u{...}`.
pub fn escape(s: &str) -> Cow<'_, str> {
    if !s.chars().any(is_unsafe) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_unsafe(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// `s` cut so that its escaped form is at most `max` bytes, with `...` added when it was cut.
pub fn clip(s: &str, max: usize) -> String {
    let mut width = 0usize;
    for (at, c) in s.char_indices() {
        width += if is_unsafe(c) {
            c.escape_unicode().len()
        } else {
            c.len_utf8()
        };
        if width > max {
            return format!("{}...", &s[..at]);
        }
    }
    s.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_covers_controls_and_bidi_only() {
        assert_eq!(escape("a b\\c caf\u{e9}"), "a b\\c caf\u{e9}");
        for c in [
            '\0', '\n', '\u{1b}', '\u{7f}', '\u{85}', '\u{9b}', '\u{200e}', '\u{200f}', '\u{202a}',
            '\u{202e}', '\u{2066}', '\u{2069}',
        ] {
            let escaped = escape(&format!("x{c}y")).into_owned();
            assert_eq!(escaped, format!("x\\u{{{:x}}}y", u32::from(c)));
        }
    }

    #[test]
    fn clip_bounds_the_escaped_length() {
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("abcd", 3), "abc...");
        assert_eq!(clip("\u{e9}\u{e9}", 3), "\u{e9}...");
        let controls = "\u{1b}".repeat(1000);
        assert!(escape(&clip(&controls, 100)).len() <= 103);
    }
}
