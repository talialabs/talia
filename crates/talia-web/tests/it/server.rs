//! The descriptor, an upload and the URLs that serve it back, replayed step by
//! step against the recording of upstream's server.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::handler::Handler;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_app::{AlwaysOn, BodyDeadline, Feature, Registry, RpcError, RpcRequest};
use talia_prims::{SeededRandom, Uuids};

use crate::support::{Answer, Server, facts};

/// What steps have answered so far, and which of talia's ids stand where the
/// recording has `<uuid-N>`.
#[derive(Default)]
struct Replay {
    saved: HashMap<String, Value>,
    ids: HashMap<String, String>,
}

impl Replay {
    fn resolve(&self, value: &Value) -> Value {
        match value {
            Value::Object(object) => match object.get("$ref").and_then(Value::as_str) {
                Some(reference) => {
                    let mut path = reference.split('.');
                    let step = path.next().expect("a step");
                    let found = path.fold(&self.saved[step], |from, key| &from[key]);
                    let part = |key| object.get(key).and_then(Value::as_str).unwrap_or_default();
                    json!(format!(
                        "{}{}{}",
                        part("prefix"),
                        found.as_str().expect("a string"),
                        part("suffix")
                    ))
                }
                None => object
                    .iter()
                    .map(|(key, value)| (key.clone(), self.resolve(value)))
                    .collect(),
            },
            Value::Array(array) => array.iter().map(|value| self.resolve(value)).collect(),
            other => other.clone(),
        }
    }

    /// Whether `actual` is `expected`, where the recording's ids, tokens and
    /// times stand for talia's own.
    fn matches(&mut self, expected: &Value, actual: &Value, key: &str) -> bool {
        if expected == actual {
            return true;
        }
        match (expected, actual) {
            (Value::Object(a), Value::Object(b)) => {
                a.keys().eq(b.keys()) && a.iter().all(|(k, v)| self.matches(v, &b[k], k))
            }
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.matches(a, b, key))
            }
            (Value::Number(_), Value::Number(n)) if key == "expiresAt" => n.is_i64(),
            (Value::String(a), Value::String(b)) => self.text(a, b),
            (a, b) => a == b,
        }
    }

    fn text(&mut self, expected: &str, actual: &str) -> bool {
        let Some((head, rest)) = expected.split_once('<') else {
            return expected == actual;
        };
        let Some((name, tail)) = rest.split_once('>') else {
            return expected == actual;
        };
        let Some(actual) = actual.strip_prefix(head) else {
            return false;
        };
        let length = if name == "token" {
            actual.find('/').unwrap_or(actual.len())
        } else {
            36
        };
        let Some(found) = actual.get(..length) else {
            return false;
        };
        if name != "token" {
            let known = self
                .ids
                .entry(name.to_owned())
                .or_insert_with(|| found.to_owned());
            if known != found {
                return false;
            }
        }
        self.text(tail, &actual[length..])
    }
}

async fn call(server: &Server, method: &str, payload: Value) -> Value {
    match server
        .app
        .rpc
        .call(RpcRequest::local(method, payload))
        .await
    {
        Ok(value) => json!({ "_tag": "Success", "value": value }),
        Err(error) => {
            let cause = match error {
                RpcError::Fail(error) => json!({ "_tag": "Fail", "error": error }),
                RpcError::Die(defect) => json!({ "_tag": "Die", "defect": defect }),
                RpcError::Interrupted => json!({ "_tag": "Interrupt" }),
            };
            json!({ "_tag": "Failure", "cause": [cause] })
        }
    }
}

/// Headers that depend on the file's own time or the host's name.
fn comparable(headers: &BTreeMap<String, String>, step: &str) -> BTreeMap<String, String> {
    let mut headers = headers.clone();
    if let Some(etag) = headers.get_mut("etag") {
        *etag = etag.split('-').next().unwrap_or_default().to_owned();
    }
    if let Some(modified) = headers.get_mut("last-modified") {
        modified.clear();
    }
    if headers.contains_key("content-encoding") {
        headers.remove("content-length");
    }
    // talia advertises less, so its descriptor is under the size that is
    // compressed; `static_files` covers compression.
    if step.starts_with("descriptor") {
        headers.remove("content-length");
        headers.remove("content-encoding");
    }
    headers
}

