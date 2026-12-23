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
    /// HTML: source, or the page as the server's browser draws it.
    Page,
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
    } else if ends_with_one_of(path, &[".html", ".htm"]) {
        Form::Page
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

/// Asks where an HTML file can be got, with what lies beside it (`WorkspaceBrowserPreview`). The
/// server serves a file of the thread's folder with the files of its folder that a page loads; one
/// outside it alone. A thread that is only begun names the folder, having none at the server yet.
#[must_use]
pub fn page_resource(thread: &str, cwd: &str, path: &str, begun: bool) -> Call {
    let whole = absolute(cwd, path);
    let inside = whole.starts_with(&format!("{}/", cwd.trim_end_matches('/')));
    let resource = if begun {
        json!({"_tag": "draft-workspace-file", "cwd": cwd, "path": whole})
    } else {
        let tag = if inside {
            "workspace-file"
        } else {
            "media-file"
        };
        json!({"_tag": tag, "threadId": thread, "path": whole})
    };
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
    /// HTML is shown as the page it is.
    pub page: bool,
}

impl Default for Views {
    fn default() -> Self {
        Self {
            markdown: false,
            table: true,
            page: true,
        }
    }
}

const VIEWS: &str = "file-views.json";
/// The tabs of the server's browser that were opened to draw a file and are not known closed.
const PAGES: &str = "file-pages.json";

/// One of them: the server it is on, its thread and its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageTab {
    pub server: String,
    pub thread: String,
    pub tab: String,
}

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
            page: value["renderBrowserFile"].as_bool().unwrap_or(true),
        }
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_file_views(&self, views: Views) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        let value = json!({
            "renderMarkdown": views.markdown,
            "renderTable": views.table,
            "renderBrowserFile": views.page,
        });
        std::fs::write(self.folder().join(VIEWS), talia_json::stringify(&value))
    }

    #[must_use]
    pub fn page_tabs(&self) -> Vec<PageTab> {
        let text = std::fs::read_to_string(self.folder().join(PAGES));
        let value: Value = text
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let one = |value: &Value| {
            Some(PageTab {
                server: value["server"].as_str()?.to_owned(),
                thread: value["thread"].as_str()?.to_owned(),
                tab: value["tab"].as_str()?.to_owned(),
            })
        };
        let all = value.as_array().map_or(&[][..], Vec::as_slice);
        all.iter().filter_map(one).collect()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_page_tabs(&self, tabs: &[PageTab]) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        let one =
            |one: &PageTab| json!({"server": one.server, "thread": one.thread, "tab": one.tab});
        let value = Value::Array(tabs.iter().map(one).collect());
        std::fs::write(self.folder().join(PAGES), talia_json::stringify(&value))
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
        for page in ["index.html", "a/B.HTM"] {
            assert_eq!(form(page), Form::Page, "{page}");
        }
        for text in [
            "a.rs",
            "png",
            "a.md.txt",
            "Makefile",
            "a.csv.bak",
            "a.xhtml",
        ] {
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
    fn a_page_is_asked_for_with_what_lies_beside_it() {
        let asked = |path, begun| {
            let call = page_resource("t1", "/work/app", path, begun);
            assert_eq!(call.method, "assets.createUrl");
            call.payload["resource"].clone()
        };
        let inside =
            json!({"_tag": "workspace-file", "threadId": "t1", "path": "/work/app/a/i.html"});
        assert_eq!(asked("a/i.html", false), inside);
        assert_eq!(asked("/work/app/a/i.html", false), inside);
        assert_eq!(asked("/work/apple/i.html", false)["_tag"], "media-file");
        assert_eq!(
            asked("i.html", true),
            json!({"_tag": "draft-workspace-file", "cwd": "/work/app", "path": "/work/app/i.html"})
        );
    }

    #[test]
    fn the_tabs_that_draw_files_are_kept() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        assert!(store.page_tabs().is_empty());
        let tabs = vec![PageTab {
            server: "s".into(),
            thread: "t".into(),
            tab: "b".into(),
        }];
        store.keep_page_tabs(&tabs).expect("written");
        assert_eq!(Store::new(folder.path()).page_tabs(), tabs);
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
                page: false,
            })
            .expect("written");
        let read = Store::new(folder.path()).file_views();
        assert!(read.markdown && !read.table && !read.page);
    }
}
