//! The pictures of a pull request: which addresses the host gives out only to a signed-in request,
//! so that the server fetches them (`sourceControlClients.mediaUrl`), where a changed picture of
//! the diff is (`rawFileUrl`), and how a text's `<img>` tags and lone picture lines are written so
//! that they are drawn (`splitPullRequestBody`). `tests/upstream/pull_media.mjs` records the web
//! app's own answers.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};
use serde_json::json;
use url::Url;

use crate::client::Call;
use crate::pictures;

/// `WORKSPACE_IMAGE_PREVIEW_EXTENSIONS`.
const PREVIEWED: [&str; 15] = [
    ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg", ".png",
    ".svg", ".tif", ".tiff", ".webp",
];

/// The endings a lone address is shown as a picture by (`IMAGE_EXTENSION_PATTERN`).
const LINE_PICTURES: [&str; 9] = [
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".heic", ".heif", ".svg",
];
/// What is not got, and its link shown: pictures a browser may draw and talia cannot, and videos.
const UNDRAWN: [&str; 9] = [
    ".heic", ".heif", ".tif", ".tiff", ".mp4", ".webm", ".mov", ".m4v", ".ogv",
];
/// Read by the system on a Mac; a Linux may have no library for it.
const AVIF: &str = ".avif";
/// Sets apart the places of one picture that lead to different places.
const PLACE: &str = "#talia-place-";

/// Whether a picture by this address can be drawn, as far as its ending tells.
#[must_use]
pub fn drawable(address: &str) -> bool {
    let path = address.split(['?', '#']).next().unwrap_or_default();
    let path = path.to_ascii_lowercase();
    let avif = cfg!(target_os = "macos") || !path.ends_with(AVIF);
    avif && !UNDRAWN.iter().any(|ending| path.ends_with(ending))
}

/// The source of a picture as [`placed`] wrote it.
#[must_use]
pub fn source_of(written: &str) -> &str {
    written
        .rsplit_once(PLACE)
        .map_or(written, |(source, _)| source)
}

/// `isWorkspaceImagePreviewPath`: a file of the diff that is shown as a picture.
#[must_use]
pub fn previewed(path: &str) -> bool {
    let path = path.to_lowercase();
    PREVIEWED.iter().any(|ending| path.ends_with(ending))
}

/// Where the server gets what `address` names with the host's credential. `None` where the address
/// loads by itself.
#[must_use]
pub fn hosted(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    github(&url)
        .or_else(|| gitlab(&url))
        .or_else(|| tanstack(&url))
}

fn with_query(base: String, url: &Url) -> String {
    match url.query().filter(|query| !query.is_empty()) {
        Some(query) => format!("{base}?{query}"),
        None => base,
    }
}

/// `gitHubMediaUrl`.
fn github(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    let path = url.path();
    if host == "raw.githubusercontent.com" || host == "media.githubusercontent.com" {
        return Some(with_query(format!("https://{host}{path}"), url));
    }
    if host != "github.com" && host != "www.github.com" {
        return None;
    }
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    let word = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let attachment = match parts.as_slice() {
        ["user-attachments", "assets", name] => word(name),
        [owner, repository, "assets", number, name] => {
            !owner.is_empty()
                && !repository.is_empty()
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && word(name)
        }
        _ => false,
    };
    if attachment {
        return Some(format!("https://github.com{path}"));
    }
    // `blob` and `raw` both name the bytes of a file.
    let mut split = path.strip_prefix('/')?.splitn(4, '/');
    let (owner, repository) = (split.next()?, split.next()?);
    let kind = split.next()?;
    let file = split.next()?;
    if owner.is_empty()
        || repository.is_empty()
        || (kind != "raw" && kind != "blob")
        || file.is_empty()
        || file.ends_with('/')
    {
        return None;
    }
    Some(format!(
        "https://raw.githubusercontent.com/{owner}/{repository}/{file}"
    ))
}

/// `gitLabMediaUrl`.
fn gitlab(url: &Url) -> Option<String> {
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let parts: Vec<&str> = url.path().strip_prefix('/')?.split('/').collect();
    let [project @ .., uploads, secret, file] = parts.as_slice() else {
        return None;
    };
    let secret_fits = secret.len() == 32 && secret.bytes().all(|b| b.is_ascii_hexdigit());
    if !uploads.eq_ignore_ascii_case("uploads") || !secret_fits || file.is_empty() {
        return None;
    }
    let number = matches!(project, ["-", route, id] if route.eq_ignore_ascii_case("project")
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit()));
    let named = !project.is_empty()
        && project.iter().all(|part| {
            !part.is_empty()
                && *part != "-"
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        });
    (number || named).then(|| format!("{}{}", url.origin().ascii_serialization(), url.path()))
}

