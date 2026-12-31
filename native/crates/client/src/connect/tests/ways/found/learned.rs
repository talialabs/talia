//! The addresses that a machine tells itself which this device was paired with by its address, with
//! nobody signed in.

use futures_util::FutureExt as _;

use super::unencrypted::{leading, port};
use super::*;
use crate::client::Event;
use crate::connect::DeviceKey;
use crate::connect::by_address::pair_by_address;
use crate::offline::Keeper;
use crate::pairing::Pairing;
use crate::store::{Ends, Learned, Token};

const CODE: &str = "made-up-code";
const FOR_A_CODE: &str = "machine/api/auth/pairing-token";
const CODE_BACK: &str = "machine/api/auth/pairing-links/revoke";
const REDEEMED: &str = "machine/oauth/token";
const ENDED: &str = "machine/api/auth/clients/revoke";
/// In seconds.
const DAY: i64 = 24 * 60 * 60;
/// The name of the address that the person paired. It is farther away than one at home.
const STUDIO: &str = "studio.example";

/// A machine that was paired at the address of `own`, and tells the one of `door`.
struct Learns {
    stage: Stage,
    account: Account,
    key: DeviceKey,
    own: Door,
    /// The address that was paired.
    paired: String,
    door: Door,
    near: String,
    client: Client,
}

impl Learns {
    /// Connected at the address that was paired. Nothing is said yet to addresses that are not
    /// encrypted, and the machine told none.
    async fn new() -> Self {
        let stage = Stage::new().await;
        let door = Door::to(&stage.there.machine, true).await;
        let near = told_as(&door.origin);
        Self::telling(stage, door, near).await
    }

    async fn telling(stage: Stage, door: Door, near: String) -> Self {
        Self::paired_at("http", stage, door, near).await
    }

    /// The same, paired at an encrypted address.
    async fn surely(mut stage: Stage, door: Door, near: String) -> Self {
        stage.trust.bare = true;
        Self::paired_at("https", stage, door, near).await
    }

    async fn paired_at(scheme: &str, stage: Stage, door: Door, near: String) -> Self {
        let own = Door::to(&stage.there.machine, true).await;
        let there = host(&own.origin).parse().expect("an address");
        stage.trust.lead(STUDIO, &[there]);
        let paired = format!("{scheme}://{STUDIO}:{}", port(&own));
        if scheme == "https" {
            stage.there.encrypts(&paired);
        }
        let account = stage.app().await;
        let key = account.device_key();
        let first = pairs(&stage, &paired, &key).await;
        stage.store().save(&first).expect("saved");
        tells(&stage.there, &[&near]);
        let client = launch(&stage, &first, &key);
        let mut this = Self {
            stage,
            account,
            key,
            own,
            paired,
            door,
            near,
            client,
        };
        let own = this.paired.clone();
        this.over(&own).await;
        this
    }

    fn session(&self) -> Session {
        self.stage.store().load().expect("it is saved")
    }

    fn route(&self) -> Route {
        Route::paired_with(&self.paired, self.session(), Some(&self.key))
    }

    /// The app starts anew.
    fn starts_again(&mut self) {
        self.client = launch(&self.stage, &self.session(), &self.key);
    }

    async fn until(&mut self, what: &str, done: impl FnMut(&View) -> bool) -> View {
        let view = tokio::time::timeout(PATIENCE, self.client.until(done)).await;
        view.unwrap_or_else(|_| panic!("not in time: {what}"))
            .expect(what)
    }

    async fn over(&mut self, saved: &str) {
        self.until(saved, |view| {
            matches!(view.connection, State::Connected { .. })
                && view.way.as_ref().is_some_and(|way| way.saved == saved)
        })
        .await;
    }

    /// The machine tells its addresses, and the worker has heard it.
    async fn hears(&mut self, number: u64) {
        let follow = Follow::always(settings::SUBSCRIBE, json!({}));
        self.client.act(Action::Follow { number, follow });
        let heard = async {
            loop {
                let event = self.client.next_event().await.expect("an event");
                if matches!(&event, Event::Streamed { number: of, .. } if *of == number) {
                    return;
                }
            }
        };
        let heard = tokio::time::timeout(PATIENCE, heard).await;
        heard.expect("it is heard in time");
    }

    fn says(&self, yes: bool) {
        let store = self.stage.store();
        assert!(store.allow_unencrypted(MACHINE, yes).expect("written"));
        self.client.act(Action::AllowUnencrypted(yes));
    }

    /// When sessions were asked for, as far as they may still be in the machine's list.
    fn made(&self) -> usize {
        let file = self.stage.folder.path().join("app/learned.json");
        let text = std::fs::read(file).unwrap_or_default();
        let all: Value = serde_json::from_slice(&text).unwrap_or_default();
        all[MACHINE]["made"].as_array().map_or(0, Vec::len)
    }

    /// The connection breaks, and there is another one over the paired address.
    async fn breaks(&mut self) {
        self.stage.there.ends_sockets();
        let is_off = |view: &View| !matches!(view.connection, State::Connected { .. });
        self.until("the end of the connection", is_off).await;
        let paired = self.paired.clone();
        self.over(&paired).await;
    }

