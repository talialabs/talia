//! The pictures and files of a sent message, as the web app shows them.

pub mod words;

use std::fmt;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::client::Call;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub id: String,
    pub name: String,
    pub picture: bool,
    /// As the server tells it; empty where it does not.
    pub mime: String,
    /// In bytes.
    pub size: u64,
    /// The words were pasted and went as a file, which is not called by its name.
    pub pasted: bool,
    /// Of a message the server does not show yet: it cannot be saved from there.
    pub sending: bool,
}

impl Attached {
    /// What it is called (`userMessageFileLabel`).
    #[must_use]
    pub fn label(&self) -> &str {
        if self.pasted {
            "Pasted text"
        } else {
            &self.name
        }
    }

    /// The line under its name on a card: the ending of its name and its size.
    #[must_use]
    pub fn facts(&self) -> String {
        let size = match self.sending {
            true => "Sending\u{2026}".to_owned(),
            false => bytes(self.size),
        };
        if self.pasted {
            return size;
        }
        let ending = self.name.rsplit_once('.').map(|(_, ending)| ending);
        let ending = ending.filter(|ending| {
            (1..=8).contains(&ending.len())
                && ending.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
        let kind = ending.map_or_else(|| "File".to_owned(), str::to_ascii_uppercase);
        format!("{kind} \u{b7} {size}")
    }
}

/// A picture's pixels, four bytes to each.
#[derive(Clone, PartialEq, Eq)]
pub struct Decoded {
    /// The file's own width and height.
    pub natural: (u32, u32),
    /// Of the pixels here, which can be fewer.
    pub size: (u32, u32),
    pub rgba: Vec<u8>,
}

impl fmt::Debug for Decoded {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "Decoded {:?} of {:?}", self.size, self.natural)
    }
}

/// Makes pixels of a file, on a thread beside the window's.
pub type Decoder = fn(&[u8]) -> Option<Decoded>;

/// The tag of a refusal that says: get it where it is.
pub const MOVED: &str = "media.moved";

/// Where a file comes from.
#[derive(Clone, Debug)]
pub enum Source {
    /// Of the server's, by the path it gave for it.
    Path(String),
    /// As [`Path`](Self::Path), up to `largest` bytes: more than another file may have, or less.
    Sized { path: String, largest: usize },
    /// Of the server's, asked for with the session's token: what it says about this session.
    Own(String),
    /// Of the web, by its address: a picture an answer names.
    Web(String),
    /// A picture a pull request's text names: of the server's by the path it gave (`served`),
    /// else of the web. With `kind` only its type is asked, one byte, and the file's bytes are
    /// the words of it. A refusal with the tag [`MOVED`] says that the server leaves it to the
    /// client.
    Media {
        address: String,
        served: bool,
        kind: bool,
    },
    /// Of the ACP registry: the icon of one of its agents.
    AgentIcon(String),
    /// Nothing to get: answers, with no bytes, only if the server can be had now and is the one of
    /// this session. Asked before another program is given an address of the server's.
    Reach,
    /// A video or a sound of the server's by the path it gave, for the system's player: the bytes are
    /// a [`Played`](crate::media_relay::Played) with an address on this machine, and no bytes of the
    /// file are got yet. `of` is what the server was asked for when it gave the path: under that it is
    /// kept, as the path is another one every time.
    Played { path: String, of: Value },
    /// An HTML file of the server's by the path it gave, for the system's web engine, which gets
    /// what lies beside it too. Answers as [`Played`](Self::Played) does. `at` is the address the
    /// engine has the same file at: it stays, though the server's path is another every time.
    Shown { path: String, at: Option<String> },
    /// The document of an MCP app by the path the server gave, for the system's web engine. Answers
    /// as [`Played`](Self::Played) does.
    App(String),
    /// It is here already.
    File(Arc<[u8]>),
}

/// A file with its pixels, when it is a picture that can be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub bytes: Arc<[u8]>,
    pub decoded: Option<Decoded>,
}

/// What a message carries, as the server stores it.
#[must_use]
pub fn attached(stored: &[Value]) -> Vec<Attached> {
    stored
        .iter()
        .filter_map(|one| {
            Some(Attached {
                id: one["id"].as_str()?.to_owned(),
                name: one["name"].as_str().unwrap_or_default().to_owned(),
                picture: one["type"] == "image",
                mime: one["mimeType"].as_str().unwrap_or_default().to_owned(),
                size: one["sizeBytes"].as_u64().unwrap_or_default(),
                pasted: one["source"]["_tag"] == "pasted-text",
                sending: one["sending"] == true,
            })
        })
        .collect()
}

