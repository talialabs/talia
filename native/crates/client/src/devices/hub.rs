//! What the tools ask the server's device hub over plain HTTP (the web app's `deviceHubApi.ts`,
//! held against it by `tests/upstream/device_hub.mjs`): the app in front and the log of what was
//! done on an iOS simulator, and the frames of the elements on a screen.
//!
//! Streams and polls are told as [`Seen::Said`] and end when they are given up, like a watched
//! screen.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::BodyExt as _;
use hyper::body::Bytes;
use hyper::{Method, Request};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::sleep;

use super::{Platform, Target, component};
use crate::browser::stream::Seen;
use crate::http::HttpError;
use crate::keys::Keys;

/// How long after a stream has ended it is asked for again, as a browser does.
const AGAIN: Duration = Duration::from_secs(3);
/// Between two looks at the elements.
const LOOK: Duration = Duration::from_secs(2);
const PATIENCE: Duration = Duration::from_secs(20);
/// Between two tries of a read, and how long a change may take (`deviceHubAtoms.ts`).
const RETRY: Duration = Duration::from_secs(3);
const CHANGE: Duration = Duration::from_secs(12);
const LARGEST: usize = 8 * 1024 * 1024;
const MOST_ELEMENTS: usize = 500;
/// The entries of the log that are kept.
pub const LOG_LIMIT: usize = 100;

/// What is followed, by its path below the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Follow {
    /// A stream of events (`text/event-stream`), each one JSON.
    Events(String),
    /// Asked again and again.
    Poll(String),
    /// Asked until it is answered, and told once.
    Read(String),
    /// A JSON body sent once; told is the answer, or `{"error": …}`.
    Post(String, String),
}

pub(super) fn path(platform: Platform, rest: &str, query: &str, target: &Target) -> String {
    let vendor = match platform {
        Platform::Ios => "serve-sim",
        Platform::Android => "serve-emu",
    };
    let host = component(&target.host);
    format!("/api/device-hub/vendor/{vendor}{rest}?{query}hostId={host}")
}

/// The app in front, of an iOS simulator.
#[must_use]
pub fn front(target: &Target) -> Follow {
    let query = format!("device={}&", component(&target.device));
    Follow::Events(path(Platform::Ios, "/appstate", &query, target))
}

/// The log of an iOS simulator.
#[must_use]
pub fn log(target: &Target) -> Follow {
    let query = format!("device={}&limit={LOG_LIMIT}&", component(&target.device));
    Follow::Events(path(Platform::Ios, "/api/event-log/events", &query, target))
}

/// The elements on the screen.
#[must_use]
pub fn elements_of(target: &Target, platform: Platform) -> Follow {
    let device = component(&target.device);
    Follow::Poll(match platform {
        Platform::Ios => path(platform, &format!("/helper/{device}/ax"), "", target),
        Platform::Android => {
            let query = format!("device={device}&");
            path(platform, "/api/accessibility", &query, target)
        }
    })
}

/// A frame on the screen, from 0 to 1 both ways.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub id: String,
    pub label: String,
    pub role: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn number_or(value: &Value, fallback: f64) -> f64 {
    value.as_f64().unwrap_or(fallback)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// The elements in an answer of the hub; none in one that is something else.
#[must_use]
pub fn elements(platform: Platform, payload: &Value) -> Vec<Element> {
    match platform {
        Platform::Ios => ios_elements(payload),
        Platform::Android => android_elements(payload),
    }
}

fn ios_elements(payload: &Value) -> Vec<Element> {
    let Some(roots) = payload.as_array() else {
        return Vec::new();
    };
    let first = roots.first().map_or(&Value::Null, |root| &root["frame"]);
    let wide = number_or(&first["width"], 1.0).max(1.0);
    let high = number_or(&first["height"], 1.0).max(1.0);
    let mut found = Vec::new();
    // Depth first, in order, without recursing as deep as the hub likes.
    let mut open: Vec<(&Value, String)> = (roots.iter().enumerate().rev())
        .map(|(index, root)| (root, index.to_string()))
        .collect();
    while let Some((node, at)) = open.pop() {
        if found.len() >= MOST_ELEMENTS {
            break;
        }
        let Some(frame) = node["frame"].as_object() else {
            continue;
        };
        let get = |key: &str| frame.get(key).map_or(0.0, |value| number_or(value, 0.0));
        let (width, height) = (get("width"), get("height"));
        let covers = (width - wide).abs() < 0.5 && (height - high).abs() < 0.5;
        if !covers && width > 0.0 && height > 0.0 {
            found.push(Element {
                id: node["AXUniqueId"]
                    .as_str()
                    .map_or_else(|| at.clone(), str::to_owned),
                label: text(&node["AXLabel"]),
                role: text(&node["type"]),
                x: get("x") / wide,
                y: get("y") / high,
                width: width / wide,
                height: height / high,
            });
        }
        let children = node["children"].as_array().into_iter().flatten();
        let children: Vec<_> = (children.enumerate())
            .map(|(index, child)| (child, format!("{at}.{index}")))
            .collect();
        open.extend(children.into_iter().rev());
    }
    found
}

fn android_elements(payload: &Value) -> Vec<Element> {
    let nodes = payload["nodes"].as_array().into_iter().flatten();
    let nodes: Vec<&Value> = nodes.filter(|node| node["bounds"].is_object()).collect();
    let root = nodes.first().map_or(&Value::Null, |node| &node["bounds"]);
    let wide = number_or(&root["right"], 1.0).max(1.0);
    let high = number_or(&root["bottom"], 1.0).max(1.0);
    (nodes.into_iter().skip(1))
        .filter_map(|node| {
            let bounds = &node["bounds"];
            let left = number_or(&bounds["left"], 0.0);
            let top = number_or(&bounds["top"], 0.0);
            let width = (number_or(&bounds["right"], left) - left) / wide;
            let height = (number_or(&bounds["bottom"], top) - top) / high;
            let mut label = text(&node["text"]);
            if label.is_empty() {
                label = text(&node["contentDescription"]);
            }
            let nearly_all = width >= 0.95 && height >= 0.9;
            if nearly_all || (label.is_empty() && node["clickable"] != true) {
                return None;
            }
            let class = text(&node["className"]);
            Some(Element {
                id: match &node["id"] {
                    Value::Null => String::new(),
                    Value::String(id) => id.clone(),
                    other => other.to_string(),
                },
                label,
                role: class.rsplit('.').next().unwrap_or_default().to_owned(),
                x: left / wide,
                y: top / high,
                width,
                height,
            })
        })
        .collect()
}

/// What an event of [`front`] says: none when it says nothing of the app.
#[must_use]
pub fn front_app(event: &Value) -> Option<Option<String>> {
    match event.get("bundleId")? {
        Value::Null => Some(None),
        Value::String(id) => Some((!id.is_empty()).then(|| id.clone())),
        _ => None,
    }
}

/// One line of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub timestamp: String,
    pub summary: String,
}