#[tokio::test]
async fn every_recorded_step() {
    let steps: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/server.json")).expect("JSON");
    let server = Server::start(None).await;
    let mut replay = Replay::default();
    let mut wrong = Vec::new();

    for step in &steps {
        let name = step["step"].as_str().expect("a name");
        if name == "persist-ids" {
            // Derived from the content, so both servers must reach the same.
            let ids: Vec<String> = replay.saved["persist"]["value"]["attachments"]
                .as_array()
                .expect("attachments")
                .iter()
                .map(|a| a["id"].as_str().expect("an id").replace('-', "_"))
                .collect();
            assert_eq!(json!(ids), step["ids"]);
            continue;
        }
        if let Some(method) = step["rpc"].as_str() {
            let payload = replay.resolve(&step["payload"]);
            let exit = call(&server, method, payload).await;
            if !replay.matches(&step["exit"], &exit, "") {
                wrong.push(format!(
                    "{name}\n  talia    {exit}\n  upstream {}",
                    step["exit"]
                ));
            }
            replay.saved.insert(name.to_owned(), exit);
            continue;
        }

        let request = &step["http"];
        let method = request["method"].as_str().unwrap_or("GET");
        let path = replay.resolve(&request["path"]);
        let path = path.as_str().expect("a path");
        let headers: Vec<(String, String)> = replay
            .resolve(&request["headers"])
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
            .collect();
        let body = request["body"]
            .as_str()
            .map(|body| STANDARD.decode(body).expect("base64"))
            .unwrap_or_default();
        let chunked = request["chunked"].as_bool().unwrap_or(false);
        let answer: Answer = server.send(method, path, &headers, body, chunked).await;

        let expected = &step["response"];
        let expected_headers: BTreeMap<String, String> =
            serde_json::from_value(expected["headers"].clone()).expect("headers");
        let mut theirs = comparable(&expected_headers, name);
        let mut ours = comparable(&answer.headers, name);
        // An empty answer may or may not say that it is empty.
        if answer.body.is_empty() && method != "HEAD" {
            theirs.remove("content-length");
            ours.remove("content-length");
        }
        let text: String = answer.body.iter().map(|&b| char::from(b)).collect();
        let body_differs = expected["body"]
            .as_str()
            .is_some_and(|body| body != text && !name.starts_with("descriptor"));
        if answer.status != expected["status"] || ours != theirs || body_differs {
            wrong.push(format!(
                "{name}\n  talia    {} {ours:?} {:?}\n  upstream {} {theirs:?} {:?}",
                answer.status,
                text.chars().take(90).collect::<String>(),
                expected["status"],
                expected["body"],
            ));
        }
        replay.saved.insert(
            name.to_owned(),
            json!({ "headers": answer.headers, "status": answer.status }),
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn spans_are_taken_only_from_a_client_that_may_operate() {
    let server = Server::start(None).await;
    let path = "/api/observability/v1/traces";
    for (token, status) in [(None, 401), (Some("reader"), 403), (Some("operator"), 204)] {
        let headers: Vec<(String, String)> = token
            .map(|token| ("authorization".to_owned(), format!("Bearer {token}")))
            .into_iter()
            .collect();
        let answer = server
            .send("POST", path, &headers, b"{}".to_vec(), false)
            .await;
        assert_eq!(answer.status, status, "{token:?}");
        assert_eq!(answer.headers["access-control-allow-origin"], "*");
    }
}

#[tokio::test]
async fn a_batch_of_spans_is_answered_as_upstream_answers_it() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let server = Server::start(None).await;
    let gzip = |text: &[u8]| {
        let level = flate2::Compression::new(6);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), level);
        encoder.write_all(text).expect("written");
        encoder.finish().expect("compressed")
    };
    let deflate = |text: &[u8]| {
        let level = flate2::Compression::new(6);
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), level);
        encoder.write_all(text).expect("written");
        encoder.finish().expect("compressed")
    };
    let spans = br#"{"resourceSpans":[]}"#.to_vec();
    let long = [vec![b' '; 2 * 1024 * 1024], spans.clone()].concat();
    let deep = [vec![b'['; 5000], vec![b']'; 5000]].concat();
    let cut = gzip(&spans)[..12].to_vec();
    let cases: [(&str, &str, Vec<u8>, u16); 13] = [
        ("a gzip batch", "gzip", gzip(&spans), 204),
        ("a deflate batch", "deflate", deflate(&spans), 204),
        ("two codings", "gzip, deflate", deflate(&gzip(&spans)), 204),
        ("a bomb inside", "gzip, deflate", deflate(&gzip(&long)), 413),
        ("a batch cut off", "gzip", cut, 400),
        ("nested beyond any parser's depth", "", deep, 204),
        ("nothing", "identity", Vec::new(), 204),
        ("more than one read", "", long.clone(), 204),
        ("an unknown coding", "br", spans.clone(), 415),
        ("no gzip in it", "gzip", spans.clone(), 400),
        ("no JSON in it", "", b"{".to_vec(), 400),
        ("too much once unpacked", "gzip", gzip(&long), 413),
        ("too much as sent", "", vec![b' '; 5 * 1024 * 1024], 413),
    ];
    for (name, coding, body, status) in cases {
        let headers = [
            ("authorization".to_owned(), "Bearer operator".to_owned()),
            ("content-encoding".to_owned(), coding.to_owned()),
        ];
        let answer = server
            .send(
                "POST",
                "/api/observability/v1/traces",
                &headers,
                body,
                false,
            )
            .await;
        assert_eq!(answer.status, status, "{name}");
    }
    // Who asks is asked before the body is read: this one never comes.
    let mut client = tokio::net::TcpStream::connect(server.address)
        .await
        .expect("connected");
    let head = "POST /api/observability/v1/traces HTTP/1.1\r\nHost: x\r\n\
                Content-Length: 1000\r\n\r\n";
    client.write_all(head.as_bytes()).await.expect("sent");
    let mut status = [0; 12];
    client.read_exact(&mut status).await.expect("an answer");
    assert_eq!(&status, b"HTTP/1.1 401");
    // The coding is refused before the client is asked who it is.
    for (coding, status) in [("br", 415), ("gzip", 401)] {
        let headers = [("content-encoding".to_owned(), coding.to_owned())];
        let answer = server
            .send(
                "POST",
                "/api/observability/v1/traces",
                &headers,
                spans.clone(),
                false,
            )
            .await;
        assert_eq!(answer.status, status, "{coding}");
    }
}

