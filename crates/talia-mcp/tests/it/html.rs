//! `html_render` and `html_preview` over the endpoint, against upstream's
//! answers (`tests/upstream/TaliaMcpHtml.test.ts`).

use std::fs;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, Want};
use talia_kernel::{PageMessage, PageNotDrawn, PagePicture, PageRenderer, PageToDraw};
use talia_mcp::PreviewThemes;

use crate::support::{fixture, told};
use crate::tools::Server;

/// The recorder's callers, and the rows that are like them here.
const CALLERS: [(&str, &str); 3] = [
    ("thread-claude", "t-running"),
    // A thread that asks before it acts.
    ("thread-codex", "t-approval"),
    // A thread whose run is over.
    ("thread-claude-no-forge", "t-settled"),
];

/// Writes the recorder's `<uuid>` and names its caller where an attachment id
/// stands.
fn unnamed(text: &str, thread: &str, caller: &str) -> String {
    let start = format!("{thread}-v4-");
    let mut parts = text.split(&start);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str(&format!("{caller}-<uuid>"));
        out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}

#[tokio::test]
async fn the_html_tools_answer_as_upstream_does() {
    let server = Server::new(false).await;
    let attachments = server.directory.path().join("attachments");
    fs::create_dir(&attachments).unwrap();
    let files = tempfile::tempdir().unwrap();
    let dir = fs::canonicalize(files.path()).unwrap();
    let dir = dir.to_str().unwrap();
    // One byte a character.
    for file in fixture("html_pages.json")["files"].as_array().unwrap() {
        let name = file["name"].as_str().unwrap();
        if ["dot.png", "ok.html"].contains(&name) {
            let head = file["head"].as_str().unwrap().chars();
            let bytes: Vec<u8> = head.map(|c| u8::try_from(c).unwrap()).collect();
            fs::write(files.path().join(name), bytes).unwrap();
        }
    }
    // The recording was made on this one.
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let machine = format!("{os}-{arch}");

    let recorded = fixture("wire/html-tools.json");
    let mut shown = 0;
    for call in recorded["calls"].as_array().unwrap() {
        let label = &call["label"];
        let caller = call["caller"].as_str().unwrap();
        // Clients from outside a thread are not built.
        let Some((_, thread)) = CALLERS.iter().find(|(name, _)| *name == caller) else {
            assert_eq!(caller, "outside-client", "{label}");
            continue;
        };
        let arguments = call["arguments"].to_string().replace("{dir}", dir);
        let arguments: Value = serde_json::from_str(&arguments).unwrap();
        let (session, _lease) = server.world.sign_in(thread).await;
        let params = json!({ "name": call["tool"], "arguments": arguments });
        let answer = server.world.ask(&session, "tools/call", params).await;
        let answer = answer.to_string().replace(dir, "{dir}");
        let answer = unnamed(&answer.replace(&machine, "linux-x64"), thread, caller);
        let answer: Value = serde_json::from_str(&answer).unwrap();
        for key in ["result", "error"] {
            assert_eq!(answer.get(key), told(call).get(key), "{label}");
        }
        if call["tool"] == "html_render" && answer["result"].get("structuredContent").is_some() {
            shown += 1;
        }
    }
    assert!(shown > 0);
    // What was refused left no page behind.
    assert_eq!(fs::read_dir(attachments).unwrap().count(), shown);
}

/// Stands in for talia-preview's browser and keeps what it was asked.
#[derive(Default)]
struct Painter(Mutex<Vec<(PageToDraw, Value)>>);

impl Painter {
    fn asked(&self) -> (PageToDraw, Value) {
        self.0.lock().unwrap().pop().expect("the browser was asked")
    }
}

#[async_trait]
impl PageRenderer for Painter {
    async fn picture(
        &self,
        page: PageToDraw,
        width: u32,
        light: bool,
    ) -> Result<PagePicture, PageNotDrawn> {
        let broken = page.html.contains("breaks");
        let asked = json!({ "width": width, "light": light });
        self.0.lock().unwrap().push((page, asked));
        if broken {
            return Err(PageNotDrawn("it broke".to_owned()));
        }
        Ok(PagePicture {
            png: "cG5n".to_owned(),
            content_height: 5000,
            captured_height: 4000,
            console: vec![PageMessage {
                level: "warning",
                text: "hi".to_owned(),
            }],
        })
    }