    /// What came to nothing is tried anew, once the last try is over, and is used then.
    async fn tries_again(&mut self) {
        self.comes("a session for it", |one| {
            one.client.act(Action::RetryNow);
            !one.learned().is_empty()
        })
        .await;
        let near = self.near.clone();
        self.over(&near).await;
    }

    fn learned(&self) -> Vec<Learned> {
        self.stage.store().learned_ways(MACHINE)
    }

    /// Waits for what comes about at the machine or on the disk.
    async fn comes(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let waits = async {
            while !done(self) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waits = tokio::time::timeout(PATIENCE, waits).await;
        waits.unwrap_or_else(|_| panic!("not in time: {what}"));
    }

    /// How often the machine was sent something that opens it at this address: a session, a code, or
    /// a session to be renewed.
    fn sent_to(&self, origin: &str) -> usize {
        let host = host(origin);
        let of = |all: &std::sync::Mutex<Vec<(String, String)>>| {
            let all = all.lock().expect("what was sent");
            all.iter().filter(|(at, _)| at == host).count()
        };
        of(&self.stage.there.signed) + of(&self.stage.there.redeemed)
    }

    /// What opens the machine at one address was sent to no other, and nothing without a proof.
    fn nothing_was_mixed(&self) {
        let mut by_host: HashMap<String, HashSet<String>> = HashMap::new();
        for (at, sent) in self.stage.there.signed.lock().expect("signed").iter() {
            let token = sent.strip_prefix("DPoP ").expect("a proof with each");
            let all = by_host.entry(at.clone()).or_default();
            all.insert(token.to_owned());
        }
        for (at, sent) in self.stage.there.redeemed.lock().expect("redeemed").iter() {
            let all = by_host.entry(at.clone()).or_default();
            all.insert(sent.clone());
        }
        let all: HashSet<&String> = by_host.values().flatten().collect();
        assert_eq!(all.len(), by_host.values().map(HashSet::len).sum::<usize>());
        assert_eq!(*self.stage.there.bare.lock().expect("bare"), [""; 0]);
    }

    /// Learned, with the yes, and in use.
    async fn at_home() -> Self {
        let mut this = Self::new().await;
        this.says(true);
        this.hears(1).await;
        let near = this.near.clone();
        this.over(&near).await;
        this
    }
}

pub(super) fn host(origin: &str) -> &str {
    origin.split_once("://").expect("an address").1
}

impl StandIn {
    fn encrypts(&self, origin: &str) {
        let mut encrypted = self.encrypted.lock().expect("encrypted");
        encrypted.insert(host(origin).to_owned());
    }
}

async fn pairs(stage: &Stage, origin: &str, key: &DeviceKey) -> Session {
    { stage.there.printed.lock().expect("the codes") }.insert(CODE.to_owned(), true);
    let pairing = Pairing {
        origin: origin.to_owned(),
        code: CODE.to_owned(),
    };
    let paired = pair_by_address(&pairing, &stage.trust, None, Some(key)).await;
    paired.expect("a session")
}

fn launch(stage: &Stage, session: &Session, key: &DeviceKey) -> Client {
    let route = Route::paired_with(&session.origin, session.clone(), Some(key));
    let gate = Gate::by(route, Vec::new(), stage.trust.clone());
    let kept = Keeper::new(stage.store(), session);
    Client::launch_by(gate, Some(kept), || {}).expect("a thread")
}

pub(super) fn beside(view: &View) -> Vec<&str> {
    { view.found.beside.iter() }
        .map(|one| &*one.found.origin)
        .collect()
}

#[tokio::test]
async fn an_address_it_tells_is_used_when_the_paired_one_is_away_also_by_the_next_start() {
    let mut learns = Learns::at_home().await;
    let (near, paired) = (learns.near.clone(), learns.paired.clone());
    let view = learns.until("the view", |_| true).await;
    assert_eq!(beside(&view), [&*near]);
    assert!(!view.way.expect("a way").pairs, "nothing is left to press");
    // It was asked for with the rights of the pairing alone, but for what is that one's own.
    let wanted = json!({
        "bindToSessionKey": true, "scopes": ["orchestration:read", "access:write"],
    });
    assert_eq!(
        *learns.stage.there.wanted_bound.lock().expect("wanted"),
        [wanted]
    );
    assert_eq!(learns.stage.there.codes(), 0, "the code is spent");

    // The machine tells nothing any more in the next runs, and the paired address is away.
    learns.own.open.send_replace(false);
    *learns.stage.there.endpoints.lock().expect("the addresses") = None;
    let before = learns.sent_to(&paired);
    for _ in 0..2 {
        learns.starts_again();
        learns.over(&near).await;
    }
    assert_eq!(learns.sent_to(&paired), before);
    assert_eq!(learns.stage.times(FOR_A_CODE), 1);

    // And the other way round.
    learns.own.open.send_replace(true);
    learns.door.open.send_replace(false);
    learns.over(&paired).await;
    learns.nothing_was_mixed();
}

/// Whoever is there is asked who it is. That is all until the yes, and all again after its end.
#[tokio::test]
async fn nothing_goes_to_an_unencrypted_address_before_the_yes_or_after_its_end() {
    let mut learns = Learns::new().await;
    let (near, paired) = (learns.near.clone(), learns.paired.clone());
    learns.hears(1).await;
    let answers = |view: &View| view.unencrypted.answers.is_some();
    let view = learns.until("it answers", answers).await;
    assert_eq!(beside(&view), [&*near]);
    assert_eq!(view.way.expect("a way").saved, paired);
    assert_eq!(learns.sent_to(&near), 0);
    assert_eq!(learns.stage.times(FOR_A_CODE), 0);
    assert_eq!(learns.learned(), []);

    learns.says(true);
    learns.over(&near).await;
    learns.says(false);
    learns.over(&paired).await;
    let sent = learns.sent_to(&near);
    learns.client.act(Action::RetryNow);
    learns.until("it answers", answers).await;
    learns.starts_again();
    learns.over(&paired).await;
    learns.hears(2).await;
    learns.until("it answers", answers).await;
    assert_eq!(learns.sent_to(&near), sent);
    // What it was given is still good after the next yes.
    learns.says(true);
    learns.over(&near).await;
    assert_eq!(learns.stage.times(FOR_A_CODE), 1);
    learns.nothing_was_mixed();
}

/// The yes ends while the machine makes the code.
#[tokio::test]
async fn a_yes_that_is_taken_back_meanwhile_keeps_the_code_here() {
    let mut learns = Learns::new().await;
    learns.says(true);
    learns.stage.there.holds(FOR_A_CODE);
    learns.hears(1).await;
    learns
        .comes("the code", |one| one.stage.times(FOR_A_CODE) == 1)
        .await;
    learns.says(false);
    let answers = |view: &View| !view.unencrypted.allowed;
    learns.until("the end of the yes", answers).await;
    learns.stage.there.lets_go(FOR_A_CODE);
    learns
        .comes("the code goes back", |one| one.stage.times(CODE_BACK) == 1)
        .await;
    assert_eq!(learns.stage.there.codes(), 0);
    assert_eq!(learns.sent_to(&learns.near), 0);
    assert_eq!(learns.learned(), []);
    learns.comes("none was made", |one| one.made() == 0).await;
}

#[tokio::test]
async fn over_tailscale_it_is_learned_without_a_question() {
    let mut stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = format!("http://desk.tail1234.ts.net:{}", port(&door));
    stage.trust = leading(&["desk.tail1234.ts.net"], &door, true);
    let mut learns = Learns::telling(stage, door, near.clone()).await;
    learns.hears(1).await;
    learns
        .comes("a session for it", |one| !one.learned().is_empty())
        .await;
    learns.own.open.send_replace(false);
    learns.over(&near).await;
    let view = learns.until("the view", |_| true).await;
    assert_eq!(view.unencrypted, crate::client::Unencrypted::default());
    learns.nothing_was_mixed();
}

#[tokio::test]
async fn another_machine_there_is_asked_who_it_is_and_no_code_is_made() {
    let stage = Stage::new().await;
    let other = StandIn::start().await;
    *other.claims.lock().expect("the claim") = Some("environment-9".to_owned());
    let door = Door::to(&other.machine, true).await;
    let near = told_as(&door.origin);
    let mut learns = Learns::telling(stage, door, near).await;
    learns.says(true);
    learns.hears(1).await;
    for times in 1..=2 {
        learns
            .comes("it is asked", |_| other.count(DESCRIPTION) >= times)
            .await;
        learns.client.act(Action::RetryNow);
    }
    let paired = learns.paired.clone();
    learns.over(&paired).await;
    let heard = other.heard.lock().expect("heard").clone();
    assert!(heard.iter().all(|one| one == DESCRIPTION), "{heard:?}");
    assert_eq!(learns.stage.times(FOR_A_CODE), 0);
    assert_eq!(learns.learned(), []);
}

/// An address that does not answer is let alone until the network may be another one.
#[tokio::test]
async fn one_that_is_silent_is_learned_later_and_not_called_all_the_time() {
    let stage = Stage::new().await;
    let (listener, port) = a_port().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = format!("http://0.0.0.0:{port}");
    let mut learns = Learns::telling(stage, door, near).await;
    learns.says(true);
    learns.hears(1).await;
    let call = || async {
        let called = tokio::time::timeout(PATIENCE, listener.accept()).await;
        drop(called.expect("a call").expect("a line"));
    };
    call().await;
    // Everything that the connection does goes on, and nobody calls there again.
    for number in 2..5 {
        learns.hears(number).await;
    }
    assert!(listener.accept().now_or_never().is_none());
    learns.client.act(Action::RetryNow);
    call().await;
    assert_eq!(learns.stage.times(FOR_A_CODE), 0);

    // Another address of the machine is not held up by it.
    let other = told_as(&learns.door.origin);
    tells(&learns.stage.there, &[&learns.near, &other]);
    learns.hears(5).await;
    learns.over(&other).await;
}

/// The machine left that network and is there again. What was tried before says nothing of it now.
#[tokio::test]
async fn one_that_goes_and_comes_back_is_not_held_to_what_it_was() {
    let stage = Stage::new().await;
    let (listener, port) = a_port().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = format!("http://0.0.0.0:{port}");
    let mut learns = Learns::telling(stage, door, near.clone()).await;
    learns.says(true);
    learns.hears(1).await;
    for number in [2, 4, 6] {
        let called = tokio::time::timeout(PATIENCE, listener.accept()).await;
        drop(called.expect("a call").expect("a line"));
        // It is there all the while: nobody calls again.
        learns.hears(number + 100).await;
        assert!(listener.accept().now_or_never().is_none());
        tells(&learns.stage.there, &[]);
        learns.hears(number).await;
        tells(&learns.stage.there, &[&near]);
        learns.hears(number + 1).await;
    }
}

/// It is asked who it is, goes, and is back before the line of that question breaks.
#[tokio::test]
async fn a_question_from_before_an_address_went_says_nothing_of_it_later() {
    let stage = Stage::new().await;
    let (listener, port) = a_port().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = format!("http://0.0.0.0:{port}");
    let mut learns = Learns::telling(stage, door, near.clone()).await;
    learns.says(true);
    learns.hears(1).await;
    let call = || async {
        let called = tokio::time::timeout(PATIENCE, listener.accept()).await;
        called.expect("a call").expect("a line")
    };
    let line = call().await;
    tells(&learns.stage.there, &[]);
    learns.hears(2).await;
    tells(&learns.stage.there, &[&near]);
    learns.hears(3).await;
    drop(line);
    drop(call().await);
    // That one was of now.
    learns.hears(4).await;
    assert!(listener.accept().now_or_never().is_none());
}

/// Whatever it answered, it is not asked at each time that an address goes and comes back.
#[tokio::test]
async fn a_machine_that_gives_nothing_is_not_asked_again_because_an_address_came_back() {
    for status in [403, 429, 500] {
        let mut learns = Learns::new().await;
        let near = learns.near.clone();
        *learns.stage.there.gives_no_codes.lock().expect("it") = Some(status);
        learns.stage.there.holds(FOR_A_CODE);
        learns.says(true);
        learns.hears(1).await;
        learns
            .comes("a question", |one| one.stage.times(FOR_A_CODE) == 1)
            .await;
        // The answer comes while the address is gone.
        tells(&learns.stage.there, &[]);
        learns.hears(2).await;
        learns.stage.there.lets_go(FOR_A_CODE);
        // Time for the answer, and below for another question, if there were one.
        tokio::time::sleep(Duration::from_millis(300)).await;
        for number in [3, 5, 7] {
            tells(&learns.stage.there, &[&near]);
            learns.hears(number).await;
            tells(&learns.stage.there, &[]);
            learns.hears(number + 1).await;
        }
        tells(&learns.stage.there, &[&near]);
        learns.hears(9).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(learns.stage.times(FOR_A_CODE), 1, "{status}");
        // The network may be another one.
        *learns.stage.there.gives_no_codes.lock().expect("it") = None;
        learns.tries_again().await;
    }
}

/// Whoever answers at the first of two addresses says that it cannot pair directly.
#[tokio::test]
async fn one_where_nothing_can_be_had_holds_up_no_other() {
    let stage = Stage::new().await;
    let older = StandIn::start().await;
    older.is_older.store(true, Ordering::SeqCst);
    let first = Door::to(&older.machine, true).await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    let mut learns = Learns::telling(stage, door, near.clone()).await;
    tells(&learns.stage.there, &[&told_as(&first.origin), &near]);
    learns.says(true);
    learns.hears(1).await;
    learns.over(&near).await;
    let heard = older.heard.lock().expect("heard").clone();
    assert!(!heard.is_empty() && heard.iter().all(|one| one == DESCRIPTION));
    let learned = learns.learned();
    assert!(learned.len() == 1 && learned[0].found.origin == near);
}

/// What cannot give a session for another address learns nothing, and nobody is called.
#[tokio::test]
async fn a_plain_pairing_and_one_that_lets_nobody_in_learn_nothing() {
    for is_plain in [true, false] {
        let stage = Stage::new().await;
        *stage.there.scope.lock().expect("the scope") = Some("orchestration:read");
        let (listener, port) = a_port().await;
        let door = Door::to(&stage.there.machine, true).await;
        let near = format!("http://0.0.0.0:{port}");
        let mut learns = Learns::telling(stage, door, near).await;
        if is_plain {
            *learns.stage.there.paired.lock().expect("the token") = Some(PAIRED.to_owned());
            let session = Session {
                token: PAIRED.into(),
                ..learns.session()
            };
            learns.stage.store().save(&session).expect("saved");
            learns.starts_again();
            let paired = learns.paired.clone();
            learns.over(&paired).await;
        }
        learns.says(true);
        for number in 1..4 {
            learns.hears(number).await;
        }
        assert!(listener.accept().now_or_never().is_none());
        assert_eq!(learns.stage.times(FOR_A_CODE), 0);
        let view = learns.until("the view", |_| true).await;
        assert_eq!(beside(&view), [""; 0]);
    }
}

/// That of a start code, which ends in an hour, and one that the server did not renew in this run.
#[tokio::test]
async fn only_one_that_the_server_renewed_teaches() {
    let learns = Learns::new().await;
    let session = learns.session();
    let teaches = |route: &Route| route.own_by_key().expect("a bound one").teaches();
    let not_yet = learns.route();
    assert!(!teaches(&not_yet));
    let connects = |route: Route| {
        let mut gate = Gate::by(route, Vec::new(), learns.stage.trust.clone());
        async move {
            let landed = open(&gate).await.map_err(Unopened::words).expect("open");
            gate.open(landed.route);
            gate
        }
    };
    assert!(teaches(&connects(not_yet).await.active()));

    let (token, _) = session.token.as_bound().expect("a bound one");
    let hour = Session {
        token: Token::bound(&token, Ends::InAnHour),
        ..session.clone()
    };
    let hour = Route::paired_with(&learns.paired, hour, Some(&learns.key));
    assert!(!teaches(&connects(hour).await.active()));

    // It says no to the renewal, and the first hour is still good.
    let refused = json!({"_tag": "EnvironmentAuthInvalidError", "reason": "invalid_credential"});
    *learns.stage.there.on_renewal.lock().expect("the answer") = Some((401, refused));
    assert!(!teaches(&connects(learns.route()).await.active()));
}

/// The machine took the code, and its answer is lost.
#[tokio::test]
async fn a_code_whose_answer_is_lost_is_taken_back_and_nothing_is_kept() {
    let mut learns = Learns::new().await;
    learns.says(true);
    { learns.stage.there.cut.lock().expect("the cuts") }.insert(REDEEMED.to_owned());
    learns.hears(1).await;
    learns
        .comes("the code goes back", |one| one.stage.times(CODE_BACK) == 1)
        .await;
    assert_eq!(learns.learned(), []);
    { learns.stage.there.cut.lock().expect("the cuts") }.clear();
    learns.tries_again().await;
    assert_eq!(learns.made(), 2, "the first may be there as well");
}

/// The way was taken away while the machine gave the session.
#[tokio::test]
async fn what_cannot_be_kept_is_not_used() {
    let mut learns = Learns::new().await;
    learns.says(true);
    learns.stage.there.holds(REDEEMED);
    let redeemed = learns.stage.times(REDEEMED);
    let devices = learns.stage.there.direct_devices();
    learns.hears(1).await;
    learns
        .comes("the code", |one| one.stage.times(REDEEMED) > redeemed)
        .await;
    // Another running app did that: this one has not heard of it.
    learns.stage.store().remove(MACHINE).expect("removed");
    learns.stage.there.lets_go(REDEEMED);
    learns
        .comes("the session", |one| {
            one.stage.there.direct_devices() > devices
        })
        .await;
    for number in 2..5 {
        learns.client.act(Action::RetryNow);
        learns.hears(number).await;
    }
    let near = host(&learns.near).to_owned();
    let signed = learns.stage.there.signed.lock().expect("signed").clone();
    assert!(signed.iter().all(|(at, _)| *at != near));
    assert_eq!(learns.stage.times(ENDED), 0);
    assert_eq!(learns.stage.times(FOR_A_CODE), 1);
    assert!(!learns.stage.folder.path().join("app/learned.json").exists());
}

/// Another running app has the new pairing already, and this one goes by the one before.
#[tokio::test]
async fn nothing_is_asked_for_over_a_pairing_that_another_took_the_place_of() {
    let mut learns = Learns::new().await;
    let near = learns.near.clone();
    let session = pairs(&learns.stage, &learns.paired, &learns.key).await;
    learns.stage.store().save(&session).expect("saved");
    learns.says(true);
    let asked = learns.stage.times(DESCRIPTION);
    learns.hears(1).await;
    learns
        .comes("it is asked", |one| one.stage.times(DESCRIPTION) > asked)
        .await;
    for number in 2..5 {
        learns.hears(number).await;
    }
    assert_eq!(learns.stage.times(FOR_A_CODE), 0);
    assert_eq!((learns.sent_to(&near), learns.learned()), (0, vec![]));
}

/// The machine's list of this person's devices has each of them, until it ends unused.
#[tokio::test]
async fn not_more_and_more_sessions_are_asked_for() {
    let mut learns = Learns::new().await;
    let (store, session) = (learns.stage.store(), learns.session());
    let now = learns.stage.there.now.load(Ordering::SeqCst);
    let may = |now| store.may_learn(MACHINE, &session.origin, &session.token.digest(), now);
    while may(now).expect("written") {}
    learns.says(true);
    let asked = learns.stage.times(DESCRIPTION);
    learns.hears(1).await;
    learns
        .comes("it is asked", |one| one.stage.times(DESCRIPTION) > asked)
        .await;
    for number in 2..5 {
        learns.hears(number).await;
    }
    assert_eq!(learns.stage.times(FOR_A_CODE), 0);
    learns.stage.there.later(31 * DAY);
    learns.tries_again().await;
    assert_eq!(learns.made(), 1);
}

/// So it is when the machine is switched off or removed: the client goes.
#[tokio::test]
async fn nobody_is_called_any_more_once_the_client_is_gone() {
    let mut learns = Learns::new().await;
    learns.says(true);
    learns.stage.there.holds(FOR_A_CODE);
    learns.hears(1).await;
    learns
        .comes("the code", |one| one.stage.times(FOR_A_CODE) == 1)
        .await;
    let Learns {
        stage,
        client,
        near,
        ..
    } = learns;
    tokio::task::spawn_blocking(move || drop(client))
        .await
        .expect("no panic");
    let asked = stage.times(DESCRIPTION);
    stage.there.lets_go(FOR_A_CODE);
    // A whole other round goes by at the machine.
    let door = Door::to(&stage.there.machine, true).await;
    let address = door.origin.clone();
    let key = stage.app().await.device_key();
    pairs(&stage, &address, &key).await;
    assert_eq!(stage.times(DESCRIPTION), asked + 1);
    let redeemed = stage.there.redeemed.lock().expect("redeemed").clone();
    assert!(redeemed.iter().all(|(at, _)| at != host(&near)));
    assert_eq!(stage.store().learned_ways(MACHINE), []);
}

#[tokio::test]
async fn they_go_with_the_pairing_that_they_came_over() {
    let mut learns = Learns::at_home().await;
    let (near, paired) = (learns.near.clone(), learns.paired.clone());
    let before = learns.learned();
    // The person pairs the address once more.
    let session = pairs(&learns.stage, &paired, &learns.key).await;
    learns.stage.store().save(&session).expect("saved");
    learns.client.act(Action::Ways(vec![learns.route()]));
    learns
        .comes("another one", |one| {
            let now = one.learned();
            now.len() == 1 && now != before
        })
        .await;
    learns.over(&near).await;
    let anew = learns.learned();
    assert_eq!(anew[0].pairing, session.token.digest());
    assert_eq!(learns.stage.times(FOR_A_CODE), 2);

    // Once more while the app does not run.
    let session = pairs(&learns.stage, &paired, &learns.key).await;
    learns.stage.store().save(&session).expect("saved");
    learns.door.open.send_replace(false);
    learns.starts_again();
    learns.over(&paired).await;
    learns
        .comes("what was there is gone", |one| one.learned().is_empty())
        .await;
    learns.nothing_was_mixed();
}

/// The machine's owner ended that one alone, or it ended by itself.
#[tokio::test]
async fn one_that_is_refused_is_had_anew_and_never_ends_the_tries_of_the_paired_address() {
    let mut learns = Learns::at_home().await;
    let (near, paired) = (learns.near.clone(), learns.paired.clone());
    let before = learns.learned();
    learns.own.open.send_replace(false);
    learns.stage.there.end_direct_at(host(&near));
    let sent = learns.sent_to(&near);
    learns.stage.there.ends_sockets();
    let waits = |view: &View| {
        assert!(!matches!(view.connection, State::Blocked { .. }));
        matches!(view.connection, State::Waiting { .. })
    };
    learns
        .comes("the refusal", |one| one.sent_to(&one.near) > sent)
        .await;
    learns.until("the wait for the paired one", waits).await;
    // Whoever is in between can say so: it is forgotten once there is another one.
    assert_eq!(learns.learned(), before);
    learns.own.open.send_replace(true);
    learns.client.act(Action::RetryNow);
    learns.over(&paired).await;
    learns.client.act(Action::RetryNow);
    learns
        .comes("another one", |one| one.learned() != before)
        .await;
    assert_eq!(learns.learned().len(), 1);
    assert_eq!(learns.stage.times(FOR_A_CODE), 2);
    // Only who is at the address says how the one before is called: it ends unused.
    assert_eq!(learns.stage.times(ENDED), 0);
    let view = learns.until("the view", |_| true).await;
    assert_eq!(view.way.expect("a way").refused, [""; 0]);
    // It broke soon after it was gone over to, so it is tried last for a while.
    learns.own.open.send_replace(false);
    learns.over(&near).await;
}

/// Else it would end after thirty days, while the machine is used at the other address.
#[tokio::test]
async fn the_session_of_an_address_that_is_not_in_use_is_renewed_once_a_day() {
    let mut learns = Learns::at_home().await;
    let paired = learns.paired.clone();
    let sent = |one: &Learns| one.sent_to(&one.paired);
    let before = sent(&learns);
    learns.client.act(Action::RetryNow);
    learns.stage.there.later(25 * 60 * 60);
    learns.client.act(Action::RetryNow);
    learns.comes("a renewal", |one| sent(one) > before).await;
    assert_eq!(sent(&learns), before + 1);
    learns.client.act(Action::RetryNow);
    learns.hears(2).await;
    assert_eq!(sent(&learns), before + 1);
    let last = learns
        .stage
        .there
        .redeemed
        .lock()
        .expect("redeemed")
        .clone();
    assert!(last.iter().any(|(at, _)| at == host(&paired)));
    learns.nothing_was_mixed();
}

/// The paired address refuses that renewal: it is said, and not asked for again and again.
#[tokio::test]
async fn a_paired_address_that_refuses_meanwhile_is_shown_and_left_alone() {
    let mut learns = Learns::at_home().await;
    let paired = learns.paired.clone();
    let name = host(&paired).to_owned();
    // What pairing gave, and not only what followed it.
    let (first, _) = learns.session().token.as_bound().expect("a bound one");
    learns.stage.there.end_direct_at(&name);
    learns.stage.there.end_token(first.renewal()[1].1);
    learns.stage.there.later(25 * 60 * 60);
    let before = learns.sent_to(&paired);
    learns.client.act(Action::RetryNow);
    let refused = |view: &View| {
        let way = view.way.as_ref();
        way.is_some_and(|way| way.refused == [paired.clone()])
    };
    learns.until("it is refused", refused).await;
    for number in 2..5 {
        learns.hears(number).await;
    }
    assert_eq!(learns.sent_to(&learns.paired), before + 1);
    let near = learns.near.clone();
    learns.over(&near).await;
}

impl Learns {
    /// As many as there may be were learned. The way in use stays the paired one, which alone gives
    /// sessions.
    async fn many(&mut self) -> Vec<(String, Door)> {
        self.says(true);
        let mut doors = Vec::new();
        for _ in 0..crate::routes::MOST_FOUND {
            let door = Door::to(&self.stage.there.machine, true).await;
            doors.push((told_as(&door.origin), door));
        }
        let origins: Vec<String> = doors.iter().map(|(origin, _)| origin.clone()).collect();
        let told: Vec<&str> = origins.iter().map(String::as_str).collect();
        tells(&self.stage.there, &told);
        let order = [self.paired.clone()].into_iter().chain(origins.clone());
        self.client.act(Action::NewOrder(order.collect()));
        self.client.act(Action::Ways(vec![self.route()]));
        self.hears(1).await;
        self.comes("all of them", |one| one.learned().len() == origins.len())
            .await;
        // Each is renewed once after that. If the clock moved while one of them is, that one would be
        // left alone for longer than a test waits.
        let is_renewed = |one: &Self, origin: &String| {
            let all = one.stage.there.redeemed.lock().expect("redeemed");
            all.iter().filter(|(at, _)| at == host(origin)).count() > 1
        };
        self.comes("their first renewals", |one| {
            origins.iter().all(|origin| is_renewed(one, origin))
        })
        .await;
        doors
    }

