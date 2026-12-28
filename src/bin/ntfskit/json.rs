//! A hand-written JSON writer: just enough for the one document each command prints.
//!
//! Keys appear in the order they are added, so the output is stable. Strings are escaped per
//! RFC 8259 section 7: quote, backslash and every control character below U+0020; DEL, C1 and the
//! bidirectional controls are escaped too, so the document is safe to print. Text reaches
//! this module as a Rust `String`, so an unpaired UTF-16 surrogate in an NTFS name has already
//! become U+FFFD (`Utf16Le::to_string_lossy`).

use std::fmt::Write as _;

/// `s` as a quoted, escaped JSON string.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if crate::text::is_unsafe(c) => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A JSON array of already serialized items.
pub fn array(items: &[String]) -> String {
    format!("[{}]", items.join(","))
}

/// An object under construction.
#[derive(Default)]
pub struct Obj {
    buf: String,
}

impl Obj {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add `key` with an already serialized `value`.
    pub fn raw(mut self, key: &str, value: &str) -> Self {
        if !self.buf.is_empty() {
            self.buf.push(',');
        }
        self.buf.push_str(&quote(key));
        self.buf.push(':');
        self.buf.push_str(value);
        self
    }

    pub fn str(self, key: &str, value: &str) -> Self {
        self.raw(key, &quote(value))
    }

    pub fn num(self, key: &str, value: u64) -> Self {
        self.raw(key, &value.to_string())
    }

    pub fn bool(self, key: &str, value: bool) -> Self {
        self.raw(key, if value { "true" } else { "false" })
    }

    /// `value` as a string, or `null`.
    pub fn opt_str(self, key: &str, value: Option<&str>) -> Self {
        match value {
            Some(v) => self.str(key, v),
            None => self.raw(key, "null"),
        }
    }

    /// `value` as a number, or `null`.
    pub fn opt_num(self, key: &str, value: Option<u64>) -> Self {
        match value {
            Some(v) => self.num(key, v),
            None => self.raw(key, "null"),
        }
    }

    pub fn finish(self) -> String {
        format!("{{{}}}", self.buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_quotes_backslashes_and_controls() {
        assert_eq!(quote("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(quote("x\ny\rz\t"), r#""x\ny\rz\t""#);
        assert_eq!(quote("\u{0}\u{1f}"), r#""\u0000\u001f""#);
        assert_eq!(quote("caf\u{e9}\u{fffd}"), "\"caf\u{e9}\u{fffd}\"");
    }

    #[test]
    fn escapes_del_c1_and_bidi_controls() {
        assert_eq!(quote("\u{7f}\u{9b}\u{202e}"), r#""\u007f\u009b\u202e""#);
    }

    #[test]
    fn objects_keep_insertion_order() {
        let o = Obj::new()
            .str("b", "x")
            .num("a", 1)
            .bool("c", true)
            .opt_num("d", None)
            .finish();
        assert_eq!(o, r#"{"b":"x","a":1,"c":true,"d":null}"#);
        assert_eq!(array(&["1".into(), "2".into()]), "[1,2]");
        assert_eq!(array(&[]), "[]");
    }
}