    async fn heights(&self, page: PageToDraw, widths: &[u32]) -> Option<Vec<(u32, u32)>> {
        let measured = !page.html.contains("unmeasured");
        self.0.lock().unwrap().push((page, json!(widths)));
        measured.then(|| vec![(320, 90), (728, 80)])
    }
}

#[derive(Default)]
struct Brush {
    painter: Arc<Painter>,
    themes: OnceLock<Want<PreviewThemes>>,
}

impl Feature for Brush {
    fn name(&self) -> &'static str {
        "brush"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn PageRenderer>(self.painter.clone());
        let _ = self.themes.set(app.wants::<PreviewThemes>());
    }
}

#[tokio::test]
async fn a_browser_gives_the_picture_and_the_heights() {
    let brush = Brush::default();
    let server = Server::beside(&brush).await;
    let attachments = server.directory.path().join("attachments");
    fs::create_dir(&attachments).unwrap();
    let (session, _lease) = server.world.sign_in("t-running").await;
    let call = async |name: &str, arguments: Value| {
        let params = json!({ "name": name, "arguments": arguments });
        let answer = server.world.ask(&session, "tools/call", params).await;
        answer["result"].clone()
    };
    // What upstream gives a page to measure it with.
    let recorded = fixture("render_fragments.json");
    let dark = recorded[0]["fragment"].as_str().unwrap();

    let shown = call(
        "html_render",
        json!({ "html": "<p>a", "title": "A", "height": 90 }),
    )
    .await;
    let reference = &shown["structuredContent"]["htmlRender"];
    assert_eq!(
        reference["heights"],
        json!([[320, 90], [728, 80]]),
        "{shown}"
    );
    let names: Vec<&String> = reference.as_object().unwrap().keys().collect();
    assert_eq!(names, ["attachmentId", "title", "height", "heights"]);
    let (page, widths) = brush.painter.asked();
    assert_eq!(page.fragment, dark);
    assert!(
        page.html.contains("<style id=\"t3-theme\">"),
        "{}",
        page.html
    );
    assert_eq!(widths.as_array().unwrap().len(), 9);
    let stored = attachments.join(format!(
        "{}.html",
        reference["attachmentId"].as_str().unwrap()
    ));
    assert_eq!(fs::read_to_string(stored).unwrap(), page.html);

    let html = json!({ "html": "unmeasured", "title": "B", "height": 90 });
    let shown = call("html_render", html).await;
    assert!(
        shown["structuredContent"]["htmlRender"]["heights"].is_null(),
        "{shown}"
    );
    brush.painter.asked();

    let drawn = call("html_preview", json!({ "html": "<p>a" })).await;
    let metadata = concat!(
        r#"{"width":728,"contentHeight":5000,"capturedHeight":4000,"#,
        r#""consoleMessages":[{"level":"warning","text":"hi"}],"#,
        r#""screenshot":{"mimeType":"image/png","width":728,"height":4000}}"#,
    );
    let content = json!([
        { "type": "text", "text": metadata },
        { "type": "image", "data": "cG5n", "mimeType": "image/png" },
    ]);
    assert_eq!(drawn["content"], content, "{drawn}");
    assert_eq!(drawn["structuredContent"].to_string(), metadata);
    assert_eq!(drawn["isError"], false);
    let (page, asked) = brush.painter.asked();
    assert_eq!(asked, json!({ "width": 728, "light": false }));
    assert_eq!(page.fragment, dark);

    // Who looks at the thread decides the colours, unless the call says which.
    let themes = brush.themes.get().and_then(Want::get).unwrap();
    let viewer = recorded[2]["viewer"].clone();
    let _looking = themes.watch("t-running", viewer);
    let small = json!({ "html": "<p>a", "width": 100 });
    call("html_preview", small).await;
    let (page, asked) = brush.painter.asked();
    assert_eq!(asked, json!({ "width": 240, "light": false }));
    assert_eq!(page.fragment, recorded[2]["fragment"].as_str().unwrap());
    let other = json!({ "html": "<p>a", "width": 9999, "appearance": "light" });
    call("html_preview", other).await;
    let (page, asked) = brush.painter.asked();
    assert_eq!(asked, json!({ "width": 1600, "light": true }));
    assert_eq!(page.fragment, recorded[3]["fragment"].as_str().unwrap());

    let failed = call("html_preview", json!({ "html": "breaks" })).await;
    assert_eq!(failed["content"][0]["text"], "it broke", "{failed}");
    assert_eq!(
        failed["structuredContent"]["error"]["_tag"],
        "OrchestratorMcpFailure"
    );
}
