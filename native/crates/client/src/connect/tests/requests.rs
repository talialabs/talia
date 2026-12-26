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
    stage.there.asks("studio");
    listed(&account, |known| !known.all.is_empty()).await;
    assert_eq!(stage.times(MACHINES), 0);
    // It has connected. The account does not list it yet.
    stage.there.waiting.lock().expect("who waits").clear();
    looked_for(&stage, &account, 0).await;
    let before = stage.times(MACHINES);
    looked_for(&stage, &account, before).await;
    // Nor after two minutes: somebody has withdrawn it.
    stage.there.later(121);
    let ended = async {
        loop {
            let before = stage.times(MACHINES);
            lists(&stage, &account).await;
            asked(&account).await;
            if stage.times(MACHINES) == before {
                return;
            }
        }
    };
    tokio::time::timeout(PATIENCE, ended).await.expect("an end");
}

/// The service has turned the machine away and says so in a list before the app has the answer.
#[tokio::test]
async fn one_that_is_turned_away_is_looked_for_only_when_that_failed() {
    for (status, is_looked_for) in [(200, false), (500, true)] {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        let mut studio = stage.there.asks("studio");
        let known = listed(&account, |known| !known.all.is_empty()).await;
        let path = format!("{LIST}/{}/reject", known.all[0].id);
        studio["status"] = json!("rejected");
        { stage.there.instead.lock().expect("instead") }.insert(path.clone(), (status, studio));
        let held = Arc::new(tokio::sync::Semaphore::new(0));
        { stage.there.held.lock().expect("what waits") }.insert(path.clone(), Arc::clone(&held));

        let request = first(&known);
        let answer = decided(&account, &request, Decision::Reject);
        let meanwhile = async {
            while stage.times(&path) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            stage.there.waiting.lock().expect("who waits").clear();
            lists(&stage, &account).await;
            held.add_permits(1);
        };
        let (answer, ()) = tokio::join!(answer, meanwhile);
        assert_eq!(answer.is_err(), is_looked_for, "{answer:?}");
        if is_looked_for {
            // Somebody else may have let it in.
            looked_for(&stage, &account, 0).await;
        } else {
            lists(&stage, &account).await;
            asked(&account).await;
            assert_eq!(stage.times(MACHINES), 0);
        }
        assert!(account.host_requests().all.is_empty());
    }
}

/// Asks who asks until a list that was asked for from now on has been taken in.
async fn lists(stage: &Stage, account: &Account) {
    // The next one is only asked for when the one before it is done.
    let wanted = stage.times(LIST) + 2;
    let waiting = async {
        while stage.times(LIST) < wanted {
            account.ask_host_requests();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("it is asked");
}

/// Asks who asks until the account's machines were asked for more than `before` times.
async fn looked_for(stage: &Stage, account: &Account, before: usize) {
    let waiting = async {
        while stage.times(MACHINES) <= before {
            account.ask_host_requests();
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