    /// How many were renewed after this.
    fn renewed_since(&self, then: i64) -> usize {
        let all = self.learned();
        all.iter().filter(|way| way.last > then).count()
    }

    /// Whether the machine has yet to answer one who asks for a session.
    fn asks_still(&self) -> bool {
        let answered = self.stage.there.redeemed.lock().expect("redeemed").len();
        self.stage.times(REDEEMED) > answered
    }

    fn has(&self, origin: &str) -> bool {
        self.learned().iter().any(|way| way.found.origin == origin)
    }
}

/// The computer slept while a session was asked for, so the machine does not take that proof. The
/// session is as good as before, and no other address takes its place.
#[tokio::test]
async fn a_proof_that_comes_too_late_costs_no_address() {
    let mut learns = Learns::new().await;
    let near = learns.near.clone();
    let doors = learns.many().await;
    // Another one is told in their place: it is learned as soon as one of them is let go.
    tells(&learns.stage.there, &[&near]);
    learns.hears(2).await;
    assert!(!learns.has(&near));
    let first = learns.learned()[0].last;
    let at_home = host(&doors[0].0).split(':').next().expect("a name");
    let held = format!("{REDEEMED} at {at_home}");
    learns.stage.there.holds(&held);
    learns.stage.there.later(2 * DAY);
    learns.client.act(Action::RetryNow);
    learns.comes("a renewal", Learns::asks_still).await;
    learns.stage.there.later(DAY);
    learns.stage.there.lets_go(&held);
    // One after the other: it is over once the others are renewed.
    let then = first + 2 * DAY * 1000;
    learns
        .comes("the others", |one| {
            one.renewed_since(then) >= doors.len() - 1
        })
        .await;
    assert!(!learns.has(&near));
    assert_eq!(learns.learned().len(), doors.len());
    learns.nothing_was_mixed();
}

/// A machine whose number at home changes again and again. What is told no longer makes room.
#[tokio::test]
async fn of_very_many_those_go_that_are_told_no_longer() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    let mut learns = Learns::surely(stage, door, near.clone()).await;
    let doors = learns.many().await;
    let still: Vec<&str> = { doors.iter().skip(1) }
        .map(|(origin, _)| origin.as_str())
        .chain([&*near])
        .collect();
    tells(&learns.stage.there, &still);
    learns.hears(2).await;
    learns.comes("the new one", |one| one.has(&near)).await;
    assert!(!learns.has(&doors[0].0));
    assert_eq!(learns.learned().len(), doors.len());
    assert_eq!(learns.stage.times(ENDED), 0);
    learns.nothing_was_mixed();
}