/// `tanStackSourceMediaUrl`.
fn tanstack(url: &Url) -> Option<String> {
    const HOST: &str = "source.tanstack.com";
    if url.port().is_some() || !url.host_str()?.eq_ignore_ascii_case(HOST) {
        return None;
    }
    let rest = url.path().strip_prefix('/')?;
    let rest = rest
        .strip_prefix('@')
        .or_else(|| rest.strip_prefix("%40"))
        .unwrap_or(rest);
    let mut split = rest.splitn(4, '/');
    let (owner, name) = (split.next()?, split.next()?);
    let assets = split.next()?;
    let path = split.next()?;
    let word = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    };
    let dots = |part: &str| part == "." || part == "..";
    if assets != "assets"
        || !word(owner)
        || !word(name)
        || dots(owner)
        || dots(name)
        || path.is_empty()
        || path.ends_with('/')
    {
        return None;
    }
    let version = url
        .query_pairs()
        .find(|(key, _)| key == "v")
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()));
    let pinned = version.map_or_else(String::new, |version| format!("?v={version}"));
    Some(format!(
        "https://{HOST}/{owner}/{name}/assets/{path}{pinned}"
    ))
}

/// `encodeURIComponent`.
fn encoded(part: &str) -> String {
    let mut out = String::new();
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Where the host serves the file `path` as it stands in commit `sha`, of the repository whose pull
/// request is at `page`. Only GitHub has such an address (`gitHubRawFileUrl`).
#[must_use]
pub fn raw_file(provider: &str, page: &str, sha: &str, path: &str) -> Option<String> {
    let full = sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if provider != "github" || !full {
        return None;
    }
    let page = Url::parse(page).ok()?;
    let parts: Vec<&str> = page.path().trim_matches('/').split('/').collect();
    let [owner, repository, "pull", _] = parts.as_slice() else {
        return None;
    };
    let path: Vec<String> = path.split('/').map(encoded).collect();
    let address = format!(
        "{}/{owner}/{repository}/raw/{sha}/{}",
        page.origin().ascii_serialization(),
        path.join("/")
    );
    let address = Url::parse(&address).ok()?;
    hosted(address.as_str()).map(|_| address.into())
}

/// Asks the server where it gives out the host's picture at `fetch`, for the repository of the
/// folder `cwd` (`SOURCE_CONTROL_MEDIA_ASSET`).
#[must_use]
pub fn address(cwd: &str, repository: &str, fetch: &str) -> Call {
    let mut resource = json!({"_tag": "github-media", "cwd": cwd, "url": fetch});
    if !repository.is_empty() {
        resource["repository"] = repository.into();
    }
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// The value of an attribute of a tag, unquoted or quoted.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    loop {
        let at = from + lower[from..].find(name)?;
        from = at + name.len();
        let before = tag[..at].chars().next_back();
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let Some(rest) = tag[from..].trim_start().strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        return match rest.chars().next()? {
            quote @ ('"' | '\'') => rest[1..].split(quote).next(),
            _ => rest.split(|c: char| c.is_whitespace() || c == '>').next(),
        };
    }
}

/// Each `<img ..>` of a piece of HTML, as where it is and the picture as markdown.
fn tags(html: &str, offset: usize, found: &mut Vec<(Range<usize>, String)>) {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<img").map(|at| at + from) {
        from = at + 4;
        let starts = lower[from..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '/');
        let Some(end) = lower[from..].find('>').map(|end| from + end + 1) else {
            break;
        };
        if !starts {
            continue;
        }
        let tag = &html[at..end];
        let source = attribute(tag, "src").unwrap_or_default();
        if source.is_empty() || source.contains(['<', '>', '\n']) {
            continue;
        }
        let alt = attribute(tag, "alt").unwrap_or_default();
        let alt = alt.replace(['[', ']', '\n'], " ");
        let written = if drawable(source) {
            format!("![{alt}](<{source}>)")
        } else {
            let words = if alt.trim().is_empty() { source } else { &alt };
            format!("[{words}](<{source}>)")
        };
        found.push((offset + at..offset + end, written));
        from = end;
    }
}

