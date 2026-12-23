//! The usage limit sources, against what upstream's server said of the same
//! made-up hub and addresses (`tests/oracle/sources.mjs`).

use std::io::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, ensure};
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use flate2::Compression;
use flate2::write::GzEncoder;
use futures_util::StreamExt as _;
use serde_json::{Map, Value, json};
use talia_app::{ConfigPart, RpcError, RpcRequest, assemble};
use talia_limit_sources::LimitSourcesFeature;
use talia_prims::{Clock, DateTimeUtc, ManualClock};
use tokio_util::sync::CancellationToken;

use crate::{Around, NOW, Probe, Settings};

const HOUR: i64 = 60 * 60 * 1000;

fn lock<T>(held: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The hub and the addresses, answering as the recording says.
#[derive(Clone, Default)]
struct Played {
    answers: Arc<Mutex<Map<String, Value>>>,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl Played {
    fn answer(&self, method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) -> Response {
        let sent: Option<Value> = serde_json::from_slice(body).ok();
        let path = uri.path_and_query().map_or("/", |path| path.as_str());
        let mut key = format!("{method} {path}");
        if let Some(sent) = &sent {
            for part in ["auth_index", "url"] {
                if let Some(part) = sent[part].as_str() {
                    key = format!("{key} {part}");
                }
            }
            let data = sent["data"].as_str();
            let data: Option<Value> = data.and_then(|data| serde_json::from_str(data).ok());
            if let Some(credit) = data.as_ref().and_then(|data| data["credit_id"].as_str()) {
                key = format!("{key} {credit}");
            }
        }
        let authorization = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        let named = ["accept", "accept-encoding", "user-agent", "content-type"].map(|name| {
            let value = headers.get(name).and_then(|value| value.to_str().ok());
            (name.to_owned(), json!(value))
        });
        lock(&self.requests).push(json!({
            "request": format!("{method} {path}"),
            "authorization": authorization,
            "body": sent,
            "headers": named.into_iter().collect::<Map<_, _>>(),
        }));
        let Some(found) = lock(&self.answers).get(&key).cloned() else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if found
            .get("auth")
            .is_some_and(|auth| auth.as_str() != authorization)
        {
            return (StatusCode::UNAUTHORIZED, "denied").into_response();
        }
        let status = found["status"].as_u64().unwrap_or(500);
        let status = u16::try_from(status).ok();
        let status = status.and_then(|status| StatusCode::from_u16(status).ok());
        let body = match found["padded"].as_u64() {
            Some(padding) => {
                let padding = usize::try_from(padding).unwrap_or(0);
                format!(r#"{{"version":1,"accounts":[]}}{}"#, " ".repeat(padding))
            }
            None => found["body"].as_str().unwrap_or_default().to_owned(),
        };
        // Compressed wherever the caller takes it, as the recording's hub does.
        let takes = headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|value| value.to_str().ok());
        let gzip = takes.is_some_and(|takes| takes.contains("gzip"));
        let mut response = if gzip {
            let mut packed = GzEncoder::new(Vec::new(), Compression::default());
            let body = packed
                .write_all(body.as_bytes())
                .and_then(|()| packed.finish());
            let coding = [(header::CONTENT_ENCODING, "gzip")];
            (
                status.unwrap_or(StatusCode::OK),
                coding,
                body.unwrap_or_default(),
            )
                .into_response()
        } else {
            (status.unwrap_or(StatusCode::OK), body).into_response()
        };
        let location = found["location"].as_str();
        if let Some(location) = location.and_then(|location| location.parse().ok()) {
            response.headers_mut().insert(header::LOCATION, location);
        }
        response
    }
}

/// Without what differs between runs.
fn blank(value: &Value, [origin, dead]: [&str; 2], now: i64) -> Value {
    match value {
        Value::String(text) => {
            let host = origin.trim_start_matches("http://");
            text.replace(origin, "{origin}")
                .replace(host, "{host}")
                .replace(dead, "{dead}")
                .into()
        }
        Value::Array(items) => items
            .iter()
            .map(|one| blank(one, [origin, dead], now))
            .collect(),
        Value::Object(object) => object
            .iter()
            .map(|(key, value)| {
                let an_hour_on = key == "resetsAt"
                    && value
                        .as_str()
                        .and_then(DateTimeUtc::parse)
                        .is_some_and(|at| (at.millis() - now - HOUR).abs() < HOUR / 4);
                let value = match key.as_str() {
                    "checkedAt" => "{time}".into(),
                    _ if an_hour_on => "{in an hour}".into(),
                    _ => blank(value, [origin, dead], now),
                };
                (key.clone(), value)
            })
            .collect::<Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

/// The requests in an order of their own, each once: accounts are read side by
/// side.
fn set_of(requests: &[Value]) -> Vec<String> {
    let mut set: Vec<String> = requests.iter().map(Value::to_string).collect();
    set.sort();
    set.dedup();
    set
}

async fn next(events: &mut (impl futures_util::Stream<Item = Value> + Unpin)) -> Result<Value> {
    let event = tokio::time::timeout(Duration::from_secs(30), events.next()).await;
    event?.context("the events ended")
}

#[tokio::test]
async fn the_usage_limit_sources_are_upstreams() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/sources.json"))?;
    let played = Played::default();
    *lock(&played.answers) = recorded["table"].as_object().context("no table")?.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let server = played.clone();
    let routes = axum::Router::new().fallback(
        move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
            let server = server.clone();
            async move { server.answer(&method, &uri, &headers, &body) }
        },
    );
    tokio::spawn(async move { axum::serve(listener, routes).await });

    // Where nothing listens: a port that was free a moment ago.
    let dead = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let dead = dead.to_string();
    let sources = recorded["sources"].to_string();
    let sources = sources
        .replace("{origin}", &origin)
        .replace("{host}", origin.trim_start_matches("http://"))
        .replace("{dead}", &dead);
    let at = [origin.as_str(), dead.as_str()];
    let settings = json!({
        "providerHealthRefreshInterval": 0,
        "usageLimitSources": serde_json::from_str::<Value>(&sources)?,
    });
    let clock = ManualClock::at(NOW);
    let around = Around {
        vault: None,
        clock: clock.clone(),
        settings: Arc::new(Settings(Mutex::new(Arc::new(serde_json::from_value(
            settings,
        )?)))),
    };
    let seen = Arc::new(Mutex::new(None));
    let probe = Probe(Arc::clone(&seen));
    let app =
        assemble(&[&around, &LimitSourcesFeature, &probe]).map_err(|error| anyhow!("{error}"))?;
    let seen = lock(&seen).take().context("not registered")?;
    let sources = Arc::clone(seen.sources.get().context("no sources")?);

    let session = RpcRequest::local("subscribeServerConfig", json!({})).session;
    let input = json!({ "usageLimitSources": true, "checkStampDeltas": true });
    let part: &Arc<dyn ConfigPart> = seen
        .parts
        .0
        .iter()
        .find(|part| part.compactor(&session, &input).is_some())
        .context("no config part")?;
    let mut events = part.events(&session, &input);
    let mut compact = part.compactor(&session, &input).context("no compactor")?;

    let stop = CancellationToken::new();
    for (_, _, hook) in &app.start {
        hook(stop.clone())
            .await
            .map_err(|error| anyhow!("{error:?}"))?;
    }
    // Nothing is known until the first read is done.
    let mut first = next(&mut events).await?;
    while first["payload"]["sources"] == json!([]) {
        first = next(&mut events).await?;
    }
    let now = clock.now_millis();
    let shown = blank(&first, at, now);
    for (ours, theirs) in shown["payload"]["sources"]
        .as_array()
        .context("no sources")?
        .iter()
        .zip(
            recorded["first"]["payload"]["sources"]
                .as_array()
                .context("none recorded")?,
        )
    {
        assert_eq!(ours, theirs, "{}", theirs["id"]);
    }
    assert_eq!(shown, recorded["first"]);
    assert_eq!(compact.event(first.clone()), first);

    let read = lock(&played.requests).clone();
    let read: Vec<Value> = read.iter().map(|one| blank(one, at, now)).collect();
    let theirs = recorded["read"].as_array().context("no requests")?;
    assert_eq!(set_of(&read), set_of(theirs));

    let drivers = sources.drivers().borrow().clone();
    assert_eq!(
        drivers.iter().map(String::as_str).collect::<Vec<_>>(),
        ["*", "claudeAgent", "codex", "cursor"]
    );

    let change = |key: &str| -> Result<()> {
        let changes = recorded[key].as_object().context("nothing changes")?;
        let mut answers = lock(&played.answers);
        for (key, answer) in changes {
            answers.insert(key.clone(), answer.clone());
        }
        Ok(())
    };
    change("steady")?;
    clock.advance(Duration::from_secs(1)).await;
    sources.refresh().await;
    let steadied = next(&mut events).await?;
    assert_eq!(compact.event(steadied.clone()), steadied);

    // A read that finds nothing new: only when it was made is news.
    clock.advance(Duration::from_secs(1)).await;
    sources.refresh().await;
    let again = next(&mut events).await?;
    let stamps = blank(&compact.event(again), at, clock.now_millis());
    assert_eq!(stamps, recorded["stamps"]);

    for case in recorded["redeemed"].as_array().context("no cases")? {
        lock(&played.requests).clear();
        let payload = case["input"].clone();
        let exit = match sources.consume_reset_credit(payload).await {
            Ok(value) => json!({ "_tag": "Success", "value": value }),
            Err(RpcError::Fail(error)) => json!({
                "_tag": "Failure",
                "cause": [{ "_tag": "Fail", "error": error }],
            }),
            Err(error) => return Err(error.into()),
        };
        let name = case["name"].as_str().context("no name")?;
        assert_eq!(exit, case["exit"], "{name}");
        let made = lock(&played.requests).clone();
        let made: Vec<Value> = made
            .into_iter()
            .filter(|one| {
                one["body"].get("data").is_some()
                    || one["request"]
                        .as_str()
                        .is_some_and(|r| r.ends_with("reset-quota"))
            })
            .collect();
        let made: Vec<Value> = made.iter().map(|one| blank(one, at, now)).collect();
        assert_eq!(json!(made), case["requests"], "{name}");
    }

    // Accounts that can no longer be read keep what was last read of them.
    change("later")?;
    clock.advance(Duration::from_secs(1)).await;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(10), events.next()).await {}
    sources.refresh().await;
    let last = next(&mut events).await?;
    let shown = blank(&last, at, clock.now_millis());
    ensure!(
        shown == recorded["last"],
        "{}",
        serde_json::to_string_pretty(&shown)?
    );
    stop.cancel();
    Ok(())
}
