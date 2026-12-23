//! What the title prompt says of the links in a message, against upstream's
//! `resolveThreadTitleLinks` (`tests/upstream/title-links.mjs`).

use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{LinkSubject, LinkSubjects};
use talia_launch::title::links;

/// Reads what `case` holds, by the recording script's own rule of what can be
/// read.
struct Recorded<'a> {
    case: &'a Value,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl LinkSubjects for Recorded<'_> {
    fn reads(&self, url: &str) -> bool {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push(url.to_owned());
        let credentials = url.contains('@');
        let named = ["/pull/", "/issues/", "/change/"];
        !credentials && named.iter().any(|part| url.contains(part))
    }

    async fn subject(&self, cwd: &str, url: &str) -> Option<LinkSubject> {
        assert_eq!(cwd, "/tmp/project");
        let subject = &self.case["subjects"][url];
        if subject == "never" {
            std::future::pending::<()>().await;
        }
        Some(LinkSubject {
            title: subject["title"].as_str()?.to_owned(),
            body: subject["body"].as_str().map(str::to_owned),
        })
    }
}

#[tokio::test(start_paused = true)]
async fn linked_items_are_read_into_the_prompt_as_upstream_does() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../title-links.json")).unwrap();
    for case in &cases {
        let recorded = Recorded {
            case,
            asked: Mutex::default(),
        };
        let message = case["message"].as_str().unwrap();
        let linked = links::resolve(&recorded, "/tmp/project", message).await;
        let asked = recorded.asked.into_inner().unwrap();
        assert_eq!(json!(asked), case["asked"], "{message}");
        assert_eq!(json!(linked), case["linked"], "{message}");
    }
}