/// A line that is one address and nothing else, or one link and nothing else, with the link's
/// words (`attachmentFromLine`).
fn lone(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if let Some(inner) = line.strip_prefix('[') {
        let mut events = Parser::new_ext(line, Options::all()).into_offset_iter();
        let whole = events.any(|(event, range)| {
            matches!(event, Event::Start(Tag::Link { .. })) && range == (0..line.len())
        });
        let (words, rest) = inner.rsplit_once("](")?;
        let address = rest.split([' ', ')']).next()?;
        let address = address.strip_prefix('<').unwrap_or(address);
        let address = address.strip_suffix('>').unwrap_or(address);
        let web = address.starts_with("https://") || address.starts_with("http://");
        return (whole && web).then_some((address, words.trim()));
    }
    let line = line.strip_prefix('<').unwrap_or(line);
    let line = line.strip_suffix('>').unwrap_or(line);
    let web = line.starts_with("https://") || line.starts_with("http://");
    (web && !line.contains(char::is_whitespace) && !line.contains(['<', '>'])).then_some((line, ""))
}

/// What a lone address is by itself: a picture by its ending, or one that only its bytes tell.
enum Lone {
    Picture,
    /// An attachment without an ending: a picture or a video.
    Unknown,
}

fn lone_kind(address: &str) -> Option<Lone> {
    let url = Url::parse(address).ok()?;
    let path = url.path().to_ascii_lowercase();
    if !drawable(address) {
        return None;
    }
    if LINE_PICTURES.iter().any(|ending| path.ends_with(ending)) {
        return Some(Lone::Picture);
    }
    let attached = url
        .host_str()
        .is_some_and(|host| host.ends_with("github.com"))
        && path.contains("/assets/");
    (attached && hosted(address).is_some()).then_some(Lone::Unknown)
}

/// What of a text is to be written otherwise.
#[derive(Default)]
struct Places<'a> {
    /// The `<img>` tags, each with the picture as markdown.
    tags: Vec<(Range<usize>, String)>,
    /// The lone addresses.
    lines: Vec<LoneLine<'a>>,
}

struct LoneLine<'a> {
    at: Range<usize>,
    address: &'a str,
    /// The words of the link the line is, if it is one.
    words: &'a str,
    /// Only its bytes tell whether it is a picture.
    unknown: bool,
}

fn places(text: &str) -> Places<'_> {
    let mut found = Places::default();
    // How deep in lists, quotes and the like: only a paragraph of the text itself is looked at.
    let mut deep = 0_usize;
    let mut paragraph: Option<Range<usize>> = None;
    // A line in a code span that goes over lines is code.
    let mut code: Vec<Range<usize>> = Vec::new();
    for (event, range) in Parser::new_ext(text, Options::all()).into_offset_iter() {
        match event {
            Event::Html(_) | Event::InlineHtml(_) => {
                tags(&text[range.clone()], range.start, &mut found.tags);
            }
            Event::Code(_) => code.push(range),
            Event::Start(Tag::Paragraph) if deep == 0 => paragraph = Some(range),
            Event::Start(Tag::BlockQuote(..) | Tag::List(_) | Tag::Table(_)) => deep += 1,
            Event::End(TagEnd::BlockQuote(..) | TagEnd::List(_) | TagEnd::Table) => {
                deep = deep.saturating_sub(1);
            }
            Event::End(TagEnd::Paragraph) => {
                let Some(range) = paragraph.take() else {
                    continue;
                };
                let mut at = range.start;
                for line in text[range].split_inclusive('\n') {
                    let trimmed = line.trim_end();
                    let start = at + (trimmed.len() - trimmed.trim_start().len());
                    if let Some((address, words)) = lone(line)
                        && let Some(kind) = lone_kind(address)
                        // The spans are in order and hold no other.
                        && code[..code.partition_point(|one| one.start < start)]
                            .last()
                            .is_none_or(|one| one.end <= start)
                    {
                        let unknown = matches!(kind, Lone::Unknown);
                        found.lines.push(LoneLine {
                            at: start..at + trimmed.len(),
                            address,
                            words,
                            unknown,
                        });
                    }
                    at += line.len();
                }
            }
            _ => {}
        }
    }
    found
}

