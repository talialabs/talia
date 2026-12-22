//! The sizes of the local images an answer shows (`assets/MessageMediaSizes.ts`),
//! by the path its Markdown names them with.
//!
//! Upstream asks the parser the app draws with. Here `pulldown-cmark` finds the
//! images of the Markdown and [`Html`] those of the HTML in it. An image that
//! one of the two misses, or finds too much, only has no size or one that
//! nobody asks for: known is only `<img src=a/b.png>` without quotes, which
//! upstream's parser takes for text.

use std::collections::HashSet;
use std::io::Read as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use talia_contracts::{AssetImageDimensions, OrchestrationV2MessageMediaSizes};
use talia_kernel::{Env, MediaSizes};
use talia_prims::Clock;
use talia_prims::js::decode_uri_component;
use talia_rules::{IMAGE_HEADER_BYTES, image_dimensions};

use crate::assets::{SIZED, open_media};
use crate::errno::walk_realpath;
use crate::favicon::decode_attribute;
use crate::host::{is_network_path, is_windows_absolute, to_host_path};
use crate::node_path;
use crate::search::blocking;

/// Later images of a long answer get their size when they are loaded.
const MOST: usize = 32;

#[expect(clippy::unwrap_used, reason = "a pattern written here")]
fn pattern(source: &str) -> Regex {
    Regex::new(source).unwrap()
}

static MAY_SHOW: LazyLock<Regex> = LazyLock::new(|| pattern(r"!\[|<(?i:img)\b"));

pub(crate) struct Sizes(pub talia_app::Need<Env>);

#[async_trait]
impl MediaSizes for Sizes {
    async fn read(&self, markdown: &str, folder: &str) -> Option<OrchestrationV2MessageMediaSizes> {
        read(&self.0.get().clock, markdown, folder).await
    }
}

async fn read(
    clock: &Arc<dyn Clock>,
    markdown: &str,
    folder: &str,
) -> Option<OrchestrationV2MessageMediaSizes> {
    // Most answers show none.
    if !MAY_SHOW.is_match(markdown) {
        return None;
    }
    let mut seen = HashSet::new();
    let files = sources(markdown).into_iter().filter_map(|source| {
        if !seen.insert(source.clone()) {
            return None;
        }
        let path = file_of(&source, folder)?;
        let extension = node_path::extname(&path).to_lowercase();
        SIZED
            .contains(&extension.as_str())
            .then(|| (size_key(&source), path))
    });
    let files: Vec<(String, String)> = files.take(MOST).collect();
    let mut sizes = OrchestrationV2MessageMediaSizes::new();
    for (key, path) in files {
        let path = to_host_path(&**clock, &path).await;
        if let Some(size) = blocking(move || size_of(&path)).await {
            sizes.insert(key, size);
        }
    }
    (!sizes.is_empty()).then_some(sizes)
}

fn size_of(path: &str) -> Option<AssetImageDimensions> {
    let path = walk_realpath(path).ok()?;
    let (file, _) = open_media(&path, None).ok()??;
    let mut header = Vec::new();
    file.take(IMAGE_HEADER_BYTES)
        .read_to_end(&mut header)
        .ok()?;
    let (width, height) = image_dimensions(&header)?;
    Some(AssetImageDimensions {
        width: width.into(),
        height: height.into(),
    })
}

/// `chatMarkdownImageSources`: what each image is loaded from, also for the
/// other colour scheme, in order.
fn sources(markdown: &str) -> Vec<String> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS;
    let mut found = Vec::new();
    let mut html = Html::default();
    // An image in the words that describe another is not shown.
    let mut depth = 0;
    // Footnotes stand at the end, and only those that something refers to.
    let mut around = Vec::new();
    let mut notes = Vec::new();
    let mut referred = HashSet::new();
    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Html(piece) | Event::InlineHtml(piece) if depth == 0 => {
                html.unread.push_str(&piece);
                continue;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                html.read(&mut found);
                if depth == 0 {
                    found.push(encoded(&dest_url));
                    html.show_in_picture(found.len());
                }
                depth += 1;
            }
            Event::End(TagEnd::Image) => depth -= 1,
            Event::Start(Tag::FootnoteDefinition(name)) => {
                html.read(&mut found);
                around.push((name, std::mem::take(&mut found)));
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                html.read(&mut found);
                if let Some((name, outside)) = around.pop() {
                    notes.push((name, std::mem::replace(&mut found, outside)));
                }
            }
            Event::FootnoteReference(name) => {
                referred.insert(name);
            }
            Event::Start(Tag::Paragraph) => {
                html.read(&mut found);
                html.nest(1);
            }
            Event::End(TagEnd::Paragraph) => {
                html.read(&mut found);
                html.nest(-1);
            }
            _ => {}
        }
        html.read(&mut found);
    }
    html.read(&mut found);
    html.end_picture(&mut found);
    let shown = { notes.into_iter() }.filter(|(name, _)| referred.contains(name));
    found.extend(shown.flat_map(|(_, sources)| sources));
    found
        .iter()
        .filter(|source| has_known_scheme(source))
        .map(|source| destination(source).to_owned())
        .collect()
}

