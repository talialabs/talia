//! Links to threads as agents get them (`packages/shared/src/threadLinks.ts`).

use talia_prims::js;

const HOSTED: &str = "https://app.t3.codes/threads/";

/// Characters that would end or change a link's address.
fn is_unsafe(text: &str) -> bool {
    text.chars()
        .any(|c| js::is_js_whitespace(c) || c.is_control() || matches!(c, '<' | '>' | '\\'))
}

/// `hostedSegment`: also what `encodeURIComponent` leaves as it is.
fn hosted_segment(id: &str) -> String {
    let encoded = js::encode_uri_component(id).unwrap_or_default();
    let mut out = String::with_capacity(encoded.len());
    for c in encoded.chars() {
        match c {
            '.' | '!' | '~' | '*' | '\'' | '(' | ')' => {
                out.push_str(&format!("%{:02X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out
}

/// `threadLinkHref`. An environment id with a slash cannot be written in the
/// short form, which splits at the first one.
fn href(environment_id: &str, thread_id: &str) -> String {
    if environment_id.contains('/') || is_unsafe(environment_id) || is_unsafe(thread_id) {
        let (environment, thread) = (hosted_segment(environment_id), hosted_segment(thread_id));
        format!("{HOSTED}{environment}/{thread}")
    } else {
        format!("t3-thread://v2/{environment_id}/{thread_id}")
    }
}

/// Ends within a Windows path, such as `C:` or `C:\Users\me`
/// (`UNFINISHED_DRIVE_PATH`): backslashes there escape nothing. `word` has no
/// spaces.
fn in_drive_path(word: &str) -> bool {
    word.char_indices().any(|(at, c)| {
        let before = word[..at].chars().next_back();
        let starts = before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        let rest = word[at + c.len_utf8()..].strip_prefix(':');
        starts
            && c.is_ascii_alphabetic()
            && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['\\', '/']))
    })
}

/// A title as link text that shows as it is written (`linkLabel`).
fn label(title: &str) -> String {
    let words = title.split(js::is_js_whitespace);
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let mut out = String::with_capacity(title.len());
    for (index, word) in words.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        for (at, c) in word.char_indices() {
            if !matches!(
                c,
                '[' | ']' | '\\' | '*' | '_' | '`' | '~' | '<' | '&' | '|' | '$'
            ) {
                out.push(c);
            } else if in_drive_path(&word[..at]) {
                out.push_str(&format!("&#{};", u32::from(c)));
            } else {
                out.push('\\');
                out.push(c);
            }
        }
    }
    out
}

/// A Markdown link to a thread (`formatThreadLink`).
#[must_use]
pub fn format_thread_link(environment_id: &str, thread_id: &str, title: &str) -> String {
    let (label, href) = (label(title), href(environment_id, thread_id));
    if label.is_empty() {
        format!("<{href}>")
    } else if href.contains(['(', ')']) {
        format!("[{label}](<{href}>)")
    } else {
        format!("[{label}]({href})")
    }
}