/// Somebody in between can leave out what is good. Only what the machine has ended by itself makes
/// room then.
#[tokio::test]
async fn over_an_unencrypted_address_none_goes_because_it_is_not_told() {
    let mut learns = Learns::new().await;
    let near = learns.near.clone();
    let doors = learns.many().await;
    let before = learns.learned();
    tells(&learns.stage.there, &[&near]);
    for number in 2..5 {
        learns.hears(number).await;
    }
    learns.breaks().await;
    learns.hears(5).await;
    assert_eq!(learns.learned(), before);
    assert_eq!(learns.stage.times(ENDED), 0);

    // One of them is away, and all others are renewed.
    doors[3].1.open.send_replace(false);
    learns.stage.there.later(20 * DAY);
    learns.client.act(Action::RetryNow);
    let first = before[0].last;
    let then = first + 19 * DAY * 1000;
    learns
        .comes("the renewals", |one| {
            one.renewed_since(then) == doors.len() - 1
        })
        .await;
    assert!(!learns.has(&near));
    learns.stage.there.later(12 * DAY);
    learns.client.act(Action::RetryNow);
    learns.comes("the new one", |one| one.has(&near)).await;
    assert!(!learns.has(&doors[3].0));
    assert_eq!(learns.learned().len(), doors.len());
    assert_eq!(learns.stage.times(ENDED), 0);
    learns.nothing_was_mixed();
}