/// `normalizeUri` of micromark: how the renderer writes a Markdown destination.
fn encoded(destination: &str) -> String {
    let mut out = String::with_capacity(destination.len());
    let bytes = destination.as_bytes();
    for (at, ch) in destination.char_indices() {
        let kept = match ch {
            '%' => { bytes.get(at + 1..at + 3) }
                .is_some_and(|two| two.iter().all(u8::is_ascii_alphanumeric)),
            '!' | '#' | '$' | '&'..=';' | '=' | '?'..='Z' | '_' | 'a'..='z' | '~' => true,
            _ => false,
        };
        if kept {
            out.push(ch);
            continue;
        }
        let mut buffer = [0; 4];
        for byte in ch.encode_utf8(&mut buffer).bytes() {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What the renderer lets through (`defaultSchema.protocols.src` and `file`).
fn has_known_scheme(source: &str) -> bool {
    let Some((scheme, _)) = source.split_once(':') else {
        return true;
    };
    scheme.contains(['/', '?', '#'])
        || is_windows_absolute(source)
        || ["http", "https", "file"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known))
}

/// `normalizeMarkdownLinkDestination`
fn destination(source: &str) -> &str {
    let trimmed = source.trim_matches([' ', '\t', '\r', '\n']);
    { trimmed.strip_prefix('<') }
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(trimmed)
}

fn is_file_url(source: &str) -> bool {
    source
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
}

/// `markdownDestinationHostPath`: the path it names on this machine, before a
/// relative one is put into a folder.
fn host_path(source: &str) -> Option<String> {
    if is_file_url(source) {
        let url = url::Url::parse(source).ok()?;
        let host = url.host_str().filter(|host| !host.is_empty());
        let path = match host.filter(|host| *host != "localhost") {
            Some(host) => format!(r"\\{host}{}", url.path().replace('/', r"\")),
            None => url.path().to_owned(),
        };
        return Some(without_drive_slash(decoded(&with_whole_percents(&path))));
    }
    let end = source.find(['#', '?']).unwrap_or(source.len());
    Some(without_drive_slash(decoded(&source[..end])))
}

/// `safeDecodeURIComponent`
fn decoded(text: &str) -> String {
    decode_uri_component(text).unwrap_or_else(|_| text.to_owned())
}

/// `quoteStrayPercents`: a `%` in a file's name must not keep the escapes
/// beside it from being read.
fn with_whole_percents(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len());
    for (at, ch) in path.char_indices() {
        quoted.push(ch);
        let escapes = { path.as_bytes().get(at + 1..at + 3) }
            .is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit));
        if ch == '%' && !escapes {
            quoted.push_str("25");
        }
    }
    match decode_uri_component(&quoted) {
        Ok(_) => quoted,
        Err(_) => path.to_owned(),
    }
}

/// `/C:/a` is `C:/a`.
fn without_drive_slash(path: String) -> String {
    match path.strip_prefix('/') {
        Some(rest) if is_windows_absolute(rest) && !rest.starts_with('\\') => rest.to_owned(),
        _ => path,
    }
}

/// `markdownImageSizeKey`
fn size_key(source: &str) -> String {
    host_path(source).unwrap_or_else(|| source.to_owned())
}

/// `classifyMarkdownImageSource`: the file an image is loaded from, if it is
/// one. A path on another machine is not: to draw is not to click.
fn file_of(source: &str, folder: &str) -> Option<String> {
    if source.is_empty() || source.starts_with(['#', '?']) || source.starts_with("//") {
        return None;
    }
    let path = host_path(source)?;
    if is_file_url(source) || path.starts_with('/') || is_windows_absolute(&path) {
        return (!is_network_path(&path)).then_some(path);
    }
    let has_scheme = path.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|ch: char| ch.is_ascii_alphabetic()) && { scheme.chars() }
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-'))
    });
    if path.is_empty() || has_scheme || path.starts_with("~/") || path.starts_with(r"~\") {
        return None;
    }
    let folder = folder.trim_end_matches('/');
    Some(format!("{folder}/{}", path.trim_start_matches('/')))
}

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?s)<!--.*?-->|<(/?)([a-zA-Z][^\s/>]*)((?:[^>"'=]|=\s*(?:"[^"]*"|'[^']*'|[^\s>"'][^\s>]*)?|["'])*)>"#,
    )
});
static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?s)([^\s/=>][^\s/=>]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"'][^\s>]*)))?"#)
});
static SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^[\t\n\x0c\r ]*\((?i)\s*prefers-color-scheme\s*:\s*(dark|light)\s*\)[\t\n\x0c\r ]*$")
});

