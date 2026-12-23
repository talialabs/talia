//! GitHub's stream of changes to one pull request
//! (`gitHubPullRequestEvents.ts`). Event streams are a preview of GitHub's, so
//! only the app's sign-in, itself opt-in, follows them; everyone else's news
//! comes with the sweep.

use std::time::Duration;

use http_body_util::BodyExt;
use hyper::Method;
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use talia_prims::timeout;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{Context, GitHub, GitHubError, RestRequest, Source, normalize_host};
use crate::list::lock;

/// Readers fetch the pull request on every event, so a check suite's conclusion
/// goes unused.
const EVENT_TYPES: [&str; 5] = [
    "com.github.pull_request.review.submitted.v1",
    "com.github.pull_request.head.changed.v1",
    "com.github.pull_request.state.changed.v1",
    "com.github.pull_request.merge_conflict.v1",
    "com.github.pull_request.check_suite.status.changed.v1",
];
/// GitHub sends a keep-alive at least every 15 seconds while a stream is idle.
const SILENCE_LIMIT: Duration = Duration::from_secs(45);
/// A connection open this long was healthy, however it ended.
const HEALTHY_AFTER_MS: i64 = 2 * 60_000;
/// GitHub enables event streams per account, so a refusal holds for a while.
const REFUSED_PAUSE_MS: i64 = 60 * 60_000;
/// Another watch ending may free a slot under the account's limit.
const LIMIT_PAUSE_MS: i64 = 10 * 60_000;
const MAX_FAILURES: u32 = 6;
const MAX_BACKOFF_MS: u64 = 60_000;
/// No event is as long; a stream that sends more without ending a line is
/// reconnected.
const MAX_EVENT_BYTES: usize = 1 << 20;

/// How a connection ended.
enum Ending {
    Reconnect,
    /// The subscription expired or lost access.
    Renew,
    /// The app's token was refused where the user's own may still read.
    Personal,
    Stop,
}

struct Subscription {
    id: String,
    events: url::Url,
}

struct Target<'a> {
    host: String,
    repository: &'a str,
    number: u64,
}

impl GitHub {
    /// Follows one pull request's changes: tells `changed` when a connection
    /// opens, so a reader catches up on what it missed, then once per change
    /// GitHub reports. Ends quietly when GitHub refuses the subscription, or
    /// when `stop` is cancelled; the subscription is deleted either way.
    pub async fn follow_pull_request(
        &self,
        host: &str,
        repository: &str,
        number: u64,
        changed: mpsc::Sender<()>,
        stop: CancellationToken,
    ) {
        let target = Target {
            host: normalize_host(host),
            repository,
            number,
        };
        if target.host != "github.com"
            || !matches!(self.app_credential(&target.host).await, Ok(Some(_)))
        {
            return;
        }
        while !stop.is_cancelled() {
            let Some(subscription) = self.subscribe(&target).await else {
                return;
            };
            let renew = tokio::select! {
                () = stop.cancelled() => false,
                renew = self.stream(&target, &subscription.events, &changed) => renew,
            };
            self.unsubscribe(&target, &subscription.id).await;
            if !renew {
                return;
            }
            tokio::select! {
                () = stop.cancelled() => return,
                () = self.backoff(0) => {}
            }
        }
    }

    async fn subscribe(&self, target: &Target<'_>) -> Option<Subscription> {
        let Target {
            host,
            repository,
            number,
        } = target;
        let resource = format!("https://{host}/{repository}/pull/{number}");
        let account = self.credential_scope(host, repository).await;
        let host_key = format!("{host}\n{account}");
        let resource_key = format!("{resource}\n{account}");
        let now = self.clock().now_millis();
        {
            let paused = lock(&self.0.paused_feeds);
            let held = |key: &str| paused.get(key).is_some_and(|until| *until > now);
            if held(&host_key) || held(&resource_key) {
                return None;
            }
        }
        let request = RestRequest::new(Method::POST, "event-subscriptions")
            .body(json!({ "resource_url": resource, "event_types": EVENT_TYPES }));
        let context = Context::new(host, "subscribePullRequestEvents").repository(repository);
        let response = match self.rest(&context, request).await {
            Ok(response) => response,
            Err(error) => {
                let pause = match error {
                    GitHubError::NotFound { .. } => Some((resource_key, REFUSED_PAUSE_MS)),
                    GitHubError::Response { status: 403, .. } => Some((host_key, REFUSED_PAUSE_MS)),
                    GitHubError::Response { status: 422, .. } => Some((host_key, LIMIT_PAUSE_MS)),
                    _ => None,
                };
                if let Some((key, held)) = pause {
                    lock(&self.0.paused_feeds).insert(key, now + held);
                }
                return None;
            }
        };
        let answer = response.json()?;
        let id = match &answer["id"] {
            Value::String(id) => id.clone(),
            Value::Number(id) => id.to_string(),
            _ => return None,
        };
        let events = url::Url::parse(answer["events_url"].as_str()?).ok()?;
        // The stream request carries the token, so its address must stay on
        // GitHub's API.
        let api = url::Url::parse(&(self.0.endpoints)(host).rest).ok()?;
        (events.origin() == api.origin()).then_some(Subscription { id, events })
    }

    /// Deletes the subscription, as the account that made it: another's is
    /// refused, and the slot would leak.
    async fn unsubscribe(&self, target: &Target<'_>, id: &str) {
        let id = url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>();
        let request = RestRequest::new(Method::DELETE, format!("event-subscriptions/{id}"));
        let context = Context::new(&target.host, "unsubscribePullRequestEvents")
            .repository(target.repository);
        let _ = self.rest(&context, request).await;
    }

