//! The pages upstream prepared and stored (`tests/upstream/TaliaMcpHtml.test.ts`).

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::{Internal, PageError, prepare, read_file};

const BOOTSTRAP: &str = include_str!("../../data/html_bootstrap.html");

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/html_pages.json");
    let text = fs::read_to_string(path).expect("the file is part of the tests");
    serde_json::from_str(&text).expect("JSON")
}

/// The files the recorder had.
fn make_files(folder: &Path, files: &Value) {
    let dir = folder.to_str().unwrap();
    for file in files.as_array().unwrap() {
        let path = folder.join(file["name"].as_str().unwrap());
        if file["folder"] == true {
            fs::create_dir(&path).unwrap();
        } else if let Some(target) = file["link"].as_str() {
            std::os::unix::fs::symlink(folder.join(target), &path).unwrap();
        } else if let Some(target) = file["hardLink"].as_str() {
            fs::hard_link(folder.join(target), &path).unwrap();
        } else {
            let head = file["head"].as_str().unwrap().replace("{dir}", dir);
            // One byte a character.
            let bytes: Vec<u8> = head.chars().map(|c| u8::try_from(c).unwrap()).collect();
            fs::write(&path, bytes).unwrap();
            if let Some(size) = file["size"].as_u64() {
                let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
                file.set_len(size).unwrap();
            }
        }
    }
}

fn tag(error: &PageError) -> &'static str {
    match error {
        PageError::File(_) => "HtmlRenderFileError",
        PageError::FileNotFound(_) => "HtmlRenderFileNotFoundError",
        PageError::FileTooLarge { .. } => "HtmlRenderFileTooLargeError",
        PageError::ImagesNotFound(_) => "HtmlRenderImagesNotFoundError",
        PageError::LocalImagesDenied(_) => "HtmlRenderLocalImagesDeniedError",
        PageError::ImageTooLarge { .. } => "HtmlRenderImageTooLargeError",
        PageError::PageTooLarge(_) => "HtmlRenderPageTooLargeError",
        PageError::ViewportHeight(_) => "HtmlRenderViewportHeightError",
        PageError::Store => "HtmlRenderStoreError",
    }
}

struct Around {
    _root: tempfile::TempDir,
    dir: String,
    state: String,
}

impl Around {
    fn new(files: &Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let real = fs::canonicalize(root.path()).unwrap();
        let (dir, state) = (real.join("files"), real.join("state"));
        fs::create_dir(&dir).unwrap();
        fs::create_dir_all(state.join("secrets")).unwrap();
        fs::write(
            state.join("secrets/page.html"),
            "<!doctype html><title>t</title><p>page</p>",
        )
        .unwrap();
        make_files(&dir, files);
        Self {
            dir: dir.to_str().unwrap().to_owned(),
            state: state.to_str().unwrap().to_owned(),
            _root: root,
        }
    }

    fn fill(&self, text: &str) -> String {
        text.replace("{dir}", &self.dir)
            .replace("{state}", &self.state)
    }

    /// What differs from the recorded case, if anything.
    fn differs(&self, case: &Value, outcome: Result<String, PageError>) -> Option<String> {
        let out = |text: &str| {
            text.replace(BOOTSTRAP, "{bootstrap}")
                .replace(&self.dir, "{dir}")
                .replace(&self.state, "{state}")
        };
        let ours = match outcome {
            Ok(page) => serde_json::json!({ "ok": out(&page) }),
            Err(error) => serde_json::json!({
                "error": { "tag": tag(&error), "message": out(&error.to_string()) },
            }),
        };
        let key = if case.get("ok").is_some() {
            "ok"
        } else {
            "error"
        };
        (ours.get(key) != case.get(key)).then(|| {
            let what = case.get("html").or_else(|| case.get("path")).unwrap();
            let cut = |value: &Value| value.to_string().chars().take(600).collect::<String>();
            format!(
                "{what}\n  upstream {}\n  ours     {}",
                cut(&case[key]),
                cut(&ours)
            )
        })
    }
}

#[test]
fn pages_are_prepared_as_upstream_prepares_them() {
    let fixture = fixture();
    let around = Around::new(&fixture["files"]);
    let cases = fixture["prepared"].as_array().unwrap();
    assert!(cases.len() > 100);
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let html = around.fill(case["html"].as_str().unwrap());
            let local = case["localImages"].as_bool().unwrap();
            around.differs(case, prepare(&html, local))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn files_are_read_under_upstreams_rules() {
    let fixture = fixture();
    let around = Around::new(&fixture["files"]);
    let internal = Internal {
        state_dir: around.state.clone().into(),
    };
    let cases = fixture["published"].as_array().unwrap();
    assert!(cases.len() > 20);
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let path = around.fill(case["path"].as_str().unwrap());
            let page = read_file(&path, &internal).and_then(|page| prepare(&page, true));
            around.differs(case, page)
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_large_page_takes_no_noticeable_time() {
    let body = "<div class=\"a\" style=\"width:1px\">text <!-- note --></div>\n".repeat(5_000);
    let page = format!(
        "<!doctype html><head><style>a{{b:'c'}}</style></head><body>{body}\
         <img src=\"data:image/png;base64,{}\"></body>",
        "A".repeat(500_000)
    );
    let prepared = prepare(&page, false).unwrap();
    assert!(prepared.len() > page.len());
}
