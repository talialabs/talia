//! Status, headers and bytes of static files, case by case.

use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::support::Server;

fn copy(from: &Path, to: &Path, mtime: std::time::SystemTime) {
    std::fs::create_dir_all(to).expect("a folder");
    for entry in std::fs::read_dir(from).expect("the fixture") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            copy(&entry.path(), &target, mtime);
        } else {
            std::fs::copy(entry.path(), &target).expect("copied");
            std::fs::File::options()
                .write(true)
                .open(&target)
                .and_then(|file| file.set_modified(mtime))
                .expect("dated");
        }
    }
}

fn read(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/upstream")
        .join(name);
    serde_json::from_slice(&std::fs::read(path).expect("a recording")).expect("JSON")
}

#[tokio::test]
async fn every_recorded_case() {
    let cases = read("static-cases.json");
    let mtime = UNIX_EPOCH + Duration::from_secs_f64(cases["mtime"].as_f64().expect("a time"));
    let site = tempfile::tempdir().expect("a folder");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/site");
    copy(&fixture, site.path(), mtime);
    let server = Server::start(Some(site.path().to_owned())).await;

    let recorded = read("expected/static.json");
    let mut wrong = Vec::new();
    for case in recorded.as_array().expect("cases") {
        let request = &case["request"];
        let method = request["method"].as_str().unwrap_or("GET");
        let path = request["path"].as_str().expect("a path");
        let headers: Vec<(String, String)> = request["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
            .collect();
        let mut answer = server.send(method, path, &headers, Vec::new(), false).await;
        if answer.headers.contains_key("content-encoding") {
            answer.headers.remove("content-length");
        }
        let body = answer.decoded();
        let expected = &case["response"];
        let mut expected_headers: std::collections::BTreeMap<String, String> =
            serde_json::from_value(expected["headers"].clone()).expect("headers");
        // An empty answer may or may not say that it is empty.
        if body.is_empty() && method != "HEAD" {
            answer.headers.remove("content-length");
            expected_headers.remove("content-length");
        }
        let digest: String = Sha256::digest(&body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if answer.status != expected["status"]
            || answer.headers != expected_headers
            || body.len() as u64 != expected["length"]
            || digest != expected["sha256"].as_str().unwrap_or_default()
        {
            wrong.push(format!(
                "{method} {path} {headers:?}\n  talia    {} {:?} {}\n  upstream {} {:?} {}",
                answer.status,
                answer.headers,
                body.len(),
                expected["status"],
                expected_headers,
                expected["length"],
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn without_a_built_app_only_the_api_answers() {
    let server = Server::start(None).await;
    let answer = server.get("/").await;
    assert_eq!(answer.status, 503);
    assert_eq!(
        answer.body,
        b"No static directory configured and no dev URL set."
    );
}
