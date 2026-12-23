//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: the requests, and what their answers mean.

pub mod diff;
pub mod markdown;
pub mod save;
pub mod table;
pub mod text;

use std::fmt::Write as _;
use std::io;

use serde_json::{Value, json};

use crate::client::Call;
use crate::store::Store;

/// What a file is looked at as, by its name (`FilePreviewPanel.tsx` and `packages/shared`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Shown as a picture, never as text.
    Picture,
    /// Source, or rendered on request.
    Markdown,
    /// CSV and TSV: source, or a table ([`table`]).
    Table,
    /// Text of any other kind.
    Text,
}

const PICTURES: [&str; 14] = [
    ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif", ".jpeg", ".jpg", ".png",
    ".svg", ".tif", ".tiff",
];

fn ends_with_one_of(path: &str, endings: &[&str]) -> bool {
    let lower = path.to_lowercase();
    endings.iter().any(|ending| lower.ends_with(ending))
}

#[must_use]
pub fn form(path: &str) -> Form {
    if ends_with_one_of(path, &PICTURES) || ends_with_one_of(path, &[".webp"]) {
        Form::Picture
    } else if ends_with_one_of(path, &[".md", ".mdx", ".markdown", ".mdown", ".mkd"]) {
        Form::Markdown
    } else if table::delimiter(path).is_some() {
        Form::Table
    } else {
        Form::Text
    }
}

/// Where the file is: a path from the thread's folder is below it.
#[must_use]
pub fn absolute(cwd: &str, path: &str) -> String {
    if path.starts_with('/') || path.starts_with('~') {
        return path.to_owned();
    }
    format!("{}/{path}", cwd.trim_end_matches('/'))
}

/// Asks where a picture of the thread's folder, or of the host, can be got.
#[must_use]
pub fn picture_address(thread: &str, cwd: &str, path: &str) -> Call {
    let resource = json!({
        "_tag": "media-file",
        "threadId": thread,
        "path": absolute(cwd, path),
    });
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// The `_tag` of a write that was not made: the file is not what `expected` says.
pub const FILE_CHANGED: &str = "ProjectFileChangedError";

/// Writes a file of `cwd`. Never asked twice. With `expected`, the text `projects.readFile`
/// answered for it, talia's server writes only over a file that still says that
/// ([`FILE_CHANGED`] otherwise, also when it is gone); other servers ignore it. Without it the
/// file is made if it is gone.
#[must_use]
pub fn write(cwd: &str, path: &str, contents: &str, expected: Option<&str>) -> Call {
    let mut payload = json!({"cwd": cwd, "relativePath": path, "contents": contents});
    if let Some(read) = expected {
        payload["expected"] = sha256(read).into();
    }
    Call::change("projects.writeFile", payload)
}

/// SHA-256 of the text's UTF-8 bytes, in lower-case hex.
fn sha256(text: &str) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in hash.as_ref() {
        // Writing to a string cannot fail.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// How files are shown, which holds for every file (the web app keeps it in the browser).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Views {
    /// Markdown is rendered rather than shown as its source.
    pub markdown: bool,
    /// CSV and TSV are shown as a table.
    pub table: bool,
}

impl Default for Views {
    fn default() -> Self {
        Self {
            markdown: false,
            table: true,
        }
    }
}

const VIEWS: &str = "file-views.json";

impl Store {
    #[must_use]
    pub fn file_views(&self) -> Views {
        let text = std::fs::read_to_string(self.folder().join(VIEWS));
        let value: Value = text
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Views {
            markdown: value["renderMarkdown"].as_bool().unwrap_or_default(),
            table: value["renderTable"].as_bool().unwrap_or(true),
        }
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_file_views(&self, views: Views) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        let value = json!({"renderMarkdown": views.markdown, "renderTable": views.table});
        std::fs::write(self.folder().join(VIEWS), talia_json::stringify(&value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_names_what_was_read_and_a_new_file_names_nothing() {
        let over = write("/p", "a.txt", "new", Some("abc"));
        // SHA-256 of "abc".
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(over.payload["expected"], abc);
        assert_eq!(over.payload["contents"], "new");
        assert!(
            write("/p", "a.txt", "new", None)
                .payload
                .get("expected")
                .is_none()
        );
    }

    #[test]
    fn a_file_is_taken_by_its_ending() {
        for picture in ["a.PNG", "x/y.jpeg", "b.svg", "c.webp", "d.gif", "e.heic"] {
            assert_eq!(form(picture), Form::Picture, "{picture}");
        }
        for markdown in ["README.md", "a.MDX", "notes.mkd"] {
            assert_eq!(form(markdown), Form::Markdown, "{markdown}");
        }
        for table in ["a.csv", "B.TSV"] {
            assert_eq!(form(table), Form::Table, "{table}");
        }
        for text in ["a.rs", "png", "a.md.txt", "Makefile", "a.csv.bak"] {
            assert_eq!(form(text), Form::Text, "{text}");
        }
    }

    #[test]
    fn a_picture_is_asked_for_by_its_whole_path() {
        assert_eq!(absolute("/work/app/", "a/b.png"), "/work/app/a/b.png");
        assert_eq!(absolute("/work/app", "/tmp/b.png"), "/tmp/b.png");
        let call = picture_address("t1", "/work/app", "b.png");
        assert_eq!(call.method, "assets.createUrl");
        assert_eq!(
            call.payload,
            serde_json::json!({"resource": {"_tag": "media-file", "threadId": "t1", "path": "/work/app/b.png"}})
        );
    }

    #[test]
    fn the_way_files_are_shown_is_kept() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        assert_eq!(store.file_views(), Views::default());
        store
            .keep_file_views(Views {
                markdown: true,
                table: false,
            })
            .expect("written");
        let read = Store::new(folder.path()).file_views();
        assert!(read.markdown && !read.table);
    }
}
