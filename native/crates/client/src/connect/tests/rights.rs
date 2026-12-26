//! Switching on with a sign-in that has not the right to it: the one that a pairing link gave gets
//! it, an older one gives its place to a new one first, and what is left where a step of that fails.

use super::links::{CONFIG, LINKS, PROOF};
use super::*;
use crate::connect::anew::sign_in_anew;
use crate::connect::{LinkStep, Told};
use crate::keys::Keys;
use crate::store::{Session, Token};

const CODE: &str = "machine/api/auth/pairing-token";
const TRADE: &str = "machine/oauth/token";
const RIGHT: &str = "machine/api/talia/connect-right";
const REVOKE: &str = "machine/api/auth/clients/revoke";
/// Another way to the same machine: nothing answers there.
const OTHER: &str = "http://127.0.0.1:9";

/// A machine whose sign-in stands to the right as `right` says, with two ways that go by it, and
/// somebody signed in to the account.
async fn stage(right: &str) -> (Stage, Account) {
    let stage = Stage::new().await;
    // A new sign-in is proven by this computer's clock.
    let now = jiff::Timestamp::now().as_millisecond();
    stage.there.now.store(now, Ordering::SeqCst);
    stage.set("linkableHere", json!(false));
    stage.set("connectRight", json!(right));
    stage.store().save(&stage.session()).expect("saved");
    let other = Session {
        origin: OTHER.to_owned(),
        ..stage.session()
    };
    stage.store().add_way(&other).expect("added");
    let account = stage.signed_in().await;
    (stage, account)
}

impl Stage {
    /// The tokens of the ways as they are saved now.
    fn saved_tokens(&self) -> Vec<Token> {
        let ways = self.store().open_ways(MACHINE, &[], None).expect("saved");
        let ways = ways.into_iter();
        ways.map(|way| way.expect("a token").token).collect()
    }

    /// Nothing is changed: both ways go by the old sign-in, which is good.
    fn is_as_before(&self) {
        let old = self.session().token;
        assert_eq!(self.saved_tokens(), [old.clone(), old]);
        assert!(self.store().replaced_sign_ins(MACHINE).is_empty());
        assert!(!self.ended().contains(&"session-old".to_owned()));
        assert_eq!((self.times(PROOF), self.times(LINKS)), (0, 0));
    }

    fn ended(&self) -> Vec<String> {
        self.there.own.lock().expect("the sign-ins").ended.clone()
    }

    fn rightful(&self) -> Vec<String> {
        let own = self.there.own.lock().expect("the sign-ins");
        own.rightful.iter().cloned().collect()
    }
}

#[tokio::test]
async fn a_paired_sign_in_is_given_the_right_at_the_press() {
    let (stage, account) = stage("press").await;
    assert!(stage.rightful().is_empty(), "nothing before the press");
    let (steps, end) = stage.press(&account, true).end().await;
    assert_eq!(end, Ok(None));
    assert_eq!(
        steps[..3],
        [LinkStep::Asking, LinkStep::Allowing, LinkStep::Asking]
    );
    assert_eq!(stage.rightful(), ["session-old"]);
    assert_eq!(stage.state()["linked"], true);
    assert_eq!(stage.times(CODE), 0);
    let old = stage.session().token;
    assert_eq!(stage.saved_tokens(), [old.clone(), old]);

    // Turning it off needs no right, and asks for none.
    assert_eq!(stage.press(&account, false).end().await.1, Ok(None));
    assert_eq!(stage.times(RIGHT), 1);
}

#[tokio::test]
async fn a_machine_that_does_not_give_the_right_is_not_linked() {
    let (stage, account) = stage("press").await;
    let refusal = json!({"_tag": "EnvironmentHttpForbiddenError", "message": "Not this one."});
    stage.instead("machine/api/talia/connect-right", 403, refusal);
    let failure = stage.press(&account, true).end().await.1.expect_err("no");
    assert!(failure.words.ends_with(": Not this one."), "{failure:?}");
    stage.is_as_before();
}