/// What was told over a connection before says nothing any more.
#[tokio::test]
async fn only_what_is_told_over_this_connection_is_learned() {
    let mut learns = Learns::new().await;
    learns.hears(1).await;
    let near = learns.near.clone();
    let view = learns.until("it is shown", |view| !beside(view).is_empty());
    assert_eq!(beside(&view.await), [&*near]);
    *learns.stage.there.endpoints.lock().expect("the addresses") = Some(Value::Null);
    learns.breaks().await;
    learns.says(true);
    for number in 2..5 {
        learns.hears(number).await;
    }
    learns.client.act(Action::RetryNow);
    learns.hears(5).await;
    assert_eq!(learns.stage.times(FOR_A_CODE), 0);
    assert_eq!(learns.sent_to(&near), 0);
    let view = learns.until("the view", |_| true).await;
    assert_eq!(beside(&view), [""; 0]);
}

const TAILNET: &str = "https://desk.tail1234.ts.net";
const ELSEWHERE: &str = "https://files.example.com";

/// Paired at an address that nothing encrypts, or at one that is. A name of Tailscale's leads to the
/// door, and any other to whoever listens there.
async fn names(is_sure: bool, tailscale: bool) -> (Learns, tokio::net::TcpListener) {
    let mut stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let (listener, other) = a_port().await;
    stage.trust = leading(&[host(TAILNET)], &door, tailscale);
    stage.trust.bare = true;
    let there = std::net::SocketAddr::from(([127, 0, 0, 1], other));
    stage.trust.lead(host(ELSEWHERE), &[there]);
    stage.there.encrypts(TAILNET);
    let near = TAILNET.to_owned();
    let learns = match is_sure {
        true => Learns::surely(stage, door, near).await,
        false => Learns::telling(stage, door, near).await,
    };
    tells(&learns.stage.there, &[ELSEWHERE, TAILNET]);
    (learns, listener)
}

