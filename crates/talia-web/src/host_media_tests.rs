//! Against what upstream's route answered for the same answers of the host
//! (`tests/upstream/host_media.mjs`).

use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use axum::http::{HeaderName, HeaderValue};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_kernel::Cause;
use talia_prims::ManualClock;

use super::*;

const RECORDED: &str = include_str!("../tests/upstream/expected/host-media.json");
const START: i64 = 1_800_000_000_000;

/// A host that answers as one recorded case says.
struct Recorded {
    case: Value,
    clock: ManualClock,
    asked: Mutex<Option<HostMediaRequest>>,
}

fn pairs(value: &Value) -> impl Iterator<Item = (String, String)> {
    let fields = value.as_object().into_iter().flatten();
    fields.map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
}

#[async_trait]
impl HostMedia for Recorded {
    fn claim(&self, _url: &str) -> Option<HostMediaUrl> {
        let media = &self.case["media"];
        Some(HostMediaUrl {
            fetch_url: media["fetchUrl"].as_str()?.to_owned(),
            file_name: media["fileName"].as_str()?.to_owned(),
            immutable: media["immutable"] == true,
        })
    }

    async fn fetch(&self, request: HostMediaRequest) -> Result<Option<HostMediaAnswer>, Cause> {
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = Some(request);
        let took = self.case["takes"].as_i64().unwrap_or(0);
        self.clock.set_millis(START + took).await;
        let host = &self.case["host"];
        if host.is_null() {
            return Ok(None);
        }
        Ok(Some(HostMediaAnswer {
            status: u16::try_from(host["status"].as_u64().unwrap_or(0)).unwrap_or(0),
            headers: pairs(&host["headers"]).collect(),
            body: futures_util::stream::empty().boxed(),
        }))
    }
}

#[tokio::test]
async fn answers_as_upstream_does() {
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recording");
    let cases = recorded.as_array().expect("cases");
    assert!(cases.len() >= 23);
    for case in cases {
        let name = case["name"].as_str().unwrap_or_default();
        let clock = ManualClock::at(START);
        let host = Recorded {
            case: case.clone(),
            clock: clock.clone(),
            asked: Mutex::default(),
        };
        let mut request = HeaderMap::new();
        for (header, value) in pairs(&case["request"]) {
            request.insert(
                HeaderName::try_from(header).expect("a header"),
                HeaderValue::try_from(value).expect("a value"),
            );
        }
        let wanted = Wanted {
            url: case["url"].as_str().unwrap_or_default().to_owned(),
            cwd: "/repo".to_owned(),
            repository: Some("acme/app".to_owned()),
            expires_at: START + case["lasts"].as_i64().unwrap_or(0),
        };

        let answer = respond(Some(&host), wanted, &request, &clock).await;

        assert_eq!(json!(answer.status.as_u16()), case["status"], "{name}");
        let headers: BTreeMap<&str, &str> = answer
            .headers
            .iter()
            .filter_map(|(header, value)| Some((header.as_str(), value.to_str().ok()?)))
            .collect();
        assert_eq!(json!(headers), case["headers"], "{name}");
        assert_eq!(
            matches!(answer.body, Body::Stream(_)),
            case["body"] == true,
            "{name}"
        );
        let asked = host
            .asked
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        let forwarded = asked.map(|asked| asked.headers.into_iter().collect::<BTreeMap<_, _>>());
        assert_eq!(json!(forwarded), case["forwarded"], "{name}");
    }
}

#[tokio::test]
async fn a_server_without_the_host_has_nothing_there() {
    let wanted = Wanted {
        url: "https://github.com/user-attachments/assets/a".to_owned(),
        cwd: "/repo".to_owned(),
        repository: None,
        expires_at: START,
    };
    let answer = respond(None, wanted, &HeaderMap::new(), &ManualClock::at(START)).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
}
