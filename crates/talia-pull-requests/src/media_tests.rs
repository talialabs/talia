//! Against the requests upstream's own fetch made
//! (`tests/upstream/media.mjs`): where it went, which of them carried the token,
//! and what came back.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt as _;
use hyper::header::{AUTHORIZATION, HeaderMap};
use serde_json::{Value, json};
use talia_kernel::{Cause, HostMediaAnswer, HostMediaRequest, cause};
use talia_prims::ManualClock;
use url::Url;

use super::{Account, Fetcher, Hop, Login, media_url};

const RECORDED: &str = include_str!("../tests/upstream/expected/media.json");
const START: i64 = 1_800_000_000_000;

/// The hosts and the login of one case, and what was asked of them.
#[derive(Default)]
struct World {
    token: Option<String>,
    step: Mutex<Value>,
    requests: Mutex<Vec<Value>>,
    logins: Mutex<Vec<Value>>,
    renders: Mutex<Vec<Value>>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

#[async_trait]
impl Hop for World {
    async fn get(&self, url: &Url, headers: HeaderMap) -> Result<HostMediaAnswer, Cause> {
        let authorization = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        let others: BTreeMap<&str, &str> = headers
            .iter()
            .filter(|(name, _)| **name != AUTHORIZATION)
            .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)))
            .collect();
        locked(&self.requests).push(json!({
            "url": url.as_str(),
            "authorization": authorization,
            "headers": others,
        }));
        let answer = locked(&self.step)["hosts"][url.as_str()].clone();
        if answer.is_null() {
            return Err(cause(format!("nobody answers {url}")));
        }
        let headers = answer["headers"].as_object().into_iter().flatten();
        Ok(HostMediaAnswer {
            status: u16::try_from(answer["status"].as_u64().unwrap_or(0)).unwrap_or(0),
            headers: headers
                .map(|(name, value)| (name.clone(), text(value)))
                .collect(),
            body: futures_util::stream::iter([Ok(b"x".to_vec())]).boxed(),
        })
    }
}

#[async_trait]
impl Account for World {
    async fn login(&self, repository: Option<&str>) -> Option<Login> {
        locked(&self.logins).push(json!(repository));
        self.token.as_ref().map(|token| Login {
            token: token.clone(),
            fingerprint: format!("github.com:{token}"),
        })
    }

    async fn render(&self, markdown: &str, repository: &str) -> Option<String> {
        locked(&self.renders).push(json!({ "text": markdown, "repository": repository }));
        locked(&self.step)["rendered"].as_str().map(str::to_owned)
    }
}

#[tokio::test]
async fn asks_github_as_upstream_does() {
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recording");
    let cases = recorded["cases"].as_array().expect("cases");
    assert!(cases.len() >= 20);
    let mut now = START;
    let clock = ManualClock::at(now);
    for case in cases {
        let name = text(&case["name"]);
        let world = Arc::new(World {
            token: case["token"].as_str().map(str::to_owned),
            ..World::default()
        });
        let fetcher = Fetcher::new(world.clone(), world.clone(), Arc::new(clock.clone()));
        for step in case["steps"].as_array().expect("steps") {
            now += step["after"].as_i64().unwrap_or(0);
            clock.set_millis(now).await;
            locked(&world.step).clone_from(step);
            let headers = step["headers"].as_object().into_iter().flatten();
            let request = HostMediaRequest {
                url: text(&step["url"]),
                headers: headers
                    .map(|(name, value)| (name.clone(), text(value)))
                    .collect(),
                repository: step["repository"].as_str().map(str::to_owned),
                cwd: String::new(),
            };
            let answer = fetcher.fetch(&request).await.expect(&name);
            let status = answer.map(|answer| answer.status);
            assert_eq!(json!(status), step["status"], "{name}");
            for (seen, expected) in [
                (&world.requests, "requests"),
                (&world.logins, "logins"),
                (&world.renders, "renders"),
            ] {
                let seen = std::mem::take(&mut *locked(seen));
                assert_eq!(json!(seen), step[expected], "{name}: {expected}");
            }
        }
    }
}

#[test]
fn takes_the_addresses_upstream_takes() {
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recording");
    for case in recorded["claimed"].as_array().expect("addresses") {
        let address = text(&case["address"]);
        let ours = media_url(&address).map(|media| {
            json!({
                "fetchUrl": media.fetch_url,
                "fileName": media.file_name,
                "immutable": media.immutable,
            })
        });
        let mut upstream = case["media"].clone();
        if let Some(upstream) = upstream.as_object_mut() {
            // The kind of an upload is not known before it is fetched, and
            // nothing on the server asks for it.
            upstream.remove("kind");
            upstream
                .entry("immutable")
                .or_insert_with(|| Value::Bool(false));
        }
        assert_eq!(json!(ours), upstream, "{address}");
    }
}