#[tokio::test]
async fn what_an_unencrypted_address_tells_is_used_over_tailscale_or_not_at_all() {
    let (mut learns, elsewhere) = names(false, true).await;
    learns.hears(1).await;
    learns.comes("the name", |one| one.has(TAILNET)).await;
    learns.own.open.send_replace(false);
    learns.over(TAILNET).await;
    learns.hears(2).await;
    learns.own.open.send_replace(true);
    assert_eq!(learns.learned().len(), 1);
    assert!(learns.learned()[0].found.held);
    assert!(elsewhere.accept().now_or_never().is_none());
    learns.nothing_was_mixed();

    // Tailscale is off, and the name leads to somebody else.
    let (mut learns, elsewhere) = names(false, false).await;
    let asked = learns.stage.times(DESCRIPTION);
    for number in 1..5 {
        learns.hears(number).await;
        learns.client.act(Action::RetryNow);
    }
    assert_eq!(learns.stage.times(DESCRIPTION), asked);
    assert_eq!(learns.stage.times(FOR_A_CODE), 0);
    assert!(elsewhere.accept().now_or_never().is_none());
}

#[tokio::test]
async fn what_an_encrypted_address_tells_is_used_as_it_is() {
    let (mut learns, elsewhere) = names(true, false).await;
    learns.hears(1).await;
    let called = tokio::time::timeout(PATIENCE, elsewhere.accept()).await;
    drop(called.expect("a call").expect("a line"));
    learns.comes("the name", |one| one.has(TAILNET)).await;
    assert!(!learns.learned()[0].found.held);
}