/// Between these the text is no HTML, or no image in it is shown.
const NO_IMAGES: [&str; 10] = [
    "script", "style", "title", "textarea", "xmp", "iframe", "noembed", "noframes", "template",
    "select",
];
/// These have no end.
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "image", "img", "input", "link", "meta", "source",
    "track", "wbr",
];

#[derive(Default)]
struct Picture {
    /// The first source for dark and for light.
    themes: [Option<String>; 2],
    /// Where the sources go: after the first image directly in the picture.
    after_image: Option<usize>,
    /// Elements that are open in it.
    depth: i32,
}

/// The images of the HTML in a Markdown text, which comes in pieces.
#[derive(Default)]
struct Html {
    unread: String,
    /// Waits for its end, when it is one of [`NO_IMAGES`].
    no_images: Option<String>,
    picture: Option<Picture>,
}

impl Html {
    fn read(&mut self, found: &mut Vec<String>) {
        if self.unread.is_empty() {
            return;
        }
        let html = std::mem::take(&mut self.unread);
        for tag in TAG.captures_iter(&html) {
            let Some(name) = tag.get(2) else { continue };
            let name = name.as_str().to_ascii_lowercase();
            let closes = !tag[1].is_empty();
            if let Some(open) = &self.no_images {
                if closes && *open == name {
                    self.no_images = None;
                }
                continue;
            }
            match name.as_str() {
                "picture" => {
                    self.end_picture(found);
                    self.picture = (!closes).then(Picture::default);
                }
                "source" if !closes => self.source(&tag[3]),
                "img" | "image" if !closes => {
                    found.extend(attribute(&tag[3], "src"));
                    self.show_in_picture(found.len());
                }
                name if VOID.contains(&name) => {}
                _ if closes => self.nest(-1),
                known if NO_IMAGES.contains(&known) => self.no_images = Some(name),
                _ => self.nest(1),
            }
        }
    }

    fn nest(&mut self, by: i32) {
        if let Some(picture) = &mut self.picture {
            picture.depth += by;
        }
    }

    fn show_in_picture(&mut self, found: usize) {
        if let Some(picture) = self.picture.as_mut().filter(|picture| picture.depth == 0) {
            picture.after_image.get_or_insert(found);
        }
    }

    fn end_picture(&mut self, found: &mut Vec<String>) {
        let Some(picture) = self.picture.take() else {
            return;
        };
        if let Some(at) = picture.after_image {
            let at = at.min(found.len());
            found.splice(at..at, picture.themes.into_iter().flatten());
        }
    }

    /// `moveColorSchemeSourcesToImage`: the first source for a scheme is it.
    fn source(&mut self, attributes: &str) {
        let Some(picture) = self.picture.as_mut().filter(|picture| picture.depth == 0) else {
            return;
        };
        let media = attribute(attributes, "media").unwrap_or_default();
        let Some(scheme) = SCHEME.captures(&media) else {
            return;
        };
        let of_scheme = &mut picture.themes[usize::from(scheme[1].eq_ignore_ascii_case("light"))];
        let set = attribute(attributes, "srcset").unwrap_or_default();
        let url = { set.split(['\t', '\n', '\x0c', '\r', ' ']) }
            .find(|part| !part.is_empty())
            .unwrap_or_default()
            .trim_end_matches(',');
        if of_scheme.is_none() && !url.is_empty() {
            *of_scheme = Some(url.to_owned());
        }
    }
}

/// The first attribute of that name.
fn attribute(attributes: &str, name: &str) -> Option<String> {
    let mut all = ATTRIBUTE.captures_iter(attributes);
    let found = all.find(|one| one[1].eq_ignore_ascii_case(name))?;
    let value = { found.get(2) }
        .or(found.get(3))
        .or(found.get(4))
        .map_or("", |value| value.as_str());
    Some(decode_attribute(value, true))
}

#[cfg(test)]
#[path = "media_sizes_cases.rs"]
mod cases;
