//! Pairing with a machine by its address, with nobody signed in.

use super::stand_in::{PAIRED, SCOPE, unproven};
use super::*;
use crate::connect::DeviceKey;
use crate::connect::by_address::pair_by_address;
use crate::failure::{Cause, Class, Failure, Hop, Stop};
use crate::http::HttpError;
use crate::offline::headline;
use crate::pairing::Pairing;
use crate::store::{Ends, Session};

/// An ordinary code, and one as a starting server prints it.
const CODE: &str = "made-up-code";
const PRINTED: &str = "made-up-printed-code";
const FOR_A_CODE: &str = "machine/api/auth/pairing-token";

struct Paired {
    stage: Stage,
    account: Account,
}

impl Paired {
    async fn new() -> Self {
        let stage = Stage::new().await;
        let codes = [(CODE.to_owned(), true), (PRINTED.to_owned(), false)];
        { stage.there.printed.lock().expect("the codes") }.extend(codes);
        let account = stage.app().await;
        Self { stage, account }
    }

    fn there(&self) -> &StandIn {
        &self.stage.there
    }

    /// The machine's own address, which the account does not know: a plain token is good there.
    fn origin(&self) -> String {
        self.there().machine.replace("127.0.0.1", "localhost")
    }

    async fn pairs(&self, code: &str) -> Result<Session, HttpError> {
        let pairing = Pairing {
            origin: self.origin(),
            code: code.to_owned(),
        };
        let key = self.account.device_key();
        pair_by_address(&pairing, &self.stage.trust, None, Some(&key)).await
    }

    /// Pairs, saves that, and reads it as at the next start.
    async fn saved(&self, code: &str) -> Session {
        let session = self.pairs(code).await.expect("a session");
        self.stage.store().save(&session).expect("saved");
        self.read()
    }

    fn read(&self) -> Session {
        self.stage.store().load().expect("it is saved")
    }

    fn sessions(&self) -> String {
        let file = self.stage.folder.path().join("app/sessions.json");
        std::fs::read_to_string(file).expect("the file")
    }

    /// Nothing that opens the machine went to another address, or without a proof.
    fn is_all_proven(&self) {
        let own = self.origin();
        let own = own.strip_prefix("http://").expect("plain");
        let signed = self.there().signed.lock().expect("signed").clone();
        assert!(!signed.is_empty());
        for (host, sent) in signed {
            assert_eq!(host, own);
            assert!(sent.starts_with("DPoP "), "a token without a proof");
        }
        for (host, _) in self.there().redeemed.lock().expect("redeemed").iter() {
            assert_eq!(host, own);
        }
    }
}

fn gate_with(session: Session, key: &DeviceKey) -> Gate {
    let route = Route::paired_with(&session.origin.clone(), session, Some(key));
    Gate::by(route, Vec::new(), Trust::default())
}

/// Connects, and says why it could not.
async fn connects(gate: &mut Gate) -> Result<(), Unopened> {
    let landed = open(gate).await?;
    gate.open(landed.route);
    Ok(())
}

fn ends(session: &Session) -> Option<Ends> {
    session.token.as_bound().map(|(_, ends)| ends)
}