/// The app tells of the account a moment later, and takes it away again.
#[tokio::test]
async fn an_account_that_comes_late_changes_nothing_of_what_was_learned() {
    let mut learns = Learns::at_home().await;
    let near = learns.near.clone();
    let before = learns.learned();
    learns.stage.sign_in(&learns.account).await;
    let machine = learns.stage.machine(&learns.account).await;
    let ways = vec![learns.route(), Route::over_connect(ACCOUNT, machine)];
    learns.client.act(Action::Ways(ways));
    learns.hears(2).await;
    learns.over(&near).await;
    assert_eq!(learns.stage.times(&asked_for()), 0, "it is not needed");
    learns.account.sign_out();
    learns.client.act(Action::Ways(vec![learns.route()]));
    learns.hears(3).await;
    learns.over(&near).await;
    assert_eq!(learns.learned(), before);
    assert_eq!(learns.stage.times(FOR_A_CODE), 1);
}

#[test]
fn nothing_that_is_written_out_shows_a_token() {
    let one = Learned {
        found: crate::routes::Found {
            origin: "https://studio.example".to_owned(),
            tailscale: false,
            held: false,
            sure: false,
            account_only: false,
        },
        own: "http://192.168.7.2:3773".to_owned(),
        pairing: "a digest".to_owned(),
        last: 0,
        given: None,
        token: "made-up token".into(),
    };
    assert!(!format!("{one:?}").contains("made-up token"));
}