/// In place of talia-connect.
struct Known(Option<bool>);

impl AlwaysOn for Known {
    fn always_on(&self) -> Option<bool> {
        self.0
    }
}

impl Feature for Known {
    fn name(&self) -> &'static str {
        "known"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn AlwaysOn>(Arc::new(Self(self.0)));
    }
}

#[tokio::test]
async fn the_descriptor_says_whether_the_machine_stays_on_once_that_is_known() {
    for known in [None, Some(false), Some(true)] {
        let server = Server::start_with(None, &[&Known(known)]).await;
        let answer = server.get("/.well-known/t3/environment").await;
        let descriptor: Value = serde_json::from_slice(&answer.body).expect("JSON");
        let said = descriptor.get("alwaysOn");
        assert_eq!(said, known.map(Value::Bool).as_ref());
    }
}

/// By the listener alone: what a request says of it changes nothing.
#[tokio::test]
async fn the_descriptor_says_where_only_the_account_gets_in() {
    let server = Server::start(None).await;
    for is_home in [false, true] {
        let mut request = Request::new(Body::empty());
        let asks = "/.well-known/t3/environment?accountOnly=true&viaHome=true";
        *request.uri_mut() = asks.parse().expect("an address");
        if is_home {
            request.extensions_mut().insert(talia_app::ViaHome);
        }
        let web = server.app.fallback.clone().expect("the web fallback");
        let answer = Handler::call(web, request, ()).await.into_body();
        let answer = axum::body::to_bytes(answer, usize::MAX).await;
        let told: Value = serde_json::from_slice(&answer.expect("a body")).expect("JSON");
        assert_eq!(
            told.get("accountOnly"),
            is_home.then_some(&Value::Bool(true))
        );
    }
}

#[tokio::test]
async fn the_descriptor_names_this_server() {
    let server = Server::start(None).await;
    let answer = server.get("/.well-known/t3/environment").await;
    let descriptor: Value = serde_json::from_slice(&answer.body).expect("JSON");
    let id = std::fs::read_to_string(server.state_dir.join("environment-id")).expect("kept");
    assert_eq!(
        String::from_utf8_lossy(&answer.body),
        format!(
            concat!(
                r#"{{"environmentId":"{}","label":"test-host","#,
                r#""platform":{{"os":"linux","arch":"x64","machine":"server"}},"#,
                r#""serverVersion":"0.1.17","orchestrationProtocolVersion":2,"#,
                r#""databaseMigration":{},"#,
                r#""capabilities":{{"repositoryIdentity":true,"attachmentUploads":true,"#,
                r#""fileAttachments":{{"maxUploadBytes":52428800}},"wsAckWindow":4,"#,
                // talia's own: upstream reads a kind it does not know as absent.
                r#""serverInstallation":{{"kind":"talia"}}}}}}"#
            ),
            id.trim(),
            talia_store::HEAD
        )
    );
    assert_eq!(descriptor["environmentId"], id.trim());
}

