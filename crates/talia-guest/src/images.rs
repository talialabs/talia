//! Which pictures of this machine a guest may load: those a reply shows that
//! the guest was sent, and nothing else (`repliesShowImage`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use pulldown_cmark::{Event, Options, Parser, Tag};
use talia_contracts::GuestShareId;
use talia_prims::js::decode_uri_component;

/// Shares without an open stream whose replies are still kept.
const SHARES_LIMIT: usize = 64;

/// Whether the first bytes are those of the type.
pub(crate) fn matches_signature(mime_type: &str, header: &[u8]) -> bool {
    match mime_type {
        "image/png" => header.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => header.starts_with(b"\xff\xd8\xff"),
        "image/gif" => header.starts_with(b"GIF8"),
        "image/webp" => header.starts_with(b"RIFF") && header.get(8..12) == Some(b"WEBP"),
        _ => false,
    }
}

/// The type of a picture a guest may ask for by its path (`guestHostImageType`).
/// Never one on the network: that would make this machine reach out to another.
pub(crate) fn host_image_type(path: &str) -> Option<&'static str> {
    let absolute = path.starts_with('/') && !path.starts_with("//") && !path.starts_with("/\\");
    if !absolute {
        return None;
    }
    match path.rsplit('.').next()?.to_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Whether the text could show a picture at all.
fn has_image_syntax(text: &str) -> bool {
    text.contains("![") || find_img(text).is_some()
}

/// Where the first `<img` starts, in any case.
fn find_img(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    { bytes.windows(4) }.position(|four| four.eq_ignore_ascii_case(b"<img"))
}

/// What the attribute `src` of each `<img>` says. One that a comment or an
/// attribute only names is no element, and nothing shows it.
fn html_sources(mut html: &str, found: &mut Vec<String>) {
    while let Some(at) = html.find('<') {
        html = &html[at + 1..];
        if let Some(comment) = html.strip_prefix("!--") {
            match comment_end(comment) {
                Some(rest) => html = rest,
                None => return,
            }
            continue;
        }
        let closing = html.strip_prefix('/');
        if !closing
            .unwrap_or(html)
            .starts_with(|c: char| c.is_ascii_alphabetic())
        {
            // `<!x`, `<?x` and `</ x` are comments up to the next `>`.
            if closing.is_some() || html.starts_with(['!', '?']) {
                match html.split_once('>') {
                    Some((_, rest)) => html = rest,
                    None => return,
                }
            }
            continue;
        }
        let tag = closing.unwrap_or(html);
        let end = tag.find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'));
        let (name, rest) = tag.split_at(end.unwrap_or(tag.len()));
        // The `src` of a closing tag says nothing.
        let is_img = closing.is_none() && name.eq_ignore_ascii_case("img");
        html = rest;
        let mut source = None;
        loop {
            html = html.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
            if html.is_empty() || html.starts_with('>') {
                break;
            }
            let end = html.find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '>' | '/'));
            let (name, rest) = html.split_at(end.unwrap_or(html.len()).max(1).min(html.len()));
            html = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let Some(value) = html.strip_prefix('=') else {
                continue;
            };
            let value = value.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
            let (value, rest) = match quote {
                Some(quote) => match value[1..].split_once(quote) {
                    Some(split) => split,
                    // No end: it is no tag.
                    None => return,
                },
                None => {
                    let end = value.find(|c: char| c.is_ascii_whitespace() || c == '>');
                    value.split_at(end.unwrap_or(value.len()))
                }
            };
            if name.eq_ignore_ascii_case("src") && source.is_none() {
                source = Some(value.replace("&amp;", "&"));
            }
            html = rest;
        }
        found.extend(source.filter(|_| is_img));
    }
}

/// What follows the comment whose `<!--` stands before `text`.
fn comment_end(text: &str) -> Option<&str> {
    if let Some(rest) = text.strip_prefix('>').or_else(|| text.strip_prefix("->")) {
        return Some(rest);
    }
    let ends = |end: &str| text.find(end).map(|at| (at, &text[at + end.len()..]));
    [ends("-->"), ends("--!>")]
        .into_iter()
        .flatten()
        .min_by_key(|(at, _)| *at)
        .map(|(_, rest)| rest)
}

