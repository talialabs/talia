//! Machines that ask to join the account, against the stand-in's service.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};

use super::*;
use crate::connect::requests::NO_MATCH;
use crate::connect::{Decision, HostRequest, HostRequests};

const LIST: &str = "/v1/client/host-requests";
const MACHINES: &str = "/v1/environments";

/// Asks, and waits until `wanted` is so.
async fn listed(account: &Account, wanted: impl Fn(&HostRequests) -> bool) -> Arc<HostRequests> {
    let waiting = async {
        loop {
            account.ask_host_requests();
            let known = account.host_requests();
            if wanted(&known) {
                return known;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("it comes")
}

async fn decided(
    account: &Account,
    request: &HostRequest,
    decision: Decision,
) -> Result<(), Refusal> {
    let (told, hears) = tokio::sync::oneshot::channel();
    account.decide_then(request.clone(), decision, move |done| {
        let _ = told.send(done);
    });
    let done = tokio::time::timeout(PATIENCE, hears).await;
    done.expect("in time").expect("an answer")
}

fn said(stage: &Stage) -> Vec<(String, Value)> {
    stage.there.said.lock().expect("what was said").clone()
}

fn first(known: &HostRequests) -> HostRequest {
    known.all[0].clone()
}

#[tokio::test]
async fn a_machine_is_let_in_with_the_key_that_was_shown() {
    let stage = Stage::new().await;
    let account = stage.app().await;
    stage.there.asks("studio");
    account.ask_host_requests();
    assert_eq!(stage.times(LIST), 0, "nobody is signed in");
    stage.sign_in(&account).await;

    let known = listed(&account, |known| !known.all.is_empty()).await;
    let studio = first(&known);
    assert_eq!((studio.host.as_str(), studio.waits), ("studio", true));
    assert!(studio.code.is_some());
    let done = decided(&account, &studio, Decision::Approve).await;
    assert_eq!(done, Ok(()));
    let path = format!("{LIST}/{}/approve", studio.id);
    let key = stage.there.waiting.lock().expect("who waits")[0]["hostKeyThumbprint"].clone();
    assert_eq!(said(&stage), [(path, json!({"hostKeyThumbprint": key}))]);
    // It is still there until it has connected, and cannot be let in twice.
    listed(&account, |known| !known.all[0].waits).await;
    let again = decided(&account, &studio, Decision::Approve).await;
    let again = again.expect_err("it was answered");
    assert_eq!(
        again.to_string(),
        "This machine request was already handled."
    );
}

#[tokio::test]
async fn nothing_but_what_was_shown_is_let_in() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.there.asks("studio");
    let known = listed(&account, |known| !known.all.is_empty()).await;
    let studio = first(&known);

    // The service puts another key behind the request that is on the screen.
    let other = Sha256::digest("another");
    let set = |name: &str, value: Value| {
        stage.there.waiting.lock().expect("who waits")[0][name] = value;
    };
    set("hostKeyThumbprint", json!(URL_SAFE_NO_PAD.encode(other)));
    let refused = decided(&account, &studio, Decision::Approve).await;
    let refused = refused.expect_err("another key");
    let words = "This machine's key changed. Refresh and compare the code again.";
    assert_eq!(refused.to_string(), words);
    // It has no code then: the key it comes with is not the one that would be let in.
    let known = listed(&account, |known| known.all[0].code.is_none()).await;
    let before = said(&stage).len();
    let refused = decided(&account, &first(&known), Decision::Approve).await;
    assert_eq!(refused.expect_err("no code").to_string(), NO_MATCH);
    assert_eq!(said(&stage).len(), before, "nothing was sent");
    let done = decided(&account, &first(&known), Decision::Reject).await;
    assert_eq!(done, Ok(()));
    assert!(account.host_requests().all.is_empty());
}

#[tokio::test]
async fn a_list_from_before_an_answer_is_not_taken() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.there.asks("studio");
    let known = listed(&account, |known| !known.all.is_empty()).await;
    let held = Arc::new(tokio::sync::Semaphore::new(0));
    let hold = |on: bool| {
        let mut all = stage.there.held.lock().expect("what waits");
        all.remove(LIST);
        if on {
            all.insert(LIST.to_owned(), Arc::clone(&held));
        }
    };
    let before = stage.times(LIST);
    let old = { stage.there.waiting.lock().expect("who waits") }.clone();
    let instead = json!({ "requests": old });
    { stage.there.instead.lock().expect("instead") }.insert(LIST.to_owned(), (200, instead));
    hold(true);
    account.ask_host_requests();
    while stage.times(LIST) == before {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    hold(false);
    let done = decided(&account, &first(&known), Decision::Reject).await;
    assert_eq!(done, Ok(()));
    stage.there.instead.lock().expect("instead").clear();
    held.add_permits(1);
    while stage.times(LIST) < before + 2 {
        assert!(account.host_requests().all.is_empty());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(account.host_requests().all.is_empty());
}

#[tokio::test]
async fn the_accounts_machines_are_asked_for_once_one_that_asked_is_gone() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let studio = stage.there.asks("studio");
    listed(&account, |known| !known.all.is_empty()).await;
    assert_eq!(stage.times(MACHINES), 0);
    // It has connected. The account does not list it yet.
    stage.there.waiting.lock().expect("who waits").clear();
    listed(&account, |known| known.all.is_empty()).await;
    asked(&account).await;
    let before = stage.times(MACHINES);
    assert!(before > 0);
    account.ask_host_requests();
    heard(&stage, before).await;
    // Nor after two minutes: somebody has withdrawn it.
    stage.there.later(121);
    let before = stage.times(LIST);
    account.ask_host_requests();
    while stage.times(LIST) == before {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    asked(&account).await;

    // One that was turned away here is not looked for.
    { stage.there.waiting.lock().expect("who waits") }.push(studio);
    let known = listed(&account, |known| !known.all.is_empty()).await;
    asked(&account).await;
    let before = stage.times(MACHINES);
    let done = decided(&account, &first(&known), Decision::Reject).await;
    assert_eq!(done, Ok(()));
    let asked_before = stage.times(LIST);
    account.ask_host_requests();
    while stage.times(LIST) <= asked_before {
        account.ask_host_requests();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(stage.times(MACHINES), before);
}

/// Waits until the account's machines were asked for more than `before` times.
async fn heard(stage: &Stage, before: usize) {
    let waiting = async {
        while stage.times(MACHINES) <= before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("it is asked");
}

#[tokio::test]
async fn who_asks_is_forgotten_with_the_sign_in() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.there.asks("studio");
    let known = listed(&account, |known| !known.all.is_empty()).await;
    { stage.there.instead.lock().expect("instead") }.insert(LIST.to_owned(), (500, json!({})));
    let failed = listed(&account, |known| known.problem.is_some()).await;
    assert_eq!(failed.all, known.all, "they are those of before");

    account.sign_out();
    assert_eq!(*account.host_requests(), HostRequests::default());
    let refused = decided(&account, &first(&known), Decision::Approve).await;
    assert_eq!(refused.expect_err("nobody").kind(), Kind::SignedOut);
    assert!(said(&stage).is_empty());
    for secret in stage.there.given.lock().expect("given").iter() {
        assert!(!format!("{failed:?}").contains(secret));
    }
}