#[tokio::test]
async fn an_older_sign_in_gives_its_place_to_a_new_one_and_that_links() {
    let (stage, account) = stage("signIn").await;
    let mut press = stage.press(&account, true);
    let mut steps = Vec::new();
    let mut renewed = Vec::new();
    loop {
        match press.next().await {
            Told::Step(step) => steps.push(step),
            Told::Renewed(ways) => {
                // The app is told of it once it is saved.
                assert_eq!(
                    stage.saved_tokens(),
                    [ways[0].token.clone(), ways[1].token.clone()]
                );
                renewed = ways;
            }
            Told::Done(done) => break assert_eq!(done, Ok(None)),
        }
    }
    let first = [LinkStep::Asking, LinkStep::Renewing, LinkStep::Allowing];
    assert_eq!(steps[..3], first);
    let mut ways: Vec<_> = renewed.iter().map(|way| way.origin.clone()).collect();
    ways.sort();
    let mut both = [stage.there.machine.clone(), OTHER.to_owned()];
    both.sort();
    assert_eq!(ways, both);
    assert_eq!(stage.rightful(), ["session-1"]);
    assert_eq!(stage.state()["linked"], true);
    // The one before is good until the app goes by the new one, and is not forgotten.
    assert!(stage.ended().is_empty());
    assert_eq!(stage.store().replaced_sign_ins(MACHINE), ["session-old"]);

    // The saved text opens the machine after a restart, by a token had anew, and never by itself.
    let kept = stage
        .store()
        .open(MACHINE)
        .expect("saved")
        .expect("a token");
    let shown = format!(
        "{kept:?} {:?} {press:?}",
        kept.token,
        press = Told::Renewed(renewed)
    );
    let trades = stage.times(TRADE);
    let (session, _) = crate::http::own_session(&kept).await.expect("signed in");
    assert_eq!(
        (session.as_str(), stage.times(TRADE)),
        ("session-1", trades + 1)
    );
    for secret in stage.there.given.lock().expect("given").iter() {
        assert!(!shown.contains(secret), "{shown}");
    }

    // One press is enough: the next finds it linked.
    let end = Stage::press_with(Keys::of(kept), &account, true)
        .end()
        .await
        .1;
    assert_eq!((end, stage.times(CODE)), (Ok(None), 1));
}

/// Nothing is saved yet: the old sign-in is there as it was, and no other one is.
#[tokio::test]
async fn whatever_fails_before_it_is_saved_changes_nothing() {
    let broken = || json!({"_tag": "x", "message": "It broke."});
    for (step, ended) in [
        ("own", 0),
        ("code", 0),
        ("trade", 0),
        ("bound", 0),
        ("scopes", 1),
        ("more", 1),
    ] {
        let (stage, account) = stage("signIn").await;
        match step {
            "own" => stage.instead("machine/api/auth/session", 500, broken()),
            "code" => stage.instead(CODE, 403, broken()),
            "trade" => stage.instead(TRADE, 400, broken()),
            // Good for whoever has it.
            "bound" => stage.instead(
                TRADE,
                200,
                json!({"access_token": "a.b", "token_type": "Bearer", "expires_in": 60}),
            ),
            "scopes" => {
                stage.there.own.lock().expect("the sign-ins").lacks = Some("access:write");
            }
            // It takes no more than the one before had.
            _ => stage.there.own.lock().expect("the sign-ins").more = Some("settings:write"),
        }
        let failure = stage.press(&account, true).end().await.1.expect_err(step);
        assert!(
            failure
                .words
                .starts_with("The app could not sign in to the machine anew: ")
        );
        stage.is_as_before();
        assert_eq!(stage.ended().len(), ended, "{step}: {failure:?}");
        assert!(stage.rightful().is_empty(), "{step}");

        // It can be tried again.
        stage.there.instead.lock().expect("instead").clear();
        {
            let mut own = stage.there.own.lock().expect("the sign-ins");
            (own.lacks, own.more) = (None, None);
        }
        assert_eq!(
            stage.press(&account, true).end().await.1,
            Ok(None),
            "{step}"
        );
    }
}

