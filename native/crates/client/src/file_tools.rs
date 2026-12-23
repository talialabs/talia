//! What can be done with an open file: editing, rendered forms, finding, comments, downloading: the requests, and what their answers mean.

pub mod markdown;
pub mod save;
pub mod text;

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

/// Writes a file of `cwd`, making it if it is gone. Never asked twice.
#[must_use]
pub fn write(cwd: &str, path: &str, contents: &str) -> Call {
    Call::change(
        "projects.writeFile",
        json!({"cwd": cwd, "relativePath": path, "contents": contents}),
    )
}

/// How files are shown, which holds for every file (the web app keeps it in the browser).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Views {
    /// Markdown is rendered rather than shown as its source.
    pub markdown: bool,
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
        }
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_file_views(&self, views: Views) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        let value = json!({ "renderMarkdown": views.markdown });
        std::fs::write(self.folder().join(VIEWS), talia_json::stringify(&value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_taken_by_its_ending() {
        for picture in ["a.PNG", "x/y.jpeg", "b.svg", "c.webp", "d.gif", "e.heic"] {
            assert_eq!(form(picture), Form::Picture, "{picture}");
        }
        for markdown in ["README.md", "a.MDX", "notes.mkd"] {
            assert_eq!(form(markdown), Form::Markdown, "{markdown}");
        }
        for text in ["a.rs", "png", "a.md.txt", "Makefile"] {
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
            .keep_file_views(Views { markdown: true })
            .expect("written");
        assert!(Store::new(folder.path()).file_views().markdown);
    }
}