/// `text` (as [`shown`] writes it) ready to be drawn, with where a press on each linked picture
/// leads, by the picture as the text now writes it. A picture that is named twice and leads
/// elsewhere the second time is set apart there, so that each place keeps its own link. One that
/// cannot be drawn becomes its link.
#[must_use]
pub fn placed(text: &str) -> (Cow<'_, str>, HashMap<String, String>) {
    let mut links = HashMap::new();
    let mut first: HashMap<String, Option<String>> = HashMap::new();
    let mut changes: Vec<(Range<usize>, String)> = Vec::new();
    let mut link: Option<String> = None;
    let mut undrawn: Option<(Range<usize>, String, String)> = None;
    for (index, (event, range)) in Parser::new_ext(text, Options::all())
        .into_offset_iter()
        .enumerate()
    {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => link = Some(dest_url.to_string()),
            Event::End(TagEnd::Link) => link = None,
            Event::Start(Tag::Image { dest_url, .. }) => {
                let source = dest_url.to_string();
                if !drawable(&source) {
                    undrawn = Some((range, source, String::new()));
                    continue;
                }
                let before = first.entry(source.clone()).or_insert_with(|| link.clone());
                let mut written = source.clone();
                if *before != link
                    && let Some(at) = text[range.clone()].rfind("](")
                {
                    written = format!("{source}{PLACE}{index}");
                    changes.push((range.start + at + 2..range.end - 1, format!("<{written}>")));
                }
                if let Some(link) = &link {
                    links.insert(written, link.clone());
                }
            }
            Event::Text(words) | Event::Code(words) => {
                if let Some((_, _, alt)) = &mut undrawn {
                    alt.push_str(&words);
                }
            }
            Event::End(TagEnd::Image) => {
                let Some((range, source, alt)) = undrawn.take() else {
                    continue;
                };
                let alt = alt.replace(['[', ']', '\n'], " ");
                let words = if alt.trim().is_empty() {
                    source.as_str()
                } else {
                    &alt
                };
                // A link holds no other link.
                let written = if link.is_some() {
                    words.to_owned()
                } else {
                    format!("[{words}](<{source}>)")
                };
                changes.push((range, written));
            }
            _ => {}
        }
    }
    (rewritten(text, changes), links)
}

/// `text` with each range written as its words.
fn rewritten(text: &str, mut changes: Vec<(Range<usize>, String)>) -> Cow<'_, str> {
    if changes.is_empty() {
        return Cow::Borrowed(text);
    }
    changes.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (range, words) in changes {
        if range.start < done {
            continue;
        }
        out.push_str(&text[done..range.start]);
        out.push_str(&words);
        done = range.end;
    }
    out.push_str(&text[done..]);
    Cow::Owned(out)
}

/// The lone addresses of `text` that may be a video: only their type tells.
#[must_use]
pub fn unknown(text: &str) -> Vec<String> {
    let lines = places(text).lines.into_iter();
    lines
        .filter(|line| line.unknown)
        .map(|line| line.address.to_owned())
        .collect()
}

/// The sources of every picture `text` may show, as [`shown`] writes them.
#[must_use]
pub fn sources(text: &str) -> Vec<String> {
    let mut found = pictures::sources(&shown(text, |_| false));
    found.retain(|source| drawable(source));
    let mut had: HashSet<String> = found.iter().cloned().collect();
    for address in unknown(text) {
        if had.insert(address.clone()) {
            found.push(address);
        }
    }
    found
}

