//! The colours of a page, which talia-mcp hands over as upstream does: behind the page's address,
//! for a script in it. Here they become a style of the page.

use serde_json::Value;

const KEY: &str = "#t3-theme=";

/// Undoes `encodeURIComponent`.
fn decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let digit = |byte: Option<u8>| char::from(byte?).to_digit(16);
            let (high, low) = (digit(rest.next())?, digit(rest.next())?);
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

/// Declarations for the page's root. The fonts are this crate's own, not the web app's.
pub(crate) fn variables(fragment: &str) -> String {
    let theme = fragment.strip_prefix(KEY).and_then(decoded);
    let theme: Value = theme
        .and_then(|theme| serde_json::from_str(&theme).ok())
        .unwrap_or_default();
    let mut all = String::new();
    for (name, value) in theme["variables"].as_object().into_iter().flatten() {
        // A viewer's colours come from its client: none may end the style and begin another.
        let is_plain = |text: &str| !text.contains([';', '{', '}', '<', '>', '\\', '"', '\'']);
        if let Some(value) = value.as_str().filter(|value| is_plain(value))
            && name.starts_with("--")
            && is_plain(name)
            && !name.starts_with("--font-")
        {
            all.extend([name, ":", value, ";"]);
        }
    }
    all + "--font-sans:sans-serif;--font-mono:monospace"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_becomes_a_style_and_nothing_else_does() {
        let own = "--font-sans:sans-serif;--font-mono:monospace";
        // {"variables":{"--a":"#fff","--font-sans":"X","--b":"red}</style>","--c":"0.6rem"}}
        let theme = "#t3-theme=%7B%22variables%22%3A%7B%22--a%22%3A%22%23fff%22%2C%22--font-sans%22%3A%22X%22%2C%22--b%22%3A%22red%7D%3C%2Fstyle%3E%22%2C%22--c%22%3A%220.6rem%22%7D%7D";
        assert_eq!(variables(theme), format!("--a:#fff;--c:0.6rem;{own}"));
        for other in ["", "#t=1", "#t3-theme=%", "#t3-theme=%7B"] {
            assert_eq!(variables(other), own, "{other}");
        }
    }
}
