//! Cutting what a page says down to what goes on the wire.

/// The first `limit` UTF-16 units, without half a character.
#[must_use]
pub fn cut(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (at, character) in text.char_indices() {
        units += character.len_utf16();
        if units > limit {
            return &text[..at];
        }
    }
    text
}

fn is_regional_indicator(character: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&character)
}

/// How long a title may be.
pub(crate) const TITLE_MOST: usize = 512;

/// `truncatePreviewTitle`: 512 units, and no flag cut in half.
#[must_use]
pub fn title(title: &str) -> &str {
    let mut cut = cut(title, TITLE_MOST);
    // Regional indicators pair from the start of a run, so an odd run before
    // the cut splits a flag.
    let run = cut
        .chars()
        .rev()
        .take_while(|&c| is_regional_indicator(c))
        .count();
    let follows = title[cut.len()..].starts_with(is_regional_indicator);
    if run % 2 == 1 && follows {
        let last = cut.chars().next_back().map_or(0, char::len_utf8);
        cut = &cut[..cut.len() - last];
    }
    cut
}

/// `withoutDataPayload`: a `data:` URL carries its content, which can be a
/// whole file.
#[must_use]
pub fn without_data_payload(url: &str) -> String {
    let read: String = url
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let Some(rest) = read
        .get(..5)
        .filter(|scheme| scheme.eq_ignore_ascii_case("data:"))
        .map(|_| &read[5..])
    else {
        return url.to_owned();
    };
    let kind = rest.split([',', ';']).next().unwrap_or_default().trim();
    let word = |part: &str| {
        (1..=64).contains(&part.len())
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
    };
    let kind = match kind.split_once('/') {
        Some((main, sub)) if word(main) && word(sub) => kind,
        _ => "",
    };
    format!("data:{kind},\u{2026}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_by_utf16_units_and_keeps_flags_whole() {
        assert_eq!(cut("a\u{1f600}b", 2), "a");
        assert_eq!(cut("a\u{1f600}b", 3), "a\u{1f600}");
        let flags = "x".repeat(510) + "\u{1f1eb}\u{1f1ee}\u{1f1eb}";
        assert_eq!(title(&flags).chars().count(), 510);
        assert_eq!(
            without_data_payload(" DaTa:text/html;base64,AAAA"),
            "data:text/html,\u{2026}"
        );
        assert_eq!(without_data_payload("http://a/data:x"), "http://a/data:x");
    }
}