/// `text` with its `<img>` tags and lone picture addresses written as markdown pictures. An
/// attachment that may be a video stays a link until `is_picture` says its bytes are a picture.
#[must_use]
pub fn shown(text: &str, is_picture: impl Fn(&str) -> bool) -> Cow<'_, str> {
    if !text.contains("<img") && !text.contains("<IMG") && !text.contains("http") {
        return Cow::Borrowed(text);
    }
    let places = places(text);
    let mut changes = places.tags;
    for line in places.lines {
        if !line.unknown || is_picture(line.address) {
            let words = line.words.replace(['[', ']'], " ");
            changes.push((line.at, format!("![{words}](<{}>)", line.address)));
        }
    }
    rewritten(text, changes)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn pull_media_addresses_as_the_web_app_tells_them() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/pull_media.json"))
                .expect("json");
        for case in expected["media"].as_array().expect("media") {
            let address = case["address"].as_str().expect("address");
            assert_eq!(
                hosted(address),
                case["fetch"].as_str().map(str::to_owned),
                "{address}"
            );
        }
        for case in expected["raw"].as_array().expect("raw") {
            let said = |key: &str| case[key].as_str().expect("word");
            assert_eq!(
                raw_file("github", said("page"), said("sha"), said("path")),
                case["url"].as_str().map(str::to_owned),
                "{case}"
            );
        }
        for case in expected["split"].as_array().expect("split") {
            let body = case["body"].as_str().expect("body");
            let ours: Vec<(&str, bool, &str)> = (places(body).lines.iter())
                .map(|line| (line.address, line.unknown, line.words))
                .collect();
            let theirs: Vec<(&str, bool, &str)> = (case["media"].as_array().expect("media"))
                .iter()
                .map(|one| {
                    let said = |key: &str| one[key].as_str().expect("word");
                    (said("url"), said("media") == "unknown", said("label"))
                })
                .filter(|one| drawable(one.0))
                .collect();
            assert_eq!(ours, theirs, "{body}");
        }
        for case in expected["previewed"].as_array().expect("previewed") {
            let path = case["path"].as_str().expect("path");
            assert_eq!(previewed(path), case["yes"] == true, "{path}");
        }
    }

    #[test]
    fn pull_media_each_place_of_a_picture_keeps_its_own_link() {
        let text = "[![badge](https://x.invalid/b.svg)](https://x.invalid/one) \
            [![badge](https://x.invalid/b.svg)](https://x.invalid/two) ![free](https://x.invalid/b.svg)";
        let (written, links) = placed(text);
        let images = pictures::sources(&written);
        assert_eq!(images.len(), 3, "{written}");
        let leads: Vec<Option<&str>> = (images.iter())
            .map(|one| links.get(one).map(String::as_str))
            .collect();
        assert_eq!(
            leads,
            [
                Some("https://x.invalid/one"),
                Some("https://x.invalid/two"),
                None
            ]
        );
        for one in &images {
            assert_eq!(source_of(one), "https://x.invalid/b.svg");
        }
    }

    #[test]
    fn pull_media_what_cannot_be_drawn_is_a_link() {
        let text = "![a](https://x.invalid/a.heif) ![clip](https://x.invalid/clip.mp4) \
            <img src=\"https://x.invalid/clip.MOV?raw=1\"> \
            [![b](https://x.invalid/b.HEIC?x=1)](https://x.invalid/run)\n\n\
            <img src=\"https://x.invalid/c.tiff\">\n\n\
            https://x.invalid/d.tif";
        assert!(sources(text).is_empty(), "{:?}", sources(text));
        let shown = shown(text, |_| true);
        let (written, links) = placed(&shown);
        assert!(links.is_empty());
        assert!(pictures::sources(&written).is_empty(), "{written}");
        for link in [
            "[a](<https://x.invalid/a.heif>)",
            "[b](https://x.invalid/run)",
            "[https://x.invalid/c.tiff](<https://x.invalid/c.tiff>)",
            "\nhttps://x.invalid/d.tif",
        ] {
            assert!(written.contains(link), "{link}: {written}");
        }
        assert!(drawable("https://x.invalid/d.BMP?raw=1"));
        let avif = drawable("https://x.invalid/a.avif");
        assert_eq!(avif, cfg!(target_os = "macos"));
    }

    #[test]
    fn pull_media_tags_and_lone_lines_become_pictures() {
        let text = "Before <img width=\"20\" alt=\"a [b]\" src=\"https://x.invalid/a.png\"> after\n\n\
            `<img src=\"no.png\">`\n\n\
            ```\n<img src=\"no.png\">\nhttps://x.invalid/no.png\n```\n\n\
            https://x.invalid/shot.gif\n\n\
            https://x.invalid/clip.mp4\n\n\
            https://github.com/user-attachments/assets/1a2b-3c\n\n\
            - https://x.invalid/listed.png\n\n\
            see https://x.invalid/inline.png";
        let out = shown(text, |_| false);
        assert!(
            out.starts_with("Before ![a  b ](<https://x.invalid/a.png>) after"),
            "{out}"
        );
        assert!(out.contains("`<img src=\"no.png\">`"), "{out}");
        assert!(out.contains("```\n<img src=\"no.png\">\nhttps://x.invalid/no.png\n```"));
        assert!(out.contains("![](<https://x.invalid/shot.gif>)"), "{out}");
        assert!(out.contains("\nhttps://x.invalid/clip.mp4\n"));
        assert!(out.contains("\nhttps://github.com/user-attachments/assets/1a2b-3c\n"));
        assert!(out.contains("- https://x.invalid/listed.png"));
        assert!(out.ends_with("see https://x.invalid/inline.png"));
        let attached = "https://github.com/user-attachments/assets/1a2b-3c";
        let out = shown(text, |one| one == attached);
        assert!(out.contains(&format!("![](<{attached}>)")), "{out}");
        let found = sources(text);
        assert_eq!(
            found,
            [
                "https://x.invalid/a.png",
                "https://x.invalid/shot.gif",
                attached
            ]
        );
    }
}
