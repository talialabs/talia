use std::fs;
use std::time::Duration;

use serde_json::json;
use talia_issues::{Reason, TrackerError};
use talia_reports::SENT_PER_DAY;

use crate::support::Server;

const ENDED: &str = "The program ended at once.";

#[tokio::test]
async fn what_was_shown_is_sent_and_once() {
    let server = Server::new();
    server.keep("one", ENDED);
    let shown = server.shown("one").await;
    assert_eq!(server.count(), 0);
    let sent = server.sender.send(shown.clone()).await;
    assert_eq!(
        sent,
        json!({ "sent": true, "issue": "https://github.example/1" })
    );
    {
        let got = server.github.got.lock().unwrap();
        assert_eq!(got[0].title, "server: The program ended at once");
        assert_eq!((&got[0].title, &got[0].body), (&shown.title, &shown.body));
    }
    let listed = server.listed("one").await;
    assert_eq!(listed["issue"], "https://github.example/1");
    let again = server.sender.send(shown).await;
    assert_eq!(again["why"], "This report is on GitHub already.");
    assert_eq!(server.count(), 1);
}

/// Two windows, or a press that was too quick: only one of them is sent.
#[tokio::test]
async fn two_presses_at_once_send_it_once() {
    let server = Server::new();
    server.keep("one", ENDED);
    let shown = server.shown("one").await;
    let (first, second) =
        tokio::join!(server.sender.send(shown.clone()), server.sender.send(shown));
    assert_ne!(first["sent"], second["sent"], "{first} {second}");
    assert_eq!(server.count(), 1);
}

#[tokio::test]
async fn another_text_than_the_reports_is_not_sent() {
    let server = Server::new();
    server.keep("one", ENDED);
    let shown = server.shown("one").await;
    for (title, body) in [
        (format!("{}!", shown.title), shown.body.clone()),
        (shown.title.clone(), format!("{} More.", shown.body)),
    ] {
        let mut other = shown.clone();
        (other.title, other.body) = (title, body);
        let refused = server.sender.send(other).await;
        assert_eq!(refused["sent"], false);
        assert!(refused["why"].as_str().unwrap().contains("another one now"));
    }
    // The file was changed after it was shown.
    let file = server.folder.path().join("one.json");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("ended at once", "ended too late")).unwrap();
    let refused = server.sender.send(shown).await;
    assert!(refused["why"].as_str().unwrap().contains("another one now"));
    assert_eq!(server.count(), 0);
    // Nothing of this counts as sent.
    assert_eq!(server.press("one").await["sent"], true);
}

/// The report was kept by the command, which does not know the names.
#[tokio::test]
async fn a_name_known_when_it_is_shown_or_sent_holds_it_back() {
    let server = Server::new();
    server.keep("one", "The project rocket launchpad was gone.");
    let listed = server.listed("one").await;
    assert!(listed["why"].as_str().unwrap().contains("private"));
    assert_eq!(listed.get("title"), None);
    assert_eq!(listed.get("body"), None);

    // Named so between the look and the press.
    server.keep("two", "The picture of the window was gone.");
    let shown = server.shown("two").await;
    *server.names.0.lock().unwrap() = Some(vec!["Window".to_owned()]);
    let refused = server.sender.send(shown).await;
    assert!(refused["why"].as_str().unwrap().contains("private"));
    assert_eq!(server.count(), 0);
}

#[tokio::test]
async fn without_all_names_nothing_is_shown_or_sent() {
    let server = Server::new();
    server.keep("one", ENDED);
    let shown = server.shown("one").await;
    *server.names.0.lock().unwrap() = None;
    assert!(server.sender.list().await.is_err());
    assert_eq!(server.sender.send(shown).await["sent"], false);
    assert_eq!(server.count(), 0);
}

/// The names come from linked machines too, and one that is off takes seconds.
#[tokio::test]
async fn an_empty_list_shows_without_waiting_for_the_names() {
    let server = Server::new();
    // Whoever asks for them now gets an error.
    *server.names.0.lock().unwrap() = None;
    let list = server.sender.list().await.unwrap();
    assert_eq!(list["reports"], json!([]));
    assert_eq!(list["left"], SENT_PER_DAY);
}

#[tokio::test]
async fn a_day_has_a_limit() {
    let server = Server::new();
    for number in 0..=SENT_PER_DAY {
        let id = format!("n{number}");
        server.keep(&id, ENDED);
        let sent = server.press(&id).await["sent"].clone();
        assert_eq!(sent, json!(number < SENT_PER_DAY), "{number}");
    }
    assert_eq!(server.count(), SENT_PER_DAY);
    assert_eq!(server.sender.list().await.unwrap()["left"], 0);
    let day = Duration::from_secs(24 * 60 * 60 + 1);
    server.clock.advance(day).await;
    assert_eq!(server.sender.list().await.unwrap()["left"], SENT_PER_DAY);
    let id = format!("n{SENT_PER_DAY}");
    assert_eq!(server.press(&id).await["sent"], true);
}

#[tokio::test]
async fn a_refusal_may_be_tried_again_and_an_unclear_end_may_not() {
    let server = Server::new();
    server.keep("one", ENDED);
    *server.github.fails.lock().unwrap() = Some(TrackerError {
        reason: Reason::Unauthenticated,
        detail: "GitHub authentication is unavailable. Sign in and retry.".to_owned(),
        retry_at: None,
    });
    let refused = server.press("one").await;
    let page = refused["page"].as_str().unwrap();
    assert!(page.starts_with("https://github.com/talialabs/talia/issues/new?title="));
    assert_eq!(server.sender.list().await.unwrap()["left"], SENT_PER_DAY);

    *server.github.fails.lock().unwrap() = Some(TrackerError::failed("The connection ended."));
    let unclear = server.press("one").await;
    assert!(unclear["why"].as_str().unwrap().contains("not sent again"));
    let listed = server.listed("one").await;
    assert!(listed["sentAt"].is_string() && listed.get("issue").is_none());
    let again = server.press("one").await;
    assert!(again["why"].as_str().unwrap().contains("Look there first"));
    assert_eq!(server.count(), 0);
}
