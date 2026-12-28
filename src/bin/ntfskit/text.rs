//! Making volume text safe for a terminal: names come from the image, so control characters
//! (which carry escape sequences), bidirectional controls (which reorder what is shown) and
//! invisible formatting characters (which make two names look alike) are never written raw.
//!
//! The zero-width joiner U+200D is among them, so an emoji sequence joined with it (a family, a
//! profession) is shown as its parts with `\u{200d}` between them and becomes `_` in a host file
//! name: a visible mark of the join was chosen over displaying such names as one glyph.

use std::borrow::Cow;

/// C0, DEL, C1, the bidirectional controls, the line and paragraph separators, the zero-width and
/// invisible formatting characters, the soft hyphen, the byte order mark and the tag characters.
pub fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00ad}'
                | '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}'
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
    fn escape_covers_controls_bidi_and_invisible_characters_only() {
        assert_eq!(escape("a b\\c caf\u{e9}"), "a b\\c caf\u{e9}");
        // Neighbours of the ranges stay as they are.
        for c in [
            '\u{ac}',
            '\u{ae}',
            '\u{200a}',
            '\u{2027}',
            '\u{205f}',
            '\u{2065}',
            '\u{206a}',
            '\u{fefe}',
            '\u{dffff}',
            '\u{e0080}',
        ] {
            assert!(!is_unsafe(c), "{c:?}");
        }
        for c in [
            '\0',
            '\n',
            '\u{1b}',
            '\u{7f}',
            '\u{85}',
            '\u{9b}',
            '\u{200e}',
            '\u{200f}',
            '\u{202a}',
            '\u{202e}',
            '\u{2066}',
            '\u{2069}',
            '\u{2028}',
            '\u{2029}',
            '\u{200b}',
            '\u{200c}',
            '\u{200d}',
            '\u{2060}',
            '\u{2062}',
            '\u{2064}',
            '\u{feff}',
            '\u{ad}',
            '\u{e0000}',
            '\u{e0041}',
            '\u{e007f}',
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
