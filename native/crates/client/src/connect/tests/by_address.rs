//! Pairing with a machine by its address, with nobody signed in.

use super::stand_in::{PAIRED, SCOPE, unproven};
use super::*;
use crate::connect::DeviceKey;
use crate::connect::by_address::pair_by_address;
use crate::http::HttpError;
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
    assert!(!other.path().join("connect.json").exists());
    assert_eq!(paired.stage.times("machine/oauth/token"), there);

    // It has another one.
    let made = account.device_key().key().await;
    made.expect("a key");
    let mut gate = gate_with(session.clone(), &account.device_key());
    let why = connects(&mut gate).await.expect_err("another key");
    assert!(matches!(why, Unopened::SignIn), "{}", why.words());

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
    assert!(matches!(why, Unopened::SignIn), "{}", why.words());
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
    assert_eq!(paired.stage.file(), "", "no key was made");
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
    assert_eq!(paired.stage.file(), "", "no key was made");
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
    assert!(matches!(why, Unopened::SignIn), "{}", why.words());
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
        assert_eq!(post(&gate, "two").await.0, 401);
        let why = connects(&mut gate).await.expect_err("it is over");
        assert!(matches!(why, Unopened::SignIn), "{}", why.words());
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
