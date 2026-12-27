//! Where the pictures of a thread come from: the ones an answer names, the ones a tool answered
//! with or looked at, and where the server is asked for each (`ChatMarkdown.tsx`,
//! `classifyMarkdownImageSource`, `mediaPreview.ts`, `toolOutput.ts`).

pub mod held;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_prims::js;

use crate::attached;
use crate::client::Call;
use crate::file_link;
use crate::file_tools::{absolute, markdown};
use crate::thread::{Item, Kind, Status, ThreadView, ToolKind};
use crate::time::Millis;

/// How many pictures of one tool's answer are served.
pub const MOST_OUTPUT_IMAGES: usize = 8;

const SERVED: [&str; 4] = ["image/gif", "image/jpeg", "image/png", "image/webp"];

const PICTURES: [&str; 15] = [
    "apng", "avif", "bmp", "gif", "ico", "heic", "heif", "jfif", "jpeg", "jpg", "png", "svg",
    "tif", "tiff", "webp",
];
const VIDEOS: [&str; 9] = [
    "avi", "m2t", "m2ts", "m4v", "mkv", "mov", "mp4", "ogv", "webm",
];
const AUDIOS: [&str; 11] = [
    "mp3",
    "wav",
    "ogg",
    "oga",
    "flac",
    "aac",
    "m4a",
    "opus",
    "aiff",
    "webm-audio",
    "weba",
];

/// The type of a video or a sound by its ending in small letters, for a player that asks by address.
#[must_use]
pub fn played_type(ending: &str) -> Option<&'static str> {
    Some(match ending {
        "avi" => "video/x-msvideo",
        "m2t" | "m2ts" => "video/mp2t",
        "m4v" | "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "m4a" => "audio/mp4",
        "aiff" => "audio/aiff",
        "webm-audio" | "weba" => "audio/webm",
        _ => return None,
    })
}

/// What a path or an address names, by its ending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Picture,
    Video,
    Audio,
}

/// `mediaKindFromPath`.
#[must_use]
pub fn media(source: &str) -> Option<Media> {
    let source = unwrapped(source);
    if let Some(rest) = strip_scheme(source, "data:") {
        let kind = rest.split_once('/').map(|(kind, _)| kind);
        return match kind.map(str::to_ascii_lowercase).as_deref() {
            Some("image") => Some(Media::Picture),
            Some("video") => Some(Media::Video),
            Some("audio") => Some(Media::Audio),
            _ => None,
        };
    }
    let mut path = &source[..source.find(['?', '#']).unwrap_or(source.len())];
    // An address's host is no file name.
    if let Some((_, after)) = path.split_once("//")
        && is_web(source)
    {
        path = after.split_once('/').map_or("", |(_, rest)| rest);
    }
    let path = file_link::decode(path);
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let ending = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let ending = ending.as_str();
    if PICTURES.contains(&ending) {
        Some(Media::Picture)
    } else if VIDEOS.contains(&ending) {
        Some(Media::Video)
    } else if AUDIOS.contains(&ending) {
        Some(Media::Audio)
    } else {
        None
    }
}

/// What a file is that a player can play, by its name as the disk has it: nothing in it is an escape
/// or the end of an address.
#[must_use]
pub fn played(path: &str) -> Option<Media> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let ending = name.rsplit_once('.')?.1.to_ascii_lowercase();
    if VIDEOS.contains(&ending.as_str()) {
        Some(Media::Video)
    } else if AUDIOS.contains(&ending.as_str()) {
        Some(Media::Audio)
    } else {
        None
    }
}

/// Where a picture an answer names by `source` is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Named {
    /// On the web: the web app's own browser gets it from there, and so does this app.
    Web(String),
    /// In the address itself.
    Data(Vec<u8>),
    /// A file of the server's machine.
    File {
        path: String,
        /// Written from the thread's folder.
        relative: bool,
    },
    /// Nothing is asked for.
    Blocked,
}

fn unwrapped(source: &str) -> &str {
    let source = source.trim_matches([' ', '\t', '\r', '\n', '\u{c}']);
    let inner = source.strip_prefix('<').and_then(|s| s.strip_suffix('>'));
    inner.unwrap_or(source)
}

