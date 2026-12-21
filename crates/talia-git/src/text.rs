//! The trimming `talia_prims::js` does not have.

/// Upstream's `trimAsciiWhitespace`, which keeps the other spaces git allows
/// in names and paths.
pub(crate) fn ascii_trim(text: &str) -> &str {
    text.trim_matches(['\t', '\n', '\u{b}', '\u{c}', '\r', ' '])
}
