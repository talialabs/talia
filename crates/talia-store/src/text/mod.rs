//! Ports of the JavaScript that upstream runs over stored text, both in its
//! migrations and whenever it writes a message.

mod citations;
mod links;
mod search;
mod tool_images;

pub use search::{cjk_search_pairs, plain_search_text, readable_search_text};
pub(crate) use tool_images::strip_item_image_bytes;

/// What `\s` matches and `String.prototype.trim` removes. Rust's own
/// whitespace differs: it has U+0085 and lacks U+FEFF.
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// `String.prototype.length`.
fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

#[cfg(test)]
mod tests;
