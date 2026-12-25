//! The issue of the app's report box: a person's text, filed once.

use serde_json::json;
use talia_issues::{Reason, TrackerError};
use talia_report_sender::Shown;

use crate::support::Server;

const BODY: &str = include_str!("../../../../autofix/testdata/report-box.md");

fn shown(body: &str) -> Shown {
    Shown {
        id: "one".to_owned(),
        title: "The send button stays grey ".to_owned(),
        body: body.to_owned(),
    }
}

#[tokio::test]
async fn exactly_what_was_shown_is_filed_and_once() {
    let server = Server::new();
    let checked = server.sender.check(shown(BODY)).await;
    assert_eq!(
        (&checked["private"], &checked["sent"]),
        (&json!([]), &json!(false))
    );
    assert_eq!(server.count(), 0);
    let (first, second) = tokio::join!(
        server.sender.send_box(shown(BODY)),
        server.sender.send_box(shown(BODY))
    );
    assert_ne!(first["sent"], second["sent"], "{first} {second}");
    let checked = server.sender.check(shown(BODY)).await;
    assert_eq!(checked["issue"], "https://github.example/1");
    let got = server.github.got.lock().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(
        (&*got[0].title, &*got[0].body),
        ("The send button stays grey", BODY)
    );
}

#[tokio::test]
async fn what_is_private_is_not_filed_whatever_the_app_shows() {
    let server = Server::new();
    let named = BODY.replace("a terminal", "the rocket-launchpad terminal");
    let checked = server.sender.check(shown(&named)).await;
    assert_eq!(checked["private"], json!(["rocket-launchpad"]));
    let sent = server.sender.send_box(shown(&named)).await;
    assert_eq!(sent["sent"], false);
    let sent = server.sender.send_box(shown("The button is grey.")).await;
    assert!(sent["why"].as_str().unwrap().contains("Kind"), "{sent}");
    // The names cannot be read: nothing goes.
    *server.names.0.lock().unwrap() = None;
    assert!(server.sender.check(shown(BODY)).await["why"].is_string());
    assert_eq!(server.sender.send_box(shown(BODY)).await["sent"], false);
    assert_eq!(server.count(), 0);
}

#[tokio::test]
async fn a_failure_is_said_and_only_a_sure_one_is_tried_again() {
    let server = Server::new();
    let fail = |reason| {
        let mut error = TrackerError::failed("No.");
        error.reason = reason;
        *server.github.fails.lock().unwrap() = Some(error);
    };
    fail(Reason::Unauthenticated);
    let sent = server.sender.send_box(shown(BODY)).await;
    assert_eq!(sent["sent"], false);
    let page = sent["page"].as_str().unwrap();
    assert!(page.starts_with("https://github.com/talialabs/talia/issues/new?title="));
    fail(Reason::Failed);
    let sent = server.sender.send_box(shown(BODY)).await;
    assert!(sent["why"].as_str().unwrap().contains("did not say"));
    let checked = server.sender.check(shown(BODY)).await;
    assert_eq!(
        (&checked["sent"], &checked["issue"]),
        (&json!(true), &json!(null))
    );
    assert_eq!(server.sender.send_box(shown(BODY)).await["sent"], false);
    assert_eq!(server.count(), 0);
}

#[tokio::test]
async fn the_agent_is_told_what_is_open_and_not_without_github() {
    let server = Server::new();
    let look = server.sender.look().await;
    assert_eq!(look["repository"], "talialabs/talia");
    assert_eq!(
        look["issues"],
        json!([{ "number": 12, "title": "The list is empty" }])
    );
    *server.github.fails.lock().unwrap() = Some(TrackerError::failed("No."));
    assert_eq!(server.sender.look().await["issues"], json!(null));
}