#[tokio::test]
async fn what_pairing_gave_is_good_with_this_devices_key_alone_and_is_written_once() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    assert_eq!(ends(&session), Some(Ends::Unused));
    assert!(!session.ends_in_an_hour());
    assert!(paired.there().bare.lock().expect("bare").is_empty());
    let written = paired.sessions();

    let mut gate = gate_with(session, &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    assert_eq!(post(&gate, "one").await.0, 200);
    // Its end is past: it is renewed, without a word to the disk.
    paired.there().later(2 * 60 * 60);
    paired.there().end_sessions();
    assert_eq!(post(&gate, "two").await, (200, json!({"body": "two"})));
    assert_eq!(paired.sessions(), written);

    // The next start begins with what was saved, however old that is.
    paired.there().later(2 * 60 * 60);
    let again = paired.stage.app().await;
    let mut gate = gate_with(paired.read(), &again.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    paired.is_all_proven();
    assert_eq!(paired.stage.times(FOR_A_CODE), 0);
}

#[tokio::test]
async fn another_device_cannot_use_what_is_saved() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let there = paired.stage.times("machine/oauth/token");

    // It has no key at all, and makes none for this.
    let other = tempfile::tempdir().expect("a folder");
    let store = Store::new(other.path());
    let account = paired.stage.app_with(store.clone(), &[0]).await;
    let mut gate = gate_with(session.clone(), &account.device_key());
    let why = connects(&mut gate).await.expect_err("no key");
    assert!(
        matches!(why, Unopened::Blocked(_, WayOut::Pair)),
        "{}",
        why.words()
    );
    assert!(!other.path().join("device-key.json").exists());
    assert_eq!(paired.stage.times("machine/oauth/token"), there);

    // It has another one.
    let made = account.device_key().key().await;
    made.expect("a key");
    let mut gate = gate_with(session.clone(), &account.device_key());
    let why = connects(&mut gate).await.expect_err("another key");
    assert!(matches!(why, Unopened::SignIn(_)), "{}", why.words());

    // Nor can an app that has none to give.
    let mut gate = Gate::by(Route::paired("", session), Vec::new(), Trust::default());
    let why = connects(&mut gate).await.expect_err("no key");
    assert!(
        matches!(why, Unopened::Blocked(_, WayOut::Pair)),
        "{}",
        why.words()
    );
}

#[tokio::test]
async fn a_device_that_its_owner_removed_is_paired_again_by_the_person_alone() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let mut gate = gate_with(session, &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");

    paired.there().end_direct();
    paired.there().later(60);
    assert_eq!(post(&gate, "one").await.0, 401);
    let written = paired.sessions();
    let why = connects(&mut gate).await.expect_err("it was removed");
    assert!(matches!(why, Unopened::SignIn(_)), "{}", why.words());
    // Nothing else is asked for, and it stays in the list.
    assert_eq!(paired.stage.times(FOR_A_CODE), 0);
    assert_eq!(paired.sessions(), written);
}

