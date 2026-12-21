//! Git's C-quoting of paths (`packages/shared/src/gitPatchPath.ts`).

/// Quotes a path as git does when it needs quoting.
pub(crate) fn quote(path: &str) -> String {
    if !path
        .chars()
        .any(|c| matches!(c, '"' | '\\' | '\u{0}'..='\u{1f}' | '\u{7f}'))
    {
        return path.to_owned();
    }
    let mut body = String::from("\"");
    for character in path.chars() {
        match character {
            '"' => body.push_str("\\\""),
            '\\' => body.push_str("\\\\"),
            '\u{7}' => body.push_str("\\a"),
            '\u{8}' => body.push_str("\\b"),
            '\t' => body.push_str("\\t"),
            '\n' => body.push_str("\\n"),
            '\u{b}' => body.push_str("\\v"),
            '\u{c}' => body.push_str("\\f"),
            '\r' => body.push_str("\\r"),
            '\u{0}'..='\u{1f}' | '\u{7f}' => {
                body.push_str(&format!("\\{:03o}", u32::from(character)));
            }
            other => body.push(other),
        }
    }
    body.push('"');
    body
}

/// Unescapes a path, with or without its quotes.
pub(crate) fn unquote(token: &str) -> String {
    let body = token
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(token)
        .as_bytes();
    let mut bytes = Vec::with_capacity(body.len());
    let mut at = 0;
    while at < body.len() {
        if body[at] != b'\\' {
            bytes.push(body[at]);
            at += 1;
            continue;
        }
        let Some(&escaped) = body.get(at + 1) else {
            bytes.push(b'\\');
            break;
        };
        let named = match escaped {
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            b'a' => Some(7),
            b'b' => Some(8),
            b'f' => Some(12),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(11),
            _ => None,
        };
        if let Some(byte) = named {
            bytes.push(byte);
            at += 2;
            continue;
        }
        match body.get(at + 1..at + 4) {
            Some(digits) if digits.iter().all(|d| (b'0'..=b'7').contains(d)) => {
                let value = digits
                    .iter()
                    .fold(0_u32, |n, d| n * 8 + u32::from(d - b'0'));
                // As a Uint8Array stores it.
                bytes.push((value & 0xff) as u8);
                at += 4;
            }
            // An unknown escape stands for the character itself.
            _ => at += 1,
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