#[tokio::test]
async fn a_new_session_that_is_not_known_is_said_to_be_left() {
    let (stage, account) = stage("signIn").await;
    stage.there.own.lock().expect("the sign-ins").is_silent = true;
    let failure = stage
        .press(&account, true)
        .end()
        .await
        .1
        .expect_err("no id");
    assert!(failure.words.contains("Authorized clients"), "{failure:?}");
    stage.is_as_before();

    // Nor when it cannot be ended.
    stage.there.own.lock().expect("the sign-ins").is_silent = false;
    stage.there.own.lock().expect("the sign-ins").lacks = Some("access:write");
    stage.instead(REVOKE, 500, json!({}));
    let failure = stage
        .press(&account, true)
        .end()
        .await
        .1
        .expect_err("too little");
    assert!(failure.words.contains("Authorized clients"), "{failure:?}");
    stage.is_as_before();
}

#[tokio::test]
async fn one_that_cannot_be_saved_is_ended() {
    let (stage, account) = stage("signIn").await;
    // The new file cannot be written where a folder with something in it is.
    let block = stage.folder.path().join("app/sessions.json.new");
    std::fs::create_dir_all(block.join("x")).expect("a folder");
    let failure = stage
        .press(&account, true)
        .end()
        .await
        .1
        .expect_err("no file");
    assert!(failure.words.contains("could not be saved"), "{failure:?}");
    assert!(
        failure.words.ends_with("Nothing was changed."),
        "{failure:?}"
    );
    std::fs::remove_dir_all(block).expect("gone");
    stage.is_as_before();
    assert_eq!(stage.ended(), ["session-1"]);
}

#[tokio::test]
async fn only_the_sign_in_that_is_saved_is_replaced() {
    let (stage, account) = stage("signIn").await;
    let other = Session {
        token: "somebody-else's".into(),
        ..stage.session()
    };
    stage.store().save(&other).expect("saved");
    stage
        .store()
        .renew(&Session {
            origin: OTHER.to_owned(),
            ..other
        })
        .expect("saved");
    let failure = stage
        .press(&account, true)
        .end()
        .await
        .1
        .expect_err("not its own");
    assert!(failure.words.contains("changed meanwhile"), "{failure:?}");
    assert_eq!((stage.times(CODE), stage.times(TRADE)), (0, 0));
}

#[tokio::test]
async fn one_that_was_paired_anew_meanwhile_stays_and_the_new_one_is_ended() {
    let (stage, account) = stage("signIn").await;
    let gate = stage.hold(TRADE);
    let press = stage.press(&account, true);
    super::links::heard(&stage, TRADE).await;
    let by_hand = Session {
        token: "by-hand".into(),
        ..stage.session()
    };
    stage.store().save(&by_hand).expect("saved");
    stage
        .store()
        .renew(&Session {
            origin: OTHER.to_owned(),
            ..by_hand.clone()
        })
        .expect("saved");
    gate.add_permits(1);
    let failure = press.end().await.1.expect_err("not in its place");
    assert!(failure.words.contains("changed meanwhile"), "{failure:?}");
    assert_eq!(stage.saved_tokens(), [by_hand.token.clone(), by_hand.token]);
    assert_eq!(stage.ended(), ["session-1"]);
}

