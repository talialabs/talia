//! What the row of an unsent draft says of what is written in it (`SidebarDraftRow` in the web
//! app's `sidebar/SidebarDraftBlock.tsx`, with `composerFileLinksToPlainText` of
//! `composerInlineTokens.ts`).

use crate::{composer_tokens, quotes};

/// Whether a draft holds something a person put there (`composerDraftHasUserContent`).
#[must_use]
pub fn has_content(words: &str, attachments: usize) -> bool {
    attachments > 0 || words.chars().any(|letter| !quotes::space(letter))
}

/// The one line a draft's row says: the first one written, else the name of its terminal, else how
/// much is attached.
#[must_use]
pub fn preview(words: &str, attachments: usize, terminal: Option<&str>) -> String {
    let mut named = String::with_capacity(words.len());
    let mut at = 0;
    for link in quotes::context_links(words) {
        named.push_str(&words[at..link.range.start]);
        named.push_str(&link.name());
        at = link.range.end;
    }
    named.push_str(&words[at..]);
    let plain = quotes::plain(&file_links(&named));
    let line = plain.trim_matches(quotes::space).split('\n').next();
    match (line.filter(|line| !line.is_empty()), terminal) {
        (Some(line), _) => line.to_owned(),
        (None, Some(terminal)) if attachments == 0 => terminal.to_owned(),
        _ if attachments == 1 => "1 attachment".to_owned(),
        _ => format!("{attachments} attachments"),
    }
}

/// The words with each link to a file as its name (`composerFileLinksToPlainText`).
pub(crate) fn file_links(words: &str) -> String {
    if !words.contains("](") {
        return words.to_owned();
    }
    // The composer reads a link as a mention only before a space, so one may end the words.
    let text = format!("{words} ");
    let mut out = String::with_capacity(words.len());
    let mut copied = 0;
    for (range, path) in composer_tokens::file_links(&text) {
        out.push_str(&words[copied..range.start]);
        out.push_str(composer_tokens::base_name(&path));
        copied = range.end;
    }
    out.push_str(&words[copied..]);
    out
}