impl Entry {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            id: value["id"].as_i64()?,
            timestamp: text(&value["timestamp"]),
            summary: (value["summary"].as_str())
                .or_else(|| value["msg"].as_str())
                .unwrap_or_default()
                .to_owned(),
        })
    }
}

/// Puts what an event of [`log`] says into the log: a batch replaces it, one entry adds to it.
pub fn append(log: &mut Vec<Entry>, event: &Value) {
    if let Some(batch) = event["events"].as_array() {
        *log = batch.iter().filter_map(Entry::read).collect();
    } else if let Some(entry) = Entry::read(&event["event"]) {
        log.push(entry);
    } else {
        return;
    }
    let over = log.len().saturating_sub(LOG_LIMIT);
    log.drain(..over);
}

/// The `data` of the events in a `text/event-stream`, as they become whole.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: String,
}

impl Events {
    fn push(&mut self, part: &[u8], mut said: impl FnMut(Value)) {
        for &byte in part {
            if byte != b'\n' {
                if self.line.len() < LARGEST {
                    self.line.push(byte);
                }
                continue;
            }
            let line = String::from_utf8_lossy(&self.line);
            let line = line.strip_suffix('\r').unwrap_or(&line);
            if line.is_empty() {
                if let Ok(value) = serde_json::from_str(&self.data) {
                    said(value);
                }
                self.data.clear();
            } else if let Some(data) = line.strip_prefix("data:")
                && self.data.len() < LARGEST
            {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
            }
            self.line.clear();
        }
    }
}

async fn get(keys: &Keys, path: &str) -> Option<hyper::Response<hyper::body::Incoming>> {
    let request = Request::builder().method(Method::GET).uri(path);
    let answer = keys.request(request, Bytes::new(), true).await.ok()?;
    answer.status().is_success().then_some(answer)
}

/// What a sent body brought, as `foldRequest` words it.
async fn post(keys: &Keys, path: &str, body: &str) -> Value {
    let request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header("content-type", "application/json");
    let body = Bytes::from(body.to_owned());
    let (status, answer) = match keys.transfer(CHANGE, request, body, true).await {
        Ok(answered) => answered,
        Err(error @ (HttpError::NotSent(_) | HttpError::Unreachable(..) | HttpError::Proxy(_))) => {
            return json!({"error": error.to_string()});
        }
        // It may have been done.
        Err(_) => return json!({"error": "No answer came; it may have been done."}),
    };
    let value: Option<Value> = serde_json::from_slice(&answer).ok();
    if status.is_success() {
        return value.unwrap_or(Value::Null);
    }
    let said = value.and_then(|value| value["error"].as_str().map(str::to_owned));
    let said = said.unwrap_or_else(|| format!("Fold command failed ({}).", status.as_u16()));
    json!({"error": said})
}

