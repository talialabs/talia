//! `html_render` and `html_preview` over the endpoint, against upstream's
//! answers (`tests/upstream/TaliaMcpHtml.test.ts`).

use std::fs;

use serde_json::{Value, json};

use crate::support::fixture;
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
            assert_eq!(answer.get(key), call.get(key), "{label}");
        }
        if call["tool"] == "html_render" && answer["result"].get("structuredContent").is_some() {
            shown += 1;
        }
    }
    assert!(shown > 0);
    // What was refused left no page behind.
    assert_eq!(fs::read_dir(attachments).unwrap().count(), shown);
}