#[tokio::test]
async fn a_machine_that_cannot_renew_is_paired_as_before() {
    let paired = Paired::new().await;
    paired.there().is_older.store(true, Ordering::SeqCst);
    let session = paired.saved(CODE).await;
    assert_eq!(ends(&session), None);
    assert_eq!(*paired.there().bare.lock().expect("bare"), [CODE]);
    assert_eq!(paired.stage.key_file(), "", "no key was made");
    let mut gate = gate_with(session, &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    let signed = paired.there().signed.lock().expect("signed").clone();
    assert!(signed.iter().all(|(_, sent)| sent.starts_with("Bearer ")));
}

#[tokio::test]
async fn a_device_whose_key_cannot_be_had_is_paired_as_before() {
    let paired = Paired::new().await;
    let file = paired.stage.folder.path().join("app/connect.json");
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
    std::fs::write(&file, "no JSON").expect("a file");
    let session = paired.saved(CODE).await;
    assert_eq!(ends(&session), None);
    assert_eq!(*paired.there().bare.lock().expect("bare"), [CODE]);
    assert_eq!(paired.stage.file(), "no JSON");
}

#[tokio::test]
async fn a_machine_that_was_paired_before_stays_as_it_is() {
    let paired = Paired::new().await;
    *paired.there().paired.lock().expect("the token") = Some(PAIRED.to_owned());
    let folder = paired.stage.folder.path().join("app");
    std::fs::create_dir_all(&folder).expect("a folder");
    let before = json!({"current": MACHINE, "sessions": [{
        "origin": paired.origin(), "environmentId": MACHINE, "label": "A machine", "token": PAIRED,
    }]});
    std::fs::write(folder.join("sessions.json"), before.to_string()).expect("a file");
    let mut gate = gate_with(paired.read(), &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    assert_eq!(post(&gate, "one").await.0, 200);
    let signed = paired.there().signed.lock().expect("signed").clone();
    let plain = format!("Bearer {PAIRED}");
    assert!(signed.iter().all(|(_, sent)| *sent == plain));
    assert_eq!(paired.sessions(), before.to_string());
    assert_eq!(paired.stage.times("machine/oauth/token"), 0);
    assert_eq!(paired.stage.key_file(), "", "no key was made");
}

#[tokio::test]
async fn a_printed_code_gives_what_it_gave_before_and_not_one_right_more() {
    let paired = Paired::new().await;
    let session = paired.saved(PRINTED).await;
    assert_eq!(ends(&session), None, "it is a plain token");
    let rights: Vec<&str> = SCOPE.split(' ').collect();
    let wanted = paired.there().wanted.lock().expect("wanted").clone();
    assert_eq!(wanted, [json!({ "scopes": rights })]);
    paired.is_all_proven();
    assert_eq!(paired.there().codes(), 0);
    // The first session is not saved.
    assert!(!paired.sessions().contains("DPoP"));

    // It is not renewed, and no code is asked for once more.
    let there = paired.stage.times("machine/oauth/token");
    let mut gate = gate_with(session, &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    paired.there().later(2 * 60 * 60);
    assert_eq!(post(&gate, "one").await.0, 200);
    *paired.there().paired.lock().expect("the token") = None;
    let why = connects(&mut gate).await.expect_err("it is over");
    assert!(matches!(why, Unopened::SignIn(_)), "{}", why.words());
    assert_eq!(paired.stage.times("machine/oauth/token"), there);
    assert_eq!(paired.stage.times(FOR_A_CODE), 1);
}

#[tokio::test]
async fn only_a_refusal_of_the_session_itself_leads_to_a_plain_one() {
    for (status, said) in [unproven(), (500, json!({})), (403, json!({}))] {
        let paired = Paired::new().await;
        *paired.there().on_renewal.lock().expect("the answer") = Some((status, said));
        let session = paired.pairs(CODE).await.expect("a session");
        assert_eq!(ends(&session), Some(Ends::Unused), "{status}");
        assert_eq!(paired.stage.times(FOR_A_CODE), 0, "{status}");
        assert!(paired.there().bare.lock().expect("bare").is_empty());
    }
}

#[tokio::test]
async fn where_a_plain_one_cannot_be_had_the_hour_stays_and_nothing_is_tried_again() {
    for refuses_code in [true, false] {
        let paired = Paired::new().await;
        if refuses_code {
            { paired.there().instead.lock().expect("instead") }
                .insert(FOR_A_CODE.to_owned(), (403, json!({})));
        } else {
            let there = paired.there();
            there.gives_nothing_plain.store(true, Ordering::SeqCst);
        }
        let session = paired.saved(PRINTED).await;
        assert!(session.ends_in_an_hour());
        assert_eq!(paired.stage.times(FOR_A_CODE), 1);
        let bare = paired.there().bare.lock().expect("bare").len();
        assert_eq!(bare, usize::from(!refuses_code));
        assert_eq!(paired.there().codes(), 0, "no code stays good");

        let tokens = paired.stage.times("machine/oauth/token");
        let mut gate = gate_with(session, &paired.account.device_key());
        connects(&mut gate)
            .await
            .map_err(Unopened::words)
            .expect("a socket");
        assert_eq!(post(&gate, "one").await.0, 200);
        // The hour is over.
        paired.there().later(2 * 60 * 60);
        paired.there().end_sessions();
        *paired.there().over.lock().expect("why") = Some("session_expired");
        assert_eq!(post(&gate, "two").await.0, 401);
        let why = connects(&mut gate).await.expect_err("it is over");
        assert_eq!(over(why).stop.cause, Some(Cause::SessionExpired));
        assert_eq!(paired.stage.times("machine/oauth/token"), tokens);
        assert_eq!(paired.stage.times(FOR_A_CODE), 1);
    }
}

#[tokio::test]
async fn a_code_that_is_not_taken_says_why_and_no_secret() {
    let paired = Paired::new().await;
    let why = paired
        .pairs("made-up-wrong-code")
        .await
        .expect_err("no code");
    assert!(matches!(why, HttpError::CodeRefused), "{why}");

    // The clock of one of the two is wrong: the code is still good then.
    let folder = tempfile::tempdir().expect("a folder");
    let there = Arc::clone(&paired.stage.there);
    let now = move || there.now.load(Ordering::SeqCst) - 60 * 60 * 1000;
    let late = paired
        .stage
        .app_in(Store::new(folder.path()), &[0], now)
        .await;
    let pairing = Pairing {
        origin: paired.origin(),
        code: CODE.to_owned(),
    };
    let trust = &paired.stage.trust;
    let asked = pair_by_address(&pairing, trust, None, Some(&late.device_key())).await;
    let why = asked.expect_err("a proof of another time").to_string();
    assert!(why.contains("date and time"), "{why}");
    let session = paired.saved(CODE).await;
    assert!(ends(&session).is_some());

    let shown = format!("{session:?} {:?} {why}", paired.account.device_key());
    for secret in paired.there().given.lock().expect("given").iter() {
        assert!(!shown.contains(secret));
    }
    assert!(!shown.contains(CODE));
}

#[tokio::test]
async fn whoever_else_answers_there_gets_no_code() {
    let paired = Paired::new().await;
    let pairing = Pairing {
        origin: paired.origin(),
        code: CODE.to_owned(),
    };
    let (trust, key) = (&paired.stage.trust, paired.account.device_key());
    let asked = pair_by_address(&pairing, trust, Some("another"), Some(&key)).await;
    assert!(matches!(asked, Err(HttpError::OtherMachine(_))));
    assert_eq!(paired.stage.times("machine/oauth/token"), 0);

    // Nor does one that takes the place of the machine later get the token.
    let session = paired.saved(CODE).await;
    let there = paired.stage.times("machine/oauth/token");
    *paired.there().claims.lock().expect("the claim") = Some("another".to_owned());
    let mut gate = gate_with(session, &key);
    let why = connects(&mut gate).await.expect_err("another one");
    assert!(matches!(why, Unopened::OtherServer), "{}", why.words());
    assert_eq!(paired.stage.times("machine/oauth/token"), there);
}

/// An app from before reads this file as it always did: its code for it did not change since.
#[tokio::test]
async fn what_is_saved_has_the_form_that_an_app_from_before_reads_and_keeps_the_others() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Entry {
        origin: String,
        environment_id: String,
        label: String,
        token: String,
    }

    let paired = Paired::new().await;
    let store = paired.stage.store();
    let other = Session {
        origin: "http://127.0.0.1:1".to_owned(),
        environment_id: "another".to_owned(),
        label: "Another".to_owned(),
        token: "made-up-other".into(),
    };
    store.save(&other).expect("saved");
    let session = paired.pairs(CODE).await.expect("a session");
    store.save(&session).expect("saved");

    let file: Value = serde_json::from_str(&paired.sessions()).expect("JSON");
    let entries: Vec<Entry> = serde_json::from_value(file["sessions"].clone()).expect("the form");
    let mut said: Vec<_> = { entries.iter() }
        .map(|one| (&*one.environment_id, &*one.origin, &*one.label))
        .collect();
    said.sort_unstable();
    let origin = paired.origin();
    let new = (MACHINE, &*origin, &*session.label);
    assert_eq!(said, [("another", &*other.origin, "Another"), new]);
    let token = |id| { entries.iter() }.find(|one| one.environment_id == id);
    let kept = token("another").map(|one| &*one.token);
    assert_eq!(kept, Some("made-up-other"));
    let kept = token(MACHINE).expect("it is there");
    assert!(kept.token.starts_with("DPoP "));

    // What it writes about one leaves the other as it is.
    store.rename("another", "Renamed").expect("written");
    let read = |id: &str| store.open(id).expect("it is saved").ok();
    assert_eq!(read(MACHINE).map(|one| one.token), Some(session.token));
    store.remove(MACHINE).expect("written");
    assert_eq!(read("another").map(|one| one.token), Some(other.token));
}

/// The key is this device's and no service's: talia's own service may move, and a person may sign out.
#[tokio::test]
async fn what_was_paired_stays_good_with_another_account_service_and_after_a_sign_out() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let key = paired.stage.key_file();
    assert!(!key.is_empty());
    let elsewhere = Place::read(|name| match name {
        "TALIA_CONNECT_APP_CLIENT_ID" => Some("another-app".to_owned()),
        _ => paired.there().variable(name),
    });
    let there = Arc::clone(&paired.stage.there);
    let now = move || there.now.load(Ordering::SeqCst);
    let (elsewhere, store) = (elsewhere.expect("a place"), paired.stage.store());
    let account = paired.stage.app_at(elsewhere, store, &[0], now).await;
    assert_ne!(account.place(), paired.account.place());
    let mut gate = gate_with(session.clone(), &account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");

    let account = paired.stage.signed_in().await;
    account.sign_out();
    assert!(finish(&account, PATIENCE).await);
    let account = paired.stage.app().await;
    let mut gate = gate_with(session, &account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    assert_eq!(paired.stage.key_file(), key);
}

/// The port at home that takes only what the account gave. Nothing is encrypted there.
#[tokio::test]
async fn nothing_is_sent_to_an_address_that_is_for_the_account_alone() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let there = paired.there();
    let known = ["machine/oauth/token", "machine/.well-known/t3/environment"];
    let tokens = paired.stage.times(known[0]);
    let signed = there.signed.lock().expect("signed").len();
    let who = json!({"environmentId": MACHINE, "label": "A machine", "accountOnly": true,
        "orchestrationProtocolVersion": 2, "capabilities": {"accessTokenRenewal": true}});
    { there.instead.lock().expect("instead") }.insert(known[1].to_owned(), (200, who));
    let why = paired.pairs(CODE).await.expect_err("not there");
    assert!(matches!(why, HttpError::CodeKept), "{why:?}");
    // Nor what an earlier pairing gave.
    let mut gate = gate_with(session, &paired.account.device_key());
    let why = connects(&mut gate).await.expect_err("not there");
    assert!(matches!(why, Unopened::Failed(_)));
    assert!(why.words().contains("Talia Connect account"));
    assert_eq!(paired.stage.times(known[0]), tokens);
    assert_eq!(there.signed.lock().expect("signed").len(), signed);
    // A machine that does not say it before.
    { there.instead.lock().expect("instead") }.remove(known[1]);
    let no = json!({"_tag": "TaliaAccountOnlyError", "code": "account_only"});
    { there.instead.lock().expect("instead") }.insert(known[0].to_owned(), (403, no));
    let why = paired.pairs(CODE).await.expect_err("not there");
    assert!(matches!(why, HttpError::CodeSpent), "{why:?}");
    assert!(why.to_string().contains("make a new one"), "{why}");
}

/// A proxy that does not say how it was asked: the code is kept for the next try, and no plain token
/// is asked for.
#[tokio::test]
async fn an_address_that_the_machine_does_not_know_leads_to_the_proxy() {
    let paired = Paired::new().await;
    let (status, mut said) = unproven();
    said["dpopFailureReason"] = "request_mismatch".into();
    let token = "machine/oauth/token";
    { paired.there().instead.lock().expect("instead") }
        .insert(token.to_owned(), (status, said.clone()));
    let why = paired.pairs(CODE).await.expect_err("another address");
    assert!(matches!(why, HttpError::Unproven(_)), "{why:?}");
    assert!(why.to_string().contains("X-Forwarded-Proto"), "{why}");
    assert_eq!(paired.stage.times(token), 1);
    { paired.there().instead.lock().expect("instead") }.remove(token);

    // Nor later, when the proxy is another one.
    let session = paired.saved(CODE).await;
    *paired.there().on_renewal.lock().expect("the answer") = Some((status, said));
    let mut gate = gate_with(session, &paired.account.device_key());
    let why = connects(&mut gate).await.expect_err("another address");
    let is_blocked = matches!(why, Unopened::Blocked(..));
    let words = why.words();
    assert!(is_blocked && words.contains("X-Forwarded-Proto"), "{words}");
    assert!(paired.there().bare.lock().expect("bare").is_empty());
}

/// The server did not say that it does not renew this one: its first hour is good all the same.
#[tokio::test]
async fn a_printed_code_whose_first_renewal_had_no_answer_is_good_for_its_hour() {
    let paired = Paired::new().await;
    *paired.there().on_renewal.lock().expect("the answer") = Some((500, json!({})));
    let session = paired.saved(PRINTED).await;
    assert_eq!(ends(&session), Some(Ends::Unused));
    *paired.there().on_renewal.lock().expect("the answer") = None;

    let mut gate = gate_with(session, &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    assert_eq!(post(&gate, "one").await.0, 200);
    paired.there().later(2 * 60 * 60);
    paired.there().end_sessions();
    // Now it is known that there is no next one, and nothing is sent.
    let request = Request::builder().method(Method::POST).uri("/api/x");
    let keys = gate.keys();
    let sent = keys.transfer(PATIENCE, request, Bytes::from("two"), true);
    let why = sent.await.expect_err("it is over");
    assert!(matches!(why, HttpError::NotSent(_)), "{why:?}");
    let why = connects(&mut gate).await.expect_err("it is over");
    assert!(matches!(why, Unopened::SignIn(_)), "{}", why.words());
    assert_eq!(paired.stage.times(FOR_A_CODE), 0);
    paired.is_all_proven();
}

#[tokio::test]
async fn one_that_ended_unused_is_paired_again_and_stays_in_the_list() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let written = paired.sessions();
    paired.there().later(31 * 24 * 60 * 60);
    paired.there().end_direct();
    let account = paired.stage.app().await;
    let mut gate = gate_with(session, &account.device_key());
    let why = connects(&mut gate).await.expect_err("it is over");
    assert!(matches!(why, Unopened::SignIn(_)), "{}", why.words());
    assert_eq!(paired.sessions(), written);
}

fn over(why: Unopened) -> Failure {
    match why {
        Unopened::SignIn(failure) => failure,
        why => panic!("{}", why.words()),
    }
}

/// The machine says of a session why it is over, and the person reads that beside "Pair again".
#[tokio::test]
async fn one_that_is_over_says_why_and_is_not_sent_once_more() {
    for (said, cause, shown) in [
        (
            "session_expired",
            Cause::SessionExpired,
            "This device's session on Workshop expired",
        ),
        (
            "session_revoked",
            Cause::SessionRevoked,
            "This device's access to Workshop was revoked",
        ),
    ] {
        let paired = Paired::new().await;
        let session = paired.saved(CODE).await;
        let there = paired.there();
        there.end_direct();
        *there.over.lock().expect("why") = Some(said);
        let mut gate = gate_with(session, &paired.account.device_key());
        // The first time in this run too, when it is not known yet that the machine renews it.
        for _ in 0..2 {
            let failure = over(connects(&mut gate).await.expect_err("it is over"));
            let stop = Stop::at(Hop::Machine).class(Class::Authentication);
            assert_eq!(failure.stop, stop.cause(cause));
            assert_eq!(headline("Workshop", &failure), shown);
        }
        assert!(there.signed.lock().expect("signed").is_empty());
    }
}

#[tokio::test]
async fn a_machine_that_is_away_is_not_taken_for_one_that_refuses() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let mut gate = gate_with(session, &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    let renewals = || paired.stage.times("machine/oauth/token");
    let before = renewals();
    let away = |is_away: bool| {
        let who = "machine/.well-known/t3/environment".to_owned();
        let mut cut = paired.there().cut.lock().expect("the cuts");
        match is_away {
            true => cut.insert(who),
            false => cut.remove(&who),
        };
    };
    let is_away = |why: Unopened| {
        let Unopened::Failed(failure) = why else {
            panic!("{}", why.words());
        };
        assert_eq!(failure.stop, Stop::UNREACHABLE);
        assert_eq!(
            headline("Workshop", &failure),
            "talia on Workshop did not answer"
        );
    };
    away(true);
    is_away(connects(&mut gate).await.expect_err("it is away"));
    away(false);
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    assert_eq!(renewals(), before, "what it had was kept");

    // The same while the next one is due.
    paired.there().later(2 * 60 * 60);
    away(true);
    is_away(connects(&mut gate).await.expect_err("it is away"));
    away(false);
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    assert_eq!(renewals(), before + 1);
}

/// It answers, but with no session that is good for this device's key alone.
#[tokio::test]
async fn an_answer_without_a_bound_session_names_the_machine() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let plain = json!({"access_token": "made-up", "token_type": "Bearer", "expires_in": 3600});
    *paired.there().on_renewal.lock().expect("the answer") = Some((200, plain));
    let mut gate = gate_with(session, &paired.account.device_key());
    let Err(Unopened::Failed(failure)) = connects(&mut gate).await else {
        panic!("it is no session");
    };
    let stop = Stop::at(Hop::Machine).cause(Cause::InvalidResponse);
    assert_eq!(failure.stop, stop);
    assert!(paired.there().signed.lock().expect("signed").is_empty());
}

#[tokio::test]
async fn a_renewal_whose_answer_is_lost_costs_nothing() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let written = paired.sessions();
    let mut gate = gate_with(session, &paired.account.device_key());
    connects(&mut gate)
        .await
        .map_err(Unopened::words)
        .expect("a socket");
    paired.there().later(2 * 60 * 60);
    paired.there().end_sessions();
    let token = "machine/oauth/token".to_owned();
    { paired.there().cut.lock().expect("the cuts") }.insert(token.clone());
    let request = Request::builder().method(Method::POST).uri("/api/x");
    let keys = gate.keys();
    let sent = keys.transfer(PATIENCE, request, Bytes::from("one"), true);
    assert!(sent.await.is_err());
    { paired.there().cut.lock().expect("the cuts") }.remove(&token);
    assert_eq!(post(&gate, "two").await.0, 200);
    assert_eq!(paired.sessions(), written);
}