/// The sources of the pictures a reply shows (`chatMarkdownImageSources`).
/// Those of a `<picture>` for another theme are not among them.
fn image_sources(text: &str) -> Vec<String> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let mut found = Vec::new();
    // A tag may span the lines a block of HTML comes in.
    let mut html = String::new();
    for event in Parser::new_ext(text, options) {
        if let Event::Html(part) | Event::InlineHtml(part) = &event {
            html.push_str(part);
            continue;
        }
        html_sources(&std::mem::take(&mut html), &mut found);
        if let Event::Start(Tag::Image { dest_url, .. }) = event {
            found.push(dest_url.into_string());
        }
    }
    html_sources(&html, &mut found);
    found
}

/// The path on this machine that a source names (`markdownDestinationHostPath`).
fn host_path(source: &str) -> Option<String> {
    let source = source.trim_matches([' ', '\t', '\r', '\n']);
    let decoded = |path: &str| decode_uri_component(path).unwrap_or_else(|_| path.to_owned());
    if source
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
    {
        let url = url::Url::parse(source).ok()?;
        let local = url
            .host_str()
            .is_none_or(|host| host.is_empty() || host == "localhost");
        return local.then(|| decoded(url.path()));
    }
    let end = source.find(['#', '?']).unwrap_or(source.len());
    Some(decoded(&source[..end]))
}

/// A reply that was sent, and the paths it shows once somebody asked.
struct Reply {
    text: String,
    paths: OnceLock<Vec<String>>,
}

impl Reply {
    fn shows(&self, path: &str) -> bool {
        let read = || {
            let sources = image_sources(&self.text);
            sources
                .iter()
                .filter_map(|source| host_path(source))
                .collect()
        };
        self.paths
            .get_or_init(read)
            .iter()
            .any(|shown| shown == path)
    }
}

#[derive(Default)]
struct Share {
    open_streams: usize,
    /// By thread and item: a fork shows replies of other threads.
    replies: HashMap<(String, String), Arc<Reply>>,
}

/// The replies with pictures that each share's guest was sent. A new link on
/// the same thread starts empty.
#[derive(Clone, Default)]
pub(crate) struct SentReplies(Arc<Mutex<HashMap<GuestShareId, Share>>>);

/// Keeps a share's replies while its stream is open.
pub(crate) struct OpenStream {
    sent: SentReplies,
    share_id: GuestShareId,
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        if let Some(share) = self.sent.shares().get_mut(&self.share_id) {
            share.open_streams -= 1;
        }
    }
}