    /// Follows one subscription; true when it needs replacing.
    async fn stream(
        &self,
        target: &Target<'_>,
        events: &url::Url,
        changed: &mpsc::Sender<()>,
    ) -> bool {
        let mut personal = false;
        let mut failures = 0;
        loop {
            let opened = self.clock().now_millis();
            let mut changes = 0_u32;
            let ending = self
                .connection(target, events, personal, || {
                    changes += 1;
                    // One already waiting to be read covers this one.
                    let _ = changed.try_send(());
                })
                .await;
            // The first change is the opening; an event or a long life proves
            // that it worked.
            let healthy = changes > 1 || self.clock().now_millis() - opened >= HEALTHY_AFTER_MS;
            match ending {
                Ending::Stop => return false,
                Ending::Renew => return true,
                Ending::Personal if personal => return false,
                Ending::Personal => personal = true,
                Ending::Reconnect => {
                    failures = if healthy { 0 } else { failures + 1 };
                    if failures > MAX_FAILURES {
                        return false;
                    }
                    self.backoff(failures).await;
                }
            }
        }
    }

    /// One connection: `event` when it opens and for each event of the stream.
    async fn connection(
        &self,
        target: &Target<'_>,
        events: &url::Url,
        personal: bool,
        mut event: impl FnMut(),
    ) -> Ending {
        let held = match personal {
            true => {
                self.own_credential(&target.host, Some(target.repository))
                    .await
            }
            false => self.credential(&target.host, Some(target.repository)).await,
        };
        let Ok(held) = held else {
            return Ending::Reconnect;
        };
        let Ok(authorization) = HeaderValue::from_str(&format!("Bearer {}", held.token())) else {
            return Ending::Reconnect;
        };
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("accept", "text/event-stream"),
            ("x-github-api-version", "2022-11-28"),
            ("user-agent", "talia"),
        ] {
            headers.insert(
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        headers.insert(HeaderName::from_static("authorization"), authorization);
        let Ok(response) = self.0.http.open(events, headers).await else {
            return Ending::Reconnect;
        };
        match response.status().as_u16() {
            200 => {}
            403 | 404 if held.source == Source::App => return Ending::Personal,
            403 | 404 => return Ending::Stop,
            _ => return Ending::Reconnect,
        }
        event();
        let mut body = response.into_body();
        let mut frames = Frames::default();
        loop {
            let next = timeout(self.clock().as_ref(), SILENCE_LIMIT, body.frame()).await;
            // Silent, closed or broken: a close without GitHub's own end is
            // reconnected like one with it.
            let Some(Some(Ok(frame))) = next else {
                return Ending::Reconnect;
            };
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            for (name, data) in frames.take(&chunk) {
                if name != "github.stream.end" {
                    event();
                    continue;
                }
                let end: Value = serde_json::from_str(&data).unwrap_or_default();
                return match end["outcome"] == "subscription_ended" {
                    true => Ending::Renew,
                    false => Ending::Reconnect,
                };
            }
            if frames.held() > MAX_EVENT_BYTES {
                return Ending::Reconnect;
            }
        }
    }

    /// Longer after each failure, and not all at once.
    async fn backoff(&self, failures: u32) {
        let jitter = f64::from(self.clock().monotonic().subsec_nanos() % 1000) / 1000.0;
        let full = MAX_BACKOFF_MS.min(1000 << failures.min(16));
        let millis = full as f64 * (0.5 + jitter / 2.0);
        self.clock()
            .sleep(Duration::from_millis(millis as u64))
            .await;
    }
}

/// Server-sent events, out of the pieces they arrive in.
#[derive(Default)]
struct Frames {
    line: Vec<u8>,
    name: String,
    data: String,
}

impl Frames {
    fn held(&self) -> usize {
        self.line.len() + self.data.len()
    }

    /// The events `chunk` completes, each with its name and data.
    fn take(&mut self, chunk: &[u8]) -> Vec<(String, String)> {
        let mut events = Vec::new();
        for &byte in chunk {
            if byte != b'\n' {
                self.line.push(byte);
                continue;
            }
            let line = String::from_utf8_lossy(&self.line);
            let line = line.strip_suffix('\r').unwrap_or(&line);
            if line.is_empty() {
                // An event without data is none.
                let name = std::mem::take(&mut self.name);
                let data = std::mem::take(&mut self.data);
                if let Some(data) = data.strip_suffix('\n') {
                    events.push((name, data.to_owned()));
                }
            } else {
                let (field, value) = line.split_once(':').unwrap_or((line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "event" => value.clone_into(&mut self.name),
                    "data" => {
                        self.data.push_str(value);
                        self.data.push('\n');
                    }
                    // A comment keeps the line open; the rest is unused.
                    _ => {}
                }
            }
            self.line.clear();
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::Frames;

    #[test]
    fn events_come_whole_out_of_any_pieces() {
        let stream = b": keep-alive\r\n\r\nevent: a\r\ndata: 1\r\ndata:2\r\n\r\nevent: none\r\n\r\ndata: x\n\n";
        let expected = [("a", "1\n2"), ("", "x")].map(|(n, d)| (n.to_owned(), d.to_owned()));
        for size in [1, 3, stream.len()] {
            let mut frames = Frames::default();
            let events: Vec<_> = stream.chunks(size).flat_map(|c| frames.take(c)).collect();
            assert_eq!(events, expected, "{size}");
        }
    }
}
