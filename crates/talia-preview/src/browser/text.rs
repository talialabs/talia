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

/// `address` with its backslash escapes read, as the tree quotes a value.
fn unescaped(address: &str) -> String {
    let mut out = String::with_capacity(address.len());
    let mut chars = address.chars();
    while let Some(char) = chars.next() {
        if char != '\\' {
            out.push(char);
            continue;
        }
        let mut rest = chars.clone();
        let Some(code) = rest.next().filter(|&code| code != '\n') else {
            out.push(char);
            continue;
        };
        let digits = match code {
            'x' | 'X' => 2,
            'u' | 'U' => 4,
            _ => 0,
        };
        let hex: String = rest.clone().take(digits).collect();
        let point = (digits > 0 && hex.len() == digits)
            .then(|| u32::from_str_radix(&hex, 16).ok())
            .flatten();
        if let Some(point) = point {
            out.push(char::from_u32(point).unwrap_or('\u{fffd}'));
            chars = rest;
            chars.nth(digits - 1);
            continue;
        }
        // Another escape cannot decode to what starts a scheme.
        out.push(match code {
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            '"' | '\\' => code,
            _ => '\u{1}',
        });
        chars = rest;
    }
    out
}

/// `withoutDataPayload`: a `data:` URL carries its content, which can be a
/// whole file. The scheme is read as a browser would, also in a quoted value of
/// the tree.
#[must_use]
pub fn without_data_payload(url: &str) -> String {
    let quoteless = url.strip_prefix(['"', '\'']).unwrap_or(url);
    let read: String = unescaped(quoteless)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .skip_while(|&c| c <= ' ')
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

/// A message of the browser's own, without what a `data:` address it quotes
/// carries: from the first one on, the rest goes (`consoleText`).
pub fn without_data_in(message: &str) -> String {
    let found = message.char_indices().find(|&(at, _)| {
        let starts = message[at..]
            .get(..5)
            .is_some_and(|word| word.eq_ignore_ascii_case("data:"));
        let own = !message[..at]
            .chars()
            .next_back()
            .is_some_and(|char| char.is_ascii_alphanumeric());
        starts && own && message[at..].contains([',', ';'])
    });
    match found {
        Some((at, _)) => format!("{}{}", &message[..at], without_data_payload(&message[at..])),
        None => message.to_owned(),
    }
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
