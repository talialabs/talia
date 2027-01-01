//! The thread routes against what upstream's own answer for the same rows
//! (`upstream/make-http-fixtures.mjs`): status, headers and body, with
//! talia's own sign-in over upstream's sessions.

use std::io::Read as _;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::handler::Handler as _;
use axum::http::{HeaderMap, header};
use axum::middleware::from_fn;
use axum::routing::{MethodRouter, any_service};
use serde_json::{Value, json};
use talia_app::{Feature, Registry, ServerOptions, assemble};
use talia_auth::AuthFeature;
use talia_kernel::{
    CommandCommit, CommandReceipt, Committed, Env, EventSink, EventStream, LogRuns,
    RejectedCommand, SinkError, Subscription, Write, Written,
};
use talia_model::{CommandId, ThreadId};
use talia_prims::{ManualClock, SystemRandom, Uuids};
use talia_store::Store;
use talia_thread_stream::ThreadStreamFeature;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use crate::support::{difference, open};

/// The headers the recordings keep.
const KEPT: [&str; 7] = [
    "content-type",
    "content-encoding",
    "cache-control",
    "etag",
    "vary",
    "access-control-allow-origin",
    "access-control-expose-headers",
];

/// The routes read; nothing is written or followed.
struct NoEvents;

#[async_trait]
impl EventSink for NoEvents {
    async fn commit_command(&self, _: CommandCommit) -> Result<Committed, SinkError> {
        unreachable!()
    }

    async fn commit_rejected(&self, _: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        unreachable!()
    }

    async fn write(&self, _: Write) -> Result<Written, SinkError> {
        unreachable!()
    }

    async fn receipt(&self, _: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        unreachable!()
    }

    async fn latest_sequence(&self, _: Option<&ThreadId>) -> Result<i64, SinkError> {
        unreachable!()
    }

    fn subscribe(&self, _: Subscription) -> EventStream {
        unreachable!()
    }
}

/// What the routes and sign-in are given.
struct Surroundings {
    store: Store,
    env: Env,
    options: ServerOptions,
    runs: Option<Arc<LogRuns>>,
}

impl Feature for Surroundings {
    fn name(&self) -> &'static str {
        "surroundings"
    }

    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.store.clone()));
        app.provides(Arc::new(self.env.clone()));
        app.provides(Arc::new(self.options.clone()));
        app.provides::<dyn EventSink>(Arc::new(NoEvents));
        if let Some(runs) = &self.runs {
            app.provides(Arc::clone(runs));
        }
    }
}

/// The letter whose long runs the recordings write as `~Z<length>~`.
const RUN: char = 'Z';