#[test]
fn variables_say_what_the_machine_is() {
    let mut host = facts();
    host.label_override = Some("  Demo box ".to_owned());
    host.machine_override = Some("mac-mini".to_owned());
    assert_eq!(host.label("cwd"), "Demo box");
    assert_eq!(host.machine(), Some("mac-mini"));
    // A blank name and a kind upstream does not know say nothing.
    host.label_override = Some("  ".to_owned());
    host.machine_override = Some("toaster".to_owned());
    assert_eq!(host.label("cwd"), "test-host");
    assert_eq!(host.machine(), Some("server"));
}

#[tokio::test]
async fn a_large_file_is_taken_over_a_direct_route_only() {
    let server = Server::start(None).await;
    let size: usize = 50 * 1024 * 1024 + 1;
    let input = json!({
        "type": "file",
        "name": "a.bin",
        "mimeType": "application/x-a",
        "sizeBytes": size,
    });
    let issued = call(&server, "attachments.createUploadUrl", input).await;
    let url = issued["value"]["relativeUrl"].as_str().expect("a URL");
    let body = vec![7; size];
    // A tunnel has a body limit of its own.
    let tunnel = [("cf-ray".to_owned(), "1".to_owned())];
    let refused = server.send("POST", url, &tunnel, body.clone(), false).await;
    assert_eq!(refused.status, 413);
    assert_eq!(refused.body, b"This connection accepts files up to 50 MB.");
    let taken = server.send("POST", url, &[], body, false).await;
    assert_eq!(taken.status, 204);
    let id = issued["value"]["attachmentId"].as_str().expect("an id");
    let stored = std::fs::read_dir(server.state_dir.join("attachments"))
        .expect("the folder")
        .map(|entry| entry.expect("an entry"))
        .find(|entry| entry.file_name().to_string_lossy().starts_with(id))
        .expect("the file");
    assert_eq!(stored.metadata().expect("its size").len(), size as u64);

    // A command names such a file with the old cap and its real size beside it.
    let attachment = json!({
        "type": "file", "id": id, "name": "a.bin", "mimeType": "application/x-a",
        "sizeBytes": size - 1, "fullSizeBytes": size,
    });
    let random = Arc::new(SeededRandom::from_text("claim"));
    let uuids = Uuids::new(random, Arc::new(server.clock.clone()));
    let folder = server.state_dir.join("attachments");
    let claimed = talia_web::claims::claim(&folder, "thread:t", &[attachment], &uuids).await;
    assert_eq!(claimed.expect("claimed").paths.len(), 1);
}

#[tokio::test]
async fn an_upload_url_expires() {
    let server = Server::start(None).await;
    let input = json!({ "name": "a.png", "mimeType": "image/png", "sizeBytes": 1 });
    let issued = call(&server, "attachments.createUploadUrl", input).await;
    let url = issued["value"]["relativeUrl"].as_str().expect("a URL");
    server.clock.set_millis(crate::support::NOW + 600_000).await;
    let answer = server.send("POST", url, &[], vec![1], false).await;
    assert_eq!(answer.status, 404);
}

#[tokio::test]
async fn old_pending_uploads_are_swept() {
    let server = Server::start(None).await;
    let directory = server.state_dir.join("attachments");
    std::fs::create_dir_all(&directory).expect("a folder");
    let pending = directory.join("pending-00000000-0000-4000-8000-000000000001.png");
    let claimed = directory.join("thread-00000000-0000-4000-8000-000000000001.png");
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
    for path in [&pending, &claimed] {
        let file = std::fs::File::create(path).expect("a file");
        file.set_modified(old).expect("dated");
    }
    let input = json!({ "name": "a.png", "mimeType": "image/png", "sizeBytes": 1 });
    call(&server, "attachments.createUploadUrl", input).await;
    assert!(!pending.exists());
    assert!(claimed.exists());
}