fn strip_scheme<'a>(source: &'a str, scheme: &str) -> Option<&'a str> {
    let head = source.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| &source[scheme.len()..])
}

fn is_web(source: &str) -> bool {
    source.starts_with("//")
        || strip_scheme(source, "http:").is_some()
        || strip_scheme(source, "https:").is_some()
}

/// `classifyMarkdownImageSource`. `cwd` is the thread's folder.
#[must_use]
pub fn named(source: &str, cwd: Option<&str>) -> Named {
    let source = unwrapped(source);
    if source.is_empty() || source.starts_with(['#', '?']) {
        return Named::Blocked;
    }
    if source.starts_with("//") {
        return Named::Web(format!("https:{source}"));
    }
    if is_web(source) {
        return Named::Web(source.to_owned());
    }
    if let Some(rest) = strip_scheme(source, "data:") {
        return data(rest).map_or(Named::Blocked, Named::Data);
    }
    if strip_scheme(source, "blob:").is_some() {
        return Named::Blocked;
    }
    let file = strip_scheme(source, "file://");
    let path = file.unwrap_or(source);
    let path = &path[..path.find(['#', '?']).unwrap_or(path.len())];
    let path = file_link::decode(path);
    if path.is_empty() {
        return Named::Blocked;
    }
    if path.starts_with('/') {
        // A share of the network is not touched by drawing a message.
        return if path.starts_with("//") {
            Named::Blocked
        } else {
            Named::File {
                path,
                relative: false,
            }
        };
    }
    let share = path.starts_with(r"\\");
    if share || file.is_some() || file_link::has_scheme_word(&path) || path.starts_with("~/") {
        return Named::Blocked;
    }
    match cwd.filter(|cwd| !cwd.is_empty()) {
        Some(cwd) => Named::File {
            path: absolute(cwd, &path),
            relative: true,
        },
        None => Named::Blocked,
    }
}

/// `markdownImageSizeKey`: what the server tells the size of the picture `source` under.
#[must_use]
pub fn size_key(source: &str) -> String {
    let source = unwrapped(source);
    let file = strip_scheme(source, "file://");
    let path = file.unwrap_or(source);
    let path = &path[..path.find(['#', '?']).unwrap_or(path.len())];
    match js::decode_uri_component(path) {
        Err(_) if file.is_none() => path.to_owned(),
        _ => file_link::decode(path),
    }
}

fn data(rest: &str) -> Option<Vec<u8>> {
    let (kind, body) = rest.split_once(',')?;
    let kind = kind.to_ascii_lowercase();
    if !kind.starts_with("image/") {
        return None;
    }
    if kind.ends_with(";base64") {
        STANDARD.decode(body.trim()).ok()
    } else {
        Some(file_link::decode(body).into_bytes())
    }
}

/// The sources of the pictures, videos and sounds a text names with `![..](..)`, each once.
#[must_use]
pub fn sources(text: &str) -> Vec<String> {
    markdown::picture_sources(&markdown::masked(text))
}

/// The same with the words that stand for each.
#[must_use]
pub fn named_sources(text: &str) -> Vec<(String, String)> {
    markdown::named_pictures(&markdown::masked(text))
}

