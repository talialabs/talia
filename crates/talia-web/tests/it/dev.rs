//! `--dev-url` against upstream's answers (`tests/upstream/dev.mjs`).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;
use talia_app::DevWeb;

use crate::support::Server;

fn recorded() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/dev.json");
    let text = std::fs::read_to_string(path).expect("the recording");
    serde_json::from_str(&text).expect("JSON")
}

#[tokio::test]
async fn a_development_server_is_served_as_upstream_serves_it() {
    let recorded = recorded();
    let url = recorded["dev"].as_str().expect("an address");
    let allowed = serde_json::from_value(recorded["allowed"].clone()).expect("origins");
    let dev = DevWeb {
        url: Some(url.to_owned()),
        origin: Some(url.trim_end_matches('/').to_owned()),
        allowed_origins: allowed,
    };
    let site = tempfile::tempdir().expect("a folder");
    std::fs::write(site.path().join("index.html"), "built").expect("a page");
    let built = Some(site.path().to_owned());

    let mut wrong = Vec::new();
    for (name, static_dir) in [("built", built), ("unbuilt", None)] {
        let server = Server::start_dev(static_dir, dev.clone()).await;
        for case in recorded[name].as_array().expect("cases") {
            let request = &case["request"];
            let method = request["method"].as_str().expect("a method");
            let path = request["path"].as_str().expect("a path");
            let headers: BTreeMap<String, String> =
                serde_json::from_value(request["headers"].clone()).expect("headers");
            let headers: Vec<_> = headers.into_iter().collect();
            let answer = server.send(method, path, &headers, Vec::new(), false).await;
            let expected = &case["response"];
            let expected_headers: BTreeMap<String, String> =
                serde_json::from_value(expected["headers"].clone()).expect("headers");
            let got: BTreeMap<String, String> = answer
                .headers
                .iter()
                .filter(|(name, _)| {
                    name.starts_with("access-control-")
                        || ["location", "vary", "retry-after"].contains(&name.as_str())
                })
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect();
            let body = expected["body"].as_str();
            if answer.status != expected["status"]
                || got != expected_headers
                || body.is_some_and(|body| answer.body != body.as_bytes())
            {
                wrong.push(format!(
                    "{name}: {method} {path} {headers:?}\n  talia    {} {got:?}\n  \
                     upstream {} {expected_headers:?}",
                    answer.status, expected["status"],
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