#[tokio::test]
async fn the_mcp_endpoint_answers_no_browser() {
    use axum::body::Body;
    use axum::handler::Handler as _;
    use axum::http::Request;

    let route = axum::routing::any(async || "x".repeat(4096))
        .layer(axum::middleware::from_fn(talia_web::around_routes));
    let ask = async |method: &str, path: &str| {
        let request = Request::builder().method(method).uri(path);
        let request = request.header("accept-encoding", "gzip");
        let request = request.body(Body::empty()).unwrap();
        let response = route.clone().call(request, ()).await;
        let has = |name| response.headers().contains_key(name);
        (
            response.status().as_u16(),
            has("access-control-allow-origin"),
            has("content-encoding"),
        )
    };
    assert_eq!(ask("POST", "/other").await, (200, true, true));
    assert_eq!(ask("OPTIONS", "/other").await, (204, true, false));
    assert_eq!(ask("POST", "/mcp").await, (200, false, true));
    assert_eq!(ask("OPTIONS", "/mcp").await, (200, false, true));
}

#[tokio::test]
async fn an_uploaded_document_has_its_text_beside_it() {
    let server = Server::start(None).await;
    let bytes = include_bytes!("../fixtures/documents/hello.docx").to_vec();
    let input = json!({
        "type": "file",
        "name": "hello.docx",
        "mimeType": "application/octet-stream",
        "sizeBytes": bytes.len(),
    });
    let issued = call(&server, "attachments.createUploadUrl", input).await;
    let url = issued["value"]["relativeUrl"].as_str().expect("a URL");
    let id = issued["value"]["attachmentId"].as_str().expect("an id");
    let answer = server.send("POST", url, &[], bytes, false).await;
    assert_eq!(answer.status, 204);
    let sidecar = server
        .state_dir
        .join("attachments")
        .join(format!("{id}.docx-v33.txt"));
    let text = std::fs::read_to_string(sidecar).expect("the text is there when the upload ends");
    assert_eq!(text, "Hello from a document");
}

/// While strangers hold all their connections, nobody they are opens a file,
/// and an address that was signed says nothing about who has it.
#[tokio::test]
async fn a_stranger_too_many_gets_no_file() {
    let site = tempfile::tempdir().expect("a folder");
    std::fs::write(site.path().join("index.html"), "the app").expect("a page");
    let server = Server::start(Some(site.path().to_owned())).await;
    let id = "thread-00000000-0000-4000-8000-000000000001";
    let attachments = server.state_dir.join("attachments");
    std::fs::create_dir_all(&attachments).expect("a folder");
    std::fs::write(attachments.join(format!("{id}.png")), "pixels").expect("a file");
    let resource = json!({ "resource": { "_tag": "attachment", "attachmentId": id } });
    let issued = call(&server, "assets.createUrl", resource).await;
    let signed = issued["value"]["relativeUrl"].as_str().expect("a URL");

    let ask = async |path: &str, asked: &BodyDeadline| {
        let mut request = Request::new(Body::empty());
        *request.uri_mut() = path.parse().expect("an address");
        request.extensions_mut().insert(asked.clone());
        let web = server.app.fallback.clone().expect("the web fallback");
        Handler::call(web, request, ()).await.status().as_u16()
    };
    for path in ["/", "/.well-known/t3/environment", signed] {
        let asked = BodyDeadline::default();
        assert_eq!(ask(path, &asked).await, 200, "{path}");
        assert!(!asked.vouched());
        assert_eq!(asked.pauses_allowed(), path == signed);

        let asked = BodyDeadline::default();
        asked.crowd();
        assert_eq!(ask(path, &asked).await, 503, "{path}");
        asked.vouch();
        assert_eq!(ask(path, &asked).await, 200, "{path}");
    }

    // A page that is held in memory with its script has to be read.
    let input = json!({ "type": "file", "name": "a.html", "mimeType": "text/html",
        "sizeBytes": 6 });
    let issued = call(&server, "attachments.createUploadUrl", input).await;
    let upload = issued["value"]["relativeUrl"].as_str().expect("a URL");
    let sent = server.send("POST", upload, &[], b"a page".to_vec(), false);
    assert_eq!(sent.await.status, 204);
    let resource = json!({ "resource": { "_tag": "attachment", "disposition": "inline",
        "attachmentId": issued["value"]["attachmentId"] } });
    let issued = call(&server, "assets.createUrl", resource).await;
    let page = issued["value"]["relativeUrl"].as_str().expect("a URL");
    for (query, pauses) in [("", true), ("?t3-fullscreen", false)] {
        let asked = BodyDeadline::default();
        assert_eq!(ask(&format!("{page}{query}"), &asked).await, 200);
        assert_eq!(asked.pauses_allowed(), pauses, "{query}");
    }
}