#[tokio::test]
async fn two_at_once_ask_for_one_renewal_and_two_running_apps_take_nothing_from_each_other() {
    let paired = Paired::new().await;
    let session = paired.saved(CODE).await;
    let written = paired.sessions();
    let other = paired.stage.app().await;
    let mut gates = [
        gate_with(session, &paired.account.device_key()),
        gate_with(paired.read(), &other.device_key()),
    ];
    for gate in &mut gates {
        connects(gate)
            .await
            .map_err(Unopened::words)
            .expect("a socket");
    }
    paired.there().later(2 * 60 * 60);
    paired.there().end_sessions();
    let before = paired.stage.times("machine/oauth/token");
    let (one, two) = tokio::join!(post(&gates[0], "one"), post(&gates[0], "two"));
    assert_eq!((one.0, two.0), (200, 200));
    assert_eq!(paired.stage.times("machine/oauth/token"), before + 1);
    assert_eq!(post(&gates[1], "three").await.0, 200);
    assert_eq!(post(&gates[0], "four").await.0, 200);
    assert_eq!(paired.sessions(), written);
}

/// All that pairing ever read of the answer is the token.
#[tokio::test]
async fn an_answer_with_a_token_and_nothing_else_is_a_plain_pairing() {
    let paired = Paired::new().await;
    { paired.there().instead.lock().expect("instead") }.insert(
        "machine/oauth/token".to_owned(),
        (200, json!({ "access_token": PAIRED })),
    );
    let session = paired.saved(CODE).await;
    assert!(session.token == PAIRED.into());
    assert_eq!(paired.stage.times("machine/oauth/token"), 1);
}