/// After it is saved the new one counts, whatever fails then.
#[tokio::test]
async fn whatever_fails_after_it_is_saved_leaves_the_new_sign_in() {
    for (step, links) in [(RIGHT, 0), (PROOF, 0), (LINKS, 1), (CONFIG, 1)] {
        let (stage, account) = stage("signIn").await;
        stage.instead(step, 403, json!({"_tag": "x", "message": "It broke."}));
        let failure = stage.press(&account, true).end().await.1.expect_err(step);
        assert_eq!(
            failure.words.contains("new sign-in"),
            step == RIGHT,
            "{failure:?}"
        );
        assert_eq!(stage.times(LINKS), links, "{step}");
        let new = stage.saved_tokens();
        assert!(
            new[0] == new[1] && new[0] != stage.session().token,
            "{step}"
        );
        // Both are good, and which one is over is written down.
        assert!(stage.ended().is_empty(), "{step}");
        assert_eq!(stage.store().replaced_sign_ins(MACHINE), ["session-old"]);

        // The next press goes on with it, and makes no third.
        stage.there.instead.lock().expect("instead").clear();
        let kept = stage
            .store()
            .open(MACHINE)
            .expect("saved")
            .expect("a token");
        let end = Stage::press_with(Keys::of(kept), &account, true)
            .end()
            .await
            .1;
        assert_eq!((end, stage.times(CODE)), (Ok(None), 1), "{step}");
        assert_eq!(stage.rightful(), ["session-1"]);
    }
}

#[tokio::test]
async fn where_it_may_not_be_replaced_nothing_is_asked() {
    for (right, replaces) in [("signIn", false), ("never", true), ("something new", true)] {
        let (stage, account) = stage(right).await;
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
        assert!(account.switch(stage.paired(), true, replaces, move |one| {
            let _ = tell.send(one);
        }));
        let end = loop {
            match told.recv().await.expect("an end") {
                Told::Done(done) => break done,
                Told::Step(step) => assert_eq!(step, LinkStep::Asking),
                Told::Renewed(_) => panic!("{right}"),
            }
        };
        assert!(
            end.expect_err("no right").words.contains("permission"),
            "{right}"
        );
        stage.is_as_before();
        assert_eq!((stage.times(CODE), stage.times(RIGHT)), (0, 0));
    }
}

/// A token of the new sign-in that is turned down is had anew once, and one whose session is over is
/// not a reason to try for ever.
#[tokio::test]
async fn a_bound_sign_in_ends_with_its_session() {
    let (stage, account) = stage("signIn").await;
    assert_eq!(stage.press(&account, true).end().await.1, Ok(None));
    let kept = stage
        .store()
        .open(MACHINE)
        .expect("saved")
        .expect("a token");
    let mut own = stage.there.own.lock().expect("the sign-ins");
    own.ended.push("session-1".to_owned());
    drop(own);
    let error = crate::http::own_session(&kept)
        .await
        .expect_err("it is over");
    assert!(error.to_string().contains("sign-in"), "{error}");
}

/// Another press than that on the switch may need it: no right is asked for, and what is said does
/// not name the switch.
#[tokio::test]
async fn a_sign_in_is_replaced_without_a_switch() {
    let (stage, _account) = stage("signIn").await;
    let there = stage.paired();
    let anew = async |saved: &mut Vec<Session>| {
        sign_in_anew(&stage.store(), &there, |ways| saved.extend(ways)).await
    };
    let mut saved = Vec::new();
    stage.instead(TRADE, 400, json!({"_tag": "x", "message": "It broke."}));
    let failure = anew(&mut saved).await.err().expect("no trade");
    assert!(!failure.words.contains("switch"), "{failure:?}");
    assert!(saved.is_empty());
    stage.is_as_before();

    stage.there.instead.lock().expect("instead").clear();
    let keys = anew(&mut saved).await.ok().expect("a sign-in");
    assert_eq!(saved.len(), 2);
    let (session, _) = crate::http::session_of(&keys).await.expect("signed in");
    assert_eq!(session, "session-1");
    assert_eq!(stage.store().replaced_sign_ins(MACHINE), ["session-old"]);
    assert!(stage.rightful().is_empty());
    assert_eq!((stage.times(RIGHT), stage.times(LINKS)), (0, 0));

    // That one is replaced: these keys are not what is saved any more.
    let failure = anew(&mut saved).await.err().expect("not saved");
    assert!(failure.words.contains("changed meanwhile"), "{failure:?}");
    assert!(!failure.words.contains("switch"), "{failure:?}");
    assert_eq!(stage.times(CODE), 2);
}