/// Asks where a file an answer names can be got.
#[must_use]
pub fn file_address(thread: &str, path: &str, relative: bool) -> Call {
    let mut resource = json!({"_tag": "media-file", "threadId": thread, "path": path});
    if relative {
        resource["hostOnly"] = json!(true);
    }
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// Asks where the picture `index` of a tool's answer can be got.
#[must_use]
pub fn output_address(thread: &str, item: &str, index: usize) -> Call {
    let resource = json!({
        "_tag": "tool-output-image",
        "threadId": thread,
        "itemId": item,
        "index": index,
    });
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// Whether the server is asked for a picture or a video when all of this thread is drawn. Those of the
/// web are got from there.
#[must_use]
pub fn are_in(thread: &ThreadView) -> bool {
    let attached = |stored: &[Value]| {
        let mut all = attached::attached(stored).into_iter();
        all.any(|one| one.picture || one.mime.starts_with("video/"))
    };
    let named = |text: &str| {
        // Any folder will do: only the kind of place is looked at.
        let is_got = |source: String| {
            let is_file = matches!(named(&source, Some("/")), Named::File { .. });
            is_file && media(&source) != Some(Media::Audio)
        };
        text.contains("![") && sources(text).into_iter().any(is_got)
    };
    thread.items.iter().any(|item| match &item.kind {
        Kind::User {
            attachments, text, ..
        } => attached(attachments) || named(text),
        Kind::Question(asked) => attached(&asked.files),
        Kind::Assistant { text, .. } | Kind::Plan { text, .. } | Kind::SentMessage(text) => {
            named(text)
        }
        Kind::Tool(tool) => tool.pictures > 0 || tool.viewed.is_some(),
        _ => false,
    }) || { thread.queued.iter() }.any(|one| attached(&one.attachments))
}

/// What [`written_mark`] tells apart: the latest finished step that may write, the latest
/// checkpoint, and how many steps before that one are still under way.
pub type Mark = (Option<String>, Option<Millis>, usize);

/// `deriveWorkspaceMutationId`: changes when the agent may have written files, so that pictures of
/// the host's files are asked for again. A command, a change of a file, another tool and a subagent
/// may write; a search does not.
#[must_use]
pub fn written_mark(thread: &ThreadView) -> Option<Mark> {
    let writes = |item: &Item| match &item.kind {
        Kind::Tool(tool) => matches!(
            tool.kind,
            ToolKind::Command | ToolKind::Edit | ToolKind::Other
        ),
        Kind::Agent(_) => true,
        _ => false,
    };
    let mut latest = None;
    let mut under_way = 0;
    for item in thread.items.iter().rev().filter(|item| writes(item)) {
        if item.status == Status::Running {
            under_way += usize::from(latest.is_some());
        } else if latest.is_none() {
            latest = Some(item.id.clone());
        }
    }
    let checkpoint = thread.turns.iter().filter_map(|turn| turn.completed).max();
    (latest.is_some() || checkpoint.is_some()).then_some((latest, checkpoint, under_way))
}

/// `viewedImagePreviewPath`: the picture a tool says it looked at.
#[must_use]
pub fn viewed_path(path: &str) -> Option<&str> {
    let path = path.trim();
    let remote = path.split_once("://").is_some_and(|(scheme, _)| {
        !scheme.eq_ignore_ascii_case("file") && file_link::has_scheme_word(&format!("{scheme}:"))
    });
    let fits = path.len() <= 4096 && !path.contains(['\r', '\n']) && !remote;
    let lower = path.to_ascii_lowercase();
    let picture = (lower.rsplit_once('.')).is_some_and(|(_, end)| PICTURES.contains(&end));
    (fits && picture).then_some(path)
}

/// `toolOutputImages`: how many pictures a tool's answer holds that the server gives out.
#[must_use]
pub fn output_images(output: &Value) -> usize {
    let block = |block: &Value| {
        if block["type"] != "image" {
            return false;
        }
        let source = block.get("source").filter(|source| source.is_object());
        let mime = match source {
            Some(source) if source["type"] != "base64" => return false,
            Some(source) => source["media_type"].as_str(),
            None => block["mimeType"].as_str(),
        };
        mime.is_some_and(|mime| SERVED.contains(&mime.to_ascii_lowercase().as_str()))
    };
    let blocks = output.as_array().or_else(|| output["content"].as_array());
    let count = match blocks {
        Some(blocks) => blocks.iter().filter(|one| block(one)).count(),
        None => usize::from(block(output)),
    };
    count.min(MOST_OUTPUT_IMAGES)
}

/// The answer without its pictures' blocks, which are shown and not printed. Null when nothing
/// else is in it.
#[must_use]
pub fn without_images(output: &Value) -> Value {
    let image = |block: &Value| block["type"] == "image";
    let blocks = output.as_array().or_else(|| output["content"].as_array());
    match blocks {
        Some(blocks) => {
            let rest: Vec<Value> = blocks.iter().filter(|one| !image(one)).cloned().collect();
            if rest.is_empty() {
                Value::Null
            } else {
                Value::Array(rest)
            }
        }
        None if image(output) => Value::Null,
        None => output.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_is_told_from_another_as_upstream_does() {
        let cwd = Some("/work/app");
        let file = |path: &str, relative| Named::File {
            path: path.to_owned(),
            relative,
        };
        assert_eq!(
            named("shots/a b.png", cwd),
            file("/work/app/shots/a b.png", true)
        );
        assert_eq!(
            named("<shots/a%20b.png>", cwd),
            file("/work/app/shots/a b.png", true)
        );
        assert_eq!(named("/tmp/x.png?raw=1", cwd), file("/tmp/x.png", false));
        assert_eq!(named("file:///tmp/x.png", cwd), file("/tmp/x.png", false));
        assert_eq!(
            named("//example.invalid/x.png", cwd),
            Named::Web("https://example.invalid/x.png".to_owned())
        );
        assert_eq!(
            named("HTTPS://example.invalid/x.png", cwd),
            Named::Web("HTTPS://example.invalid/x.png".to_owned())
        );
        assert_eq!(
            named("data:image/png;base64,aGk=", cwd),
            Named::Data(b"hi".to_vec())
        );
        for blocked in [
            "",
            "#top",
            "~/x.png",
            "mailto:a@b.c",
            "blob:x",
            "file:x.png",
            r"\\host\share\x.png",
            "data:text/html,x",
        ] {
            assert_eq!(named(blocked, cwd), Named::Blocked, "{blocked}");
        }
        assert_eq!(named("x.png", None), Named::Blocked);
    }

    /// What upstream's `markdownImageSizeKey` answers for each.
    #[test]
    fn a_size_is_told_under_the_same_name_as_upstream() {
        for (source, key) in [
            ("charts/a.png", "charts/a.png"),
            ("./a.png", "./a.png"),
            (" a.png ", "a.png"),
            ("<my shots/a b.png>", "my shots/a b.png"),
            ("/w/a%20b.png", "/w/a b.png"),
            ("charts/a.png?raw=1", "charts/a.png"),
            ("file:///w/a%20b.png?x=1#y", "/w/a b.png"),
            ("FILE:///w/a.png", "/w/a.png"),
            ("100%.png", "100%.png"),
            ("50% a%20b.png", "50% a%20b.png"),
            ("file:///w/50% a%20b.png", "/w/50% a b.png"),
        ] {
            assert_eq!(size_key(source), key, "{source}");
        }
    }

    #[test]
    fn media_is_known_by_the_ending() {
        assert_eq!(media("a/b.PNG"), Some(Media::Picture));
        assert_eq!(media("clip.mp4?x=.png"), Some(Media::Video));
        assert_eq!(media("say.opus"), Some(Media::Audio));
        assert_eq!(media("https://a.png"), None);
        assert_eq!(media("https://x.invalid/a.gif#f"), Some(Media::Picture));
        assert_eq!(media("data:video/mp4;base64,AA"), Some(Media::Video));
        assert_eq!(media("notes.txt"), None);
    }

    #[test]
    fn pictures_of_an_answer_are_counted() {
        let image = json!({"type": "image", "mimeType": "image/png", "data": "AA"});
        let claude =
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/JPEG"}});
        let svg = json!({"type": "image", "mimeType": "image/svg+xml"});
        let by_address = json!({"type": "image", "source": {"type": "url"}});
        let text = json!({"type": "text", "text": "x"});
        assert_eq!(
            output_images(&json!([text, image, claude, svg, by_address])),
            2
        );
        assert_eq!(output_images(&json!({ "content": [image] })), 1);
        assert_eq!(output_images(&image), 1);
        assert_eq!(output_images(&json!(vec![image.clone(); 12])), 8);
        assert_eq!(output_images(&json!("an image")), 0);
    }

    #[test]
    fn a_viewed_picture_is_a_file_of_the_host() {
        assert_eq!(viewed_path(" /tmp/a.png "), Some("/tmp/a.png"));
        assert_eq!(viewed_path("file:///tmp/a.png"), Some("file:///tmp/a.png"));
        assert_eq!(viewed_path("https://x.invalid/a.png"), None);
        assert_eq!(viewed_path("/tmp/a.rs"), None);
    }
}