fn expanded(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("~Z") {
        out.push_str(before);
        let digits = after.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(0);
        match after[..digits].parse() {
            Ok(length) if after[digits..].starts_with('~') => {
                out.extend(std::iter::repeat_n(RUN, length));
                rest = &after[digits + 1..];
            }
            _ => {
                out.push_str("~Z");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn condensed(text: &str) -> String {
    let mut out = String::new();
    let mut run = 0;
    let flush = |out: &mut String, run: usize| {
        if run >= 100 {
            out.push_str(&format!("~Z{run}~"));
        } else {
            out.extend(std::iter::repeat_n(RUN, run));
        }
    };
    for ch in text.chars() {
        if ch == RUN {
            run += 1;
            continue;
        }
        flush(&mut out, run);
        run = 0;
        out.push(ch);
    }
    flush(&mut out, run);
    out
}

fn expand_all(value: &mut Value) {
    match value {
        Value::String(text) if text.contains("~Z") => *text = expanded(text),
        Value::Array(items) => items.iter_mut().for_each(expand_all),
        Value::Object(object) => object.values_mut().for_each(expand_all),
        _ => {}
    }
}

/// A server over a recording's rows, signing key and time of day.
pub(crate) async fn server(recording: &Value) -> anyhow::Result<(TempDir, MethodRouter)> {
    server_with(recording, None).await
}

async fn server_with(
    recording: &Value,
    runs: Option<Arc<LogRuns>>,
) -> anyhow::Result<(TempDir, MethodRouter)> {
    let directory = tempfile::tempdir()?;
    let state = directory.path().join("userdata");
    std::fs::create_dir_all(state.join("secrets"))?;
    let text = |key: &str| recording[key].as_str().unwrap_or_default();
    std::fs::write(
        state.join("secrets/server-signing-key.bin"),
        text("signingKey"),
    )?;
    std::fs::write(state.join("environment-id"), text("environmentId"))?;
    let clock = Arc::new(ManualClock::at(
        recording["now"].as_i64().unwrap_or_default(),
    ));
    let mut rows = recording["rows"].clone();
    expand_all(&mut rows);
    let surroundings = Surroundings {
        store: open(&state, &rows).await?,
        env: Env {
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone())),
            clock,
        },
        options: ServerOptions {
            host: None,
            port: 3773,
            base_dir: directory.path().to_owned(),
            state_dir: state,
            cwd: directory.path().to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
        runs,
    };
    let app = assemble(&[&AuthFeature::default(), &ThreadStreamFeature, &surroundings])
        .map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
    for (_, _, hook) in &app.start {
        hook(CancellationToken::new())
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    }
    let mut router = Router::new();
    for route in &app.http {
        router = router.route(&route.path, route.handler.clone());
    }
    // What `talia-server` puts around every route.
    let router = router.layer(from_fn(talia_web::around_routes));
    Ok((directory, any_service(router)))
}

pub(crate) fn request(recorded: &Value) -> anyhow::Result<Request> {
    let mut request = Request::builder()
        .method(recorded["method"].as_str().unwrap_or("GET"))
        .uri(recorded["path"].as_str().unwrap_or_default());
    for (name, value) in recorded["headers"].as_object().into_iter().flatten() {
        request = request.header(name, value.as_str().unwrap_or_default());
    }
    Ok(request.body(Body::empty())?)
}

fn decompressed(headers: &HeaderMap, body: &[u8]) -> anyhow::Result<String> {
    let encoding = headers
        .get(header::CONTENT_ENCODING)
        .map(|value| value.to_str())
        .transpose()?;
    let mut plain = Vec::new();
    match encoding {
        None => plain.extend_from_slice(body),
        Some("gzip") => {
            flate2::read::GzDecoder::new(body).read_to_end(&mut plain)?;
        }
        Some("deflate") => {
            flate2::read::ZlibDecoder::new(body).read_to_end(&mut plain)?;
        }
        Some("br") => {
            brotli::Decompressor::new(body, 4096).read_to_end(&mut plain)?;
        }
        Some("zstd") => plain = zstd::stream::decode_all(body)?,
        Some(other) => anyhow::bail!("unknown encoding {other}"),
    }
    Ok(String::from_utf8(plain)?)
}

/// The body with its trace id blanked, as the recordings have it.
fn without_trace(body: String) -> String {
    let marker = "\"traceId\":\"";
    let Some(start) = body.find(marker).map(|at| at + marker.len()) else {
        return body;
    };
    let Some(end) = body[start..].find('"').map(|at| at + start) else {
        return body;
    };
    if end - start != 32 && &body[start..end] != "unavailable" {
        return body;
    }
    format!("{}<trace>{}", &body[..start], &body[end..])
}

/// The answer in the recordings' shape.
pub(crate) async fn answer(
    router: MethodRouter,
    request: Request,
) -> anyhow::Result<(Value, String)> {
    let response = router.call(request, ()).await;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    let body = without_trace(decompressed(&headers, &body)?);
    let mut kept = serde_json::Map::new();
    for name in KEPT {
        if let Some(value) = headers.get(name) {
            kept.insert(name.to_owned(), value.to_str()?.into());
        }
    }
    let mut answer = json!({ "status": status, "headers": kept });
    // With a length, or without one: the server then sends chunks.
    let framing = if headers.contains_key(header::CONTENT_LENGTH) {
        "length"
    } else {
        "chunked"
    };
    answer["framing"] = framing.into();
    Ok((answer, body))
}

/// Where the two bodies first differ.
fn body_difference(expected: &str, actual: &str) -> Option<String> {
    if expected == actual {
        return None;
    }
    let parsed = (
        talia_json::from_str::<Value>(expected),
        talia_json::from_str::<Value>(actual),
    );
    if let (Ok(expected), Ok(actual)) = &parsed
        && let Some(found) = difference(expected, actual, "body")
    {
        return Some(found);
    }
    let at = expected
        .bytes()
        .zip(actual.bytes())
        .take_while(|(left, right)| left == right)
        .count();
    let part = |text: &str| {
        let from = text.floor_char_boundary(at.saturating_sub(60));
        text[from..].chars().take(160).collect::<String>()
    };
    Some(format!(
        "body at byte {at}: {:?} ({} bytes), expected {:?} ({} bytes)",
        part(actual),
        actual.len(),
        part(expected),
        expected.len()
    ))
}

async fn check(name: &str, recording: &str) -> anyhow::Result<()> {
    let recording: Value = talia_json::from_str(recording)?;
    let (_directory, router) = server(&recording).await?;
    let mut failures = Vec::new();
    for recorded in recording["requests"].as_array().into_iter().flatten() {
        let mut expected = recorded["response"].clone();
        let number = expected["body"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok());
        let expected_body = number
            .and_then(|number| recording["bodies"][number].as_str())
            .unwrap_or_default();
        if let Some(fields) = expected.as_object_mut() {
            fields.shift_remove("body");
        }
        let request = request(&recorded["request"])?;
        let (actual, body) = answer(router.clone(), request).await?;
        let body = condensed(&body);
        let case = format!("{name}: {}", recorded["name"].as_str().unwrap_or_default());
        if actual != expected {
            failures.push(format!("{case}: {actual}, expected {expected}"));
        } else if let Some(found) = body_difference(expected_body, &body) {
            failures.push(format!("{case}: {found}"));
        }
    }
    anyhow::ensure!(
        failures.is_empty(),
        "{} of the answers differ\n{}",
        failures.len(),
        failures.join("\n")
    );
    Ok(())
}

macro_rules! recordings {
    ($($test:ident: $file:literal),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $test() -> anyhow::Result<()> {
                check($file, include_str!(concat!("../http/", $file, ".json"))).await
            }
        )*
    };
}

pub(crate) fn packed(file: &[u8]) -> anyhow::Result<String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(file).read_to_string(&mut text)?;
    Ok(text)
}

/// The recordings of folded work, which are packed.
macro_rules! packed_recordings {
    ($($test:ident: $file:literal),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $test() -> anyhow::Result<()> {
                if !talia_timeline::FOLDING {
                    return Ok(());
                }
                let file = include_bytes!(concat!("../http/", $file, ".json.gz"));
                check($file, &packed(file)?).await
            }
        )*
    };
}