/// Asks where an attachment can be got; [`address`] reads the answer.
#[must_use]
pub fn ask(attachment: &str) -> Call {
    let resource = json!({"_tag": "attachment", "attachmentId": attachment});
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// The same question for a picture that is shown with at most so many pixels: a server that can make
/// one sends a copy with no more of them, every other one the file.
#[must_use]
pub fn in_room(mut call: Call, (width, height): (u32, u32)) -> Call {
    call.payload["fit"] = json!({ "width": width, "height": height });
    call
}

/// How large the picture of the file is that the server speaks of, as it is seen upright.
#[must_use]
pub fn own_size(answer: &Value) -> Option<(u32, u32)> {
    let side = |name| u32::try_from(answer["imageDimensions"][name].as_u64()?).ok();
    side("width").zip(side("height"))
}

/// How large the picture of a PNG is, as a server's copies are ones.
#[must_use]
pub fn png_size(file: &[u8]) -> Option<(u32, u32)> {
    let sizes = file.strip_prefix(b"\x89PNG\r\n\x1a\n")?.get(8..16)?;
    let (width, height) = sizes.split_first_chunk()?;
    let height = height.first_chunk()?;
    Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)))
}

/// Whether a picture of this size is a copy with fewer pixels of one of its `own`.
#[must_use]
pub fn is_copy(size: (u32, u32), own: (u32, u32)) -> bool {
    size != own && size.0 <= own.0 && size.1 <= own.1
}

/// Asks where the document of an MCP app can be got, for the one frame `document` (a UUID): the
/// server puts into it what it runs on, and its answer has a [`proof`] of that.
#[must_use]
pub fn ask_app(attachment: &str, document: &str) -> Call {
    let resource = json!({
        "_tag": "attachment", "attachmentId": attachment, "mimeType": "text/html",
        "disposition": "inline", "renderIntent": "mcp-app", "mcpAppDocumentId": document,
    });
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// The path on the server, with what allows getting it.
#[must_use]
pub fn address(answer: &Value) -> Option<&str> {
    answer["relativeUrl"].as_str()
}

/// Whether the server binds an app to its document: without that the app hears nobody.
#[must_use]
pub fn proof(answer: &Value) -> bool {
    { answer["mcpAppDocumentProof"].as_str() }.is_some_and(|proof| !proof.trim().is_empty())
}

/// `formatBytes`: two places under 10, one under 100, none above.
#[must_use]
pub fn bytes(size: u64) -> String {
    if size < 1024 {
        return format!("{size} B");
    }
    #[expect(clippy::cast_precision_loss, reason = "shown with three digits")]
    let mut next = size as f64 / 1024.0;
    let mut unit = 0;
    loop {
        let (rounded, places) = [(100.0, 2, 10.0), (10.0, 1, 100.0)]
            .into_iter()
            .map(|(scale, places, below)| ((next * scale).round() / scale, places, below))
            .find(|(rounded, _, below)| rounded < below)
            .map_or((next.round(), 0), |(rounded, places, _)| (rounded, places));
        if rounded < 1024.0 || unit == 3 {
            return format!("{rounded:.places$} {}", ["KB", "MB", "GB", "TB"][unit]);
        }
        next /= 1024.0;
        unit += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_written_as_the_web_app_writes_it() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.00 KB");
        assert_eq!(bytes(20 * 1024 + 512), "20.5 KB");
        assert_eq!(bytes(300 * 1024), "300 KB");
        assert_eq!(bytes(1_048_200), "1.00 MB");
    }

    #[test]
    fn pictures_and_files_are_told_apart() {
        let stored = [
            json!({"type": "image", "id": "a", "name": "shot.png", "sizeBytes": 12}),
            json!({"type": "file", "id": "b", "name": "log.csv", "sizeBytes": 2048}),
        ];
        let read = attached(&stored);
        assert_eq!(
            read.iter().map(|one| one.picture).collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(ask("a").payload["resource"]["attachmentId"], "a");
    }

    #[test]
    fn a_copy_is_told_from_the_file_by_its_size() {
        let asked = in_room(ask("a"), (960, 480));
        assert_eq!(asked.payload["fit"], json!({"width": 960, "height": 480}));
        assert_eq!(asked.payload["resource"], ask("a").payload["resource"]);
        let answer = json!({"imageDimensions": {"width": 1600, "height": 1000}});
        let own = own_size(&answer).expect("its size");
        assert!(is_copy((960, 600), own));
        assert!(!is_copy(own, own), "an older server sends the file");
        assert!(!is_copy((1000, 1600), own), "another one by now");
        assert!(is_copy((960, 1), (3000, 1)));
        assert_eq!(own_size(&json!({"relativeUrl": "/a"})), None);
        let mut file = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        assert_eq!(png_size(&file), None);
        file.extend([0, 0, 3, 192, 0, 0, 2, 88]);
        assert_eq!(png_size(&file), Some((960, 600)));
    }
}