/// Runs until the sender of `inbox` is dropped.
pub(crate) async fn run(
    keys: Keys,
    follow: Follow,
    mut inbox: mpsc::UnboundedReceiver<String>,
    tell: Arc<dyn Fn(Seen) + Send + Sync>,
) {
    let looks = || async {
        loop {
            match &follow {
                Follow::Events(path) => {
                    if let Some(answer) = get(&keys, path).await {
                        let mut body = answer.into_body();
                        let mut events = Events::default();
                        while let Some(Ok(frame)) = body.frame().await {
                            if let Ok(part) = frame.into_data() {
                                events.push(&part, |value| tell(Seen::Said(value)));
                            }
                        }
                    }
                    sleep(AGAIN).await;
                }
                Follow::Poll(path) => {
                    let answer = async {
                        let body = get(&keys, path).await?.into_body();
                        let body = http_body_util::Limited::new(body, LARGEST);
                        let bytes = body.collect().await.ok()?.to_bytes();
                        serde_json::from_slice(&bytes).ok()
                    };
                    // A look that fails leaves what the last one saw.
                    if let Ok(Some(value)) = tokio::time::timeout(PATIENCE, answer).await {
                        tell(Seen::Said(value));
                    }
                    sleep(LOOK).await;
                }
                Follow::Read(path) => {
                    let answer = async {
                        let body = get(&keys, path).await?.into_body();
                        let body = http_body_util::Limited::new(body, LARGEST);
                        let bytes = body.collect().await.ok()?.to_bytes();
                        serde_json::from_slice(&bytes).ok()
                    };
                    if let Ok(Some(value)) = tokio::time::timeout(PATIENCE, answer).await {
                        tell(Seen::Said(value));
                        return std::future::pending().await;
                    }
                    sleep(RETRY).await;
                }
                Follow::Post(path, body) => {
                    tell(Seen::Said(post(&keys, path, body).await));
                    // Once: a new connection must not send it again.
                    return std::future::pending().await;
                }
            }
        }
    };
    let listen = keys.each_connection(looks);
    // Nothing is sent to it; the channel only ends it.
    let given_up = async { while inbox.recv().await.is_some() {} };
    tokio::select! {
        () = listen => {}
        () = given_up => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!(
            "../../tests/upstream/expected/device-hub.json"
        ))
        .expect("JSON")
    }

    fn close(ours: &[Element], theirs: &Value) {
        let theirs = theirs.as_array().expect("elements");
        assert_eq!(ours.len(), theirs.len(), "{ours:?} {theirs:?}");
        for (one, web) in ours.iter().zip(theirs) {
            assert_eq!(one.id, web["id"], "{web}");
            assert_eq!(one.label, web["label"], "{web}");
            assert_eq!(one.role, web["role"], "{web}");
            let sides = [one.x, one.y, one.width, one.height];
            for (ours, key) in sides.into_iter().zip(["x", "y", "width", "height"]) {
                let theirs = web[key].as_f64().expect("a number");
                assert!((ours - theirs).abs() < 1e-9, "{key} {web}");
            }
        }
    }

    #[test]
    fn the_frames_are_the_web_apps() {
        for case in expected()["trees"].as_array().expect("cases") {
            let platform = match case["platform"].as_str() {
                Some("ios") => Platform::Ios,
                _ => Platform::Android,
            };
            let ours = elements(platform, &case["payload"]);
            match case["elements"].as_u64() {
                Some(kept) => assert_eq!(ours.len() as u64, kept),
                None => close(&ours, &case["elements"]),
            }
        }
    }

    #[test]
    fn the_app_in_front_is_the_web_apps() {
        for case in expected()["front"].as_array().expect("cases") {
            let ours = front_app(&case["data"]);
            let theirs = match &case["app"] {
                Value::String(word) if word == "unchanged" => None,
                app => Some(app.as_str().map(str::to_owned)),
            };
            assert_eq!(ours, theirs, "{case}");
        }
    }

    #[test]
    fn the_log_is_the_web_apps() {
        let mut log = Vec::new();
        for case in expected()["events"].as_array().expect("cases") {
            append(&mut log, &case["data"]);
            let ours: Vec<Value> = (log.iter())
                .map(|one| json!([one.id, one.timestamp, one.summary]))
                .collect();
            assert_eq!(Value::Array(ours), case["log"], "{}", case["data"]);
        }
    }

    #[test]
    fn events_are_read_from_a_stream_in_any_pieces() {
        let stream = b": hello\r\ndata: {\"a\":1}\r\n\r\ndata: [1,\ndata:2]\n\ndata: not\n\n";
        for piece in [1, 3, stream.len()] {
            let mut events = Events::default();
            let mut said = Vec::new();
            for part in stream.chunks(piece) {
                events.push(part, |value| said.push(value));
            }
            assert_eq!(said, [json!({"a": 1}), json!([1, 2])]);
        }
    }

    #[test]
    fn the_paths_name_the_device_and_its_host() {
        let target = Target {
            host: "local".into(),
            device: "a b".into(),
        };
        assert_eq!(
            elements_of(&target, Platform::Ios),
            Follow::Poll("/api/device-hub/vendor/serve-sim/helper/a%20b/ax?hostId=local".into())
        );
        assert_eq!(
            front(&target),
            Follow::Events(
                "/api/device-hub/vendor/serve-sim/appstate?device=a%20b&hostId=local".into()
            )
        );
    }
}