impl SentReplies {
    fn shares(&self) -> MutexGuard<'_, HashMap<GuestShareId, Share>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn share<'a>(
        shares: &'a mut HashMap<GuestShareId, Share>,
        share_id: &GuestShareId,
    ) -> &'a mut Share {
        if !shares.contains_key(share_id) && shares.len() >= SHARES_LIMIT {
            let closed = shares.iter().find(|(_, share)| share.open_streams == 0);
            if let Some(closed) = closed.map(|(id, _)| id.clone()) {
                shares.remove(&closed);
            }
        }
        shares.entry(share_id.clone()).or_default()
    }

    pub(crate) fn open(&self, share_id: &GuestShareId) -> OpenStream {
        Self::share(&mut self.shares(), share_id).open_streams += 1;
        OpenStream {
            sent: self.clone(),
            share_id: share_id.clone(),
        }
    }

    /// Notes a reply on its way to the guest. One that was edited to show no
    /// picture any more allows none.
    pub(crate) fn note(&self, share_id: &GuestShareId, thread: &str, item: &str, text: &str) {
        let key = (thread.to_owned(), item.to_owned());
        let mut shares = self.shares();
        if has_image_syntax(text) {
            let reply = Reply {
                text: text.to_owned(),
                paths: OnceLock::new(),
            };
            let share = Self::share(&mut shares, share_id);
            share.replies.insert(key, Arc::new(reply));
        } else if let Some(share) = shares.get_mut(share_id) {
            share.replies.remove(&key);
        }
    }

    /// Whether a reply the guest was sent shows the picture at `path`. Reads
    /// markdown, so not for an async worker.
    pub(crate) fn show(&self, share_id: &GuestShareId, path: &str) -> bool {
        let shares = self.shares();
        let replies: Vec<_> = { shares.get(share_id) }
            .map(|share| share.replies.values().cloned().collect())
            .unwrap_or_default();
        drop(shares);
        replies.iter().any(|reply| reply.shows(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> Vec<String> {
        let sources = image_sources(text);
        sources
            .iter()
            .filter_map(|source| host_path(source))
            .collect()
    }

    #[test]
    fn a_reply_shows_its_pictures_and_not_what_it_only_mentions() {
        let text = "Here: ![one](/tmp/a%20b.png) and ![two](</tmp/c d.png>)\n\n\
                    ![three][ref]\n\n[ref]: file:///tmp/e.png\n\n\
                    <p align=center><img width=10 SRC='/tmp/f.png'\n  alt=\"x\"></p>\n\n\
                    [link](/tmp/no.png) /tmp/no.png `![no](/tmp/no.png)`\n\n\
                    ```\n![no](/tmp/no.png)\n```\n";
        assert_eq!(
            shown(text),
            ["/tmp/a b.png", "/tmp/c d.png", "/tmp/e.png", "/tmp/f.png"]
        );
    }

    #[test]
    fn a_picture_that_is_only_named_in_a_comment_is_not_shown() {
        let hidden = "<!-- <img src=\"/a.png\"> -->\n\n\
                      text <!-- <img src=/b.png> --> and <!--\n<img src=/c.png>\n--> more\n\n\
                      <a title='<img src=/d.png>'>x</a> </img src=/e.png>\n\n\
                      <div>\n<!-- ![g](/g.png) <img src=/g.png>\n";
        assert_eq!(shown(hidden), Vec::<String>::new());
        let seen = "<!----><img src=/a.png><!--> <img src=/b.png> <!-- x ---><IMG/src=/c.png>\n\n\
                    <a title='<!--'>x</a> <img src=/d.png>\n";
        assert_eq!(shown(seen), ["/a.png", "/b.png", "/c.png", "/d.png"]);
    }

    #[test]
    fn a_broken_tag_shows_nothing_and_ends() {
        for text in [
            "<img",
            "<img src",
            "<img src=\"/etc/x.png",
            "<img = / >",
            "<imgs src=/a.png>",
        ] {
            let mut found = Vec::new();
            html_sources(text, &mut found);
            assert_eq!(found, Vec::<String>::new(), "{text}");
        }
    }

    #[test]
    fn only_a_picture_of_this_machine_has_a_type() {
        assert_eq!(host_image_type("/a/b.PNG"), Some("image/png"));
        for path in [
            "//host/a.png",
            "/\\host\\a.png",
            "a.png",
            "~/a.png",
            "/a.svg",
            "/etc/passwd",
        ] {
            assert_eq!(host_image_type(path), None, "{path}");
        }
    }

    #[test]
    fn a_closed_share_goes_before_an_open_one() {
        let sent = SentReplies::default();
        let id = |n: usize| GuestShareId::new(format!("share-{n}")).expect("an id");
        let open = sent.open(&id(0));
        for n in 0..=SHARES_LIMIT {
            sent.note(&id(n), "thread", "item", "![a](/a.png)");
        }
        assert!(sent.show(&id(0), "/a.png"));
        assert!(sent.show(&id(SHARES_LIMIT), "/a.png"));
        assert_eq!(sent.shares().len(), SHARES_LIMIT);
        sent.note(&id(0), "thread", "item", "no picture");
        assert!(!sent.show(&id(0), "/a.png"));
        drop(open);
        assert_eq!(sent.shares()[&id(0)].open_streams, 0);
    }
}