packed_recordings!(
    folded_mixed: "folded-mixed",
    folded_replies: "folded-replies",
    folded_blocked: "folded-blocked",
    folded_attempts: "folded-attempts",
    folded_helpers: "folded-helpers",
    folded_live: "folded-live",
    folded_agents: "folded-agents",
    folded_many: "folded-many",
    folded_family: "folded-family",
    folded_family_later: "folded-family-later",
    folded_changing: "folded-changing",
    folded_changing_later: "folded-changing-later",
    folded_changing_undone: "folded-changing-undone",
    folded_kinds: "folded-kinds",
    folded_converted: "folded-converted",
);

recordings!(
    synthetic: "synthetic",
    history: "history",
    detached: "detached",
    transcript: "transcript",
    claude_message_steering: "claudeAgent-message_steering",
    claude_multi_turn: "claudeAgent-multi_turn",
    claude_subagent: "claudeAgent-subagent",
    claude_thread_rollback: "claudeAgent-thread_rollback",
    claude_tool_call_read_only: "claudeAgent-tool_call_read_only",
    codex_proposed_plan: "codex-proposed_plan",
    codex_subagent_v2_nested: "codex-subagent_v2_nested",
    kiro_fork_from_turn: "kiro-kiro_fork_from_turn",
);

/// A newer upstream's (7d8f43233). The tag stays that of the thread: a server that started again still
/// says that nothing changed.
#[tokio::test]
async fn a_bounded_snapshot_names_the_run_of_the_server() -> anyhow::Result<()> {
    let recording: Value = talia_json::from_str(include_str!("../http/synthetic.json"))?;
    let requests = recording["requests"].as_array().cloned();
    let mut requests = requests.unwrap_or_default().into_iter();
    let Some(recorded) = requests.find(|one| one["name"] == "many-turns bounded") else {
        anyhow::bail!("the request is missing");
    };
    let mut answers = Vec::new();
    for name in [None, Some("one"), Some("two")] {
        let runs = name.map(|name: &str| {
            let runs = LogRuns::default();
            runs.begin(Vec::new(), (name.to_owned(), 0));
            Arc::new(runs)
        });
        let (_directory, router) = server_with(&recording, runs).await?;
        answers.push(answer(router, request(&recorded["request"])?).await?);
    }
    let [(plain, body), (first, of_one), (second, of_two)] = &answers[..] else {
        anyhow::bail!("an answer is missing");
    };
    assert_eq!((plain, plain), (first, second));
    let rest = body.strip_prefix('{').unwrap_or_default();
    assert_eq!(*of_one, format!("{{\"eventLogId\":\"one\",{rest}"));
    assert_eq!(*of_two, format!("{{\"eventLogId\":\"two\",{rest}"));
    Ok(())
}
