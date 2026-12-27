//! Several requests on one connection, to a machine that takes each proof once.

use hyper::StatusCode;
use tokio::sync::Semaphore;

use super::stand_in::PAIRED;
use super::*;
use crate::http::HttpError;
use crate::keys::Keys;
use crate::store::Session;

/// Each new connection asks for this first, so they are counted by it.
const OPENED: &str = "machine/.well-known/t3/environment";
const FILE: &str = "machine/api/file";

/// Asks with the session, as for a page of a thread.
async fn ask(keys: Keys, method: Method) -> Result<StatusCode, HttpError> {
    let request = Request::builder().method(method).uri("/api/file");
    let answer = keys.transfer(PATIENCE, request, Bytes::new(), true).await;
    answer.map(|(status, _)| status)
}

async fn gets(gate: &Gate) {
    let got = ask(gate.keys(), Method::GET).await;
    assert_eq!(got.expect("an answer"), StatusCode::OK);
}

/// The last answer was read to its end.
async fn waits(gate: &Gate) {
    let waiting = async {
        while gate.keys().idle() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waiting = tokio::time::timeout(PATIENCE, waiting).await;
    waiting.expect("a connection waits");
}

/// So much later. The sockets here need the real time between.
async fn later(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

/// The same request waits until the test lets it go on, and its line is cut then if `cut`. Those that
/// come after [`Held::only`] are answered.
struct Held<'a>(&'a StandIn, Arc<Semaphore>);

impl<'a> Held<'a> {
    fn at(there: &'a StandIn, cut: bool) -> Self {
        let held = Arc::new(Semaphore::new(0));
        { there.held.lock().expect("what waits") }.insert(FILE.to_owned(), Arc::clone(&held));
        if cut {
            there.cut.lock().expect("the cuts").insert(FILE.to_owned());
        }
        Self(there, held)
    }

    async fn only(&self, before: usize) {
        let heard = async {
            while self.0.count(FILE) == before {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let heard = tokio::time::timeout(PATIENCE, heard).await;
        heard.expect("it is asked");
        self.0.held.lock().expect("what waits").remove(FILE);
        self.0.cut.lock().expect("the cuts").remove(FILE);
    }
}

/// A machine of the account, where every request carries a proof that is good once.
struct There {
    stage: Stage,
    _account: Account,
    gate: Gate,
}

impl There {
    /// Connected, and one connection waits.
    async fn new() -> Self {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        let machine = stage.machine(&account).await;
        let mut gate = gate(&machine);
        gate.open(gate.routes()[0].clone());
        gets(&gate).await;
        waits(&gate).await;
        Self {
            stage,
            _account: account,
            gate,
        }
    }

    fn opened(&self) -> usize {
        self.stage.times(OPENED)
    }
}

#[tokio::test]
async fn what_is_got_next_needs_no_connection_of_its_own() {
    let there = There::new().await;
    let opened = there.opened();
    for _ in 0..3 {
        gets(&there.gate).await;
        waits(&there.gate).await;
    }
    assert_eq!((there.opened(), there.gate.keys().idle()), (opened, 1));
    // Two at once.
    tokio::join!(gets(&there.gate), gets(&there.gate));
    assert_eq!(there.opened(), opened + 1);
}

#[tokio::test]
async fn a_connection_of_before_is_not_used_after_the_clients_own_is_another() {
    let mut there = There::new().await;
    let opened = there.opened();
    // Lost, and there again.
    there.gate.close();
    assert_eq!(there.gate.keys().idle(), 0);
    let refused = ask(there.gate.keys(), Method::GET).await;
    assert!(matches!(refused, Err(HttpError::NotSent(_))), "{refused:?}");
    there.gate.open(there.gate.routes()[0].clone());
    gets(&there.gate).await;
    assert_eq!(there.opened(), opened + 1);
    waits(&there.gate).await;

    // Over another way at once, with an answer of the one before still to come.
    let held = Held::at(&there.stage.there, false);
    let before = there.stage.times(FILE);
    let asking = tokio::spawn(ask(there.gate.keys(), Method::GET));
    held.only(before).await;
    let session = Session {
        origin: there.stage.there.machine.replace("127.0.0.1", "localhost"),
        environment_id: MACHINE.to_owned(),
        label: "A machine".to_owned(),
        token: PAIRED.into(),
    };
    *there.stage.there.paired.lock().expect("paired") = Some(PAIRED.to_owned());
    let other = Route::paired(&session.origin.clone(), session);
    there.gate.change(vec![other.clone(), there.gate.active()]);
    there.gate.open(other);
    held.1.add_permits(1);
    let got = asking.await.expect("no panic");
    assert_eq!(got.expect("an answer"), StatusCode::OK);
    assert_eq!(there.gate.keys().idle(), 0);
    gets(&there.gate).await;
    assert_eq!(there.opened(), opened + 2);
}

#[tokio::test]
async fn one_that_closes_on_the_next_request_costs_no_error() {
    let there = There::new().await;
    let (opened, before) = (there.opened(), there.stage.times(FILE));
    let held = Held::at(&there.stage.there, true);
    let asking = tokio::spawn(ask(there.gate.keys(), Method::GET));
    held.only(before).await;
    held.1.add_permits(1);
    // With another proof: the machine takes none twice.
    let got = asking.await.expect("no panic");
    assert_eq!(got.expect("an answer"), StatusCode::OK);
    assert_eq!(there.stage.times(FILE), before + 2);
    assert_eq!(there.opened(), opened + 1);
}

#[tokio::test]
async fn one_that_died_without_a_word_costs_a_short_wait() {
    let there = There::new().await;
    let (opened, before) = (there.opened(), there.stage.times(FILE));
    let held = Held::at(&there.stage.there, false);
    let asking = tokio::spawn(ask(there.gate.keys(), Method::GET));
    held.only(before).await;
    later(crate::keys::QUIET).await;
    let got = asking.await.expect("no panic");
    assert_eq!(got.expect("an answer"), StatusCode::OK);
    assert_eq!(there.opened(), opened + 1);
}

#[tokio::test]
async fn one_that_is_only_slow_is_waited_for_when_no_other_can_be_opened() {
    let there = There::new().await;
    let (opened, before) = (there.opened(), there.stage.times(FILE));
    let held = Held::at(&there.stage.there, false);
    let asking = tokio::spawn(ask(there.gate.keys(), Method::GET));
    held.only(before).await;
    let another = Some("environment-9".to_owned());
    *there.stage.there.claims.lock().expect("the claim") = another;
    later(crate::keys::QUIET).await;
    let refused = async {
        while there.opened() == opened {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Until the app has read that it is another server.
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let refused = tokio::time::timeout(PATIENCE, refused).await;
    refused.expect("a new one is tried");
    assert!(!asking.is_finished());
    held.1.add_permits(1);
    let got = asking.await.expect("no panic");
    assert_eq!(got.expect("an answer"), StatusCode::OK);
    assert_eq!(there.stage.times(FILE), before + 1);

    // Unless the client is not connected any more.
    waits(&there.gate).await;
    let held = Held::at(&there.stage.there, false);
    let asking = tokio::spawn(ask(there.gate.keys(), Method::GET));
    held.only(before + 1).await;
    later(crate::keys::QUIET).await;
    there.gate.close();
    let lost = tokio::time::timeout(PATIENCE, asking).await;
    let lost = lost.expect("at once").expect("no panic");
    assert!(matches!(lost, Err(HttpError::NotSent(_))), "{lost:?}");
}

#[tokio::test]
async fn what_changes_something_is_asked_once() {
    let there = There::new().await;
    let (opened, before) = (there.opened(), there.stage.times(FILE));
    let held = Held::at(&there.stage.there, true);
    let asking = tokio::spawn(ask(there.gate.keys(), Method::POST));
    held.only(before).await;
    held.1.add_permits(1);
    let lost = asking.await.expect("no panic");
    assert!(matches!(lost, Err(HttpError::Unreachable(..))), "{lost:?}");
    assert_eq!(there.stage.times(FILE), before + 1);
    assert_eq!(there.opened(), opened + 1);
}

#[tokio::test]
async fn none_waits_for_long_or_through_a_sleep() {
    let there = There::new().await;
    there.gate.clear_idle();
    assert_eq!(there.gate.keys().idle(), 0);

    gets(&there.gate).await;
    waits(&there.gate).await;
    later(Duration::from_secs(61)).await;
    assert_eq!(there.gate.keys().idle(), 0);

    // Used again and again, the server is still asked who it is every few minutes.
    let opened = there.opened();
    for _ in 0..7 {
        gets(&there.gate).await;
        waits(&there.gate).await;
        later(Duration::from_secs(50)).await;
    }
    assert_eq!(there.opened(), opened + 2);
}

impl There {
    /// Connected, and nothing was asked for yet.
    async fn fresh() -> Self {
        let there = Self::new().await;
        there.gate.clear_idle();
        there
    }

    /// So many wait.
    async fn wait(&self, count: usize) {
        let waiting = async {
            while self.gate.keys().idle() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waiting = tokio::time::timeout(PATIENCE, waiting).await;
        waiting.expect("they are opened");
    }
}

#[tokio::test]
async fn two_opened_ahead_take_what_is_got_next() {
    let there = There::fresh().await;
    let (opened, asked) = (there.opened(), there.stage.times(FILE));
    there.gate.keys().connect_ahead();
    // They are still coming, and neither is opened twice.
    there.gate.keys().connect_ahead();
    tokio::join!(gets(&there.gate), gets(&there.gate));
    there.wait(2).await;
    there.gate.keys().connect_ahead();
    tokio::join!(gets(&there.gate), gets(&there.gate));
    there.wait(2).await;
    assert_eq!(there.opened(), opened + 2);
    assert_eq!(there.stage.times(FILE), asked + 4);
}

#[tokio::test]
async fn nothing_is_opened_ahead_while_the_client_is_not_connected() {
    let mut there = There::fresh().await;
    let opened = there.opened();
    there.gate.close();
    there.gate.keys().connect_ahead();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!((there.opened(), there.gate.keys().idle()), (opened, 0));

    // Lost while they are opened: none is kept for the next one.
    there.gate.open(there.gate.routes()[0].clone());
    there.gate.keys().connect_ahead();
    there.gate.close();
    there.gate.open(there.gate.routes()[0].clone());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(there.gate.keys().idle(), 0);
}

#[tokio::test]
async fn another_server_at_the_address_is_not_kept_ahead_and_gets_nothing() {
    let there = There::fresh().await;
    let (opened, asked) = (there.opened(), there.stage.times(FILE));
    let another = Some("environment-9".to_owned());
    *there.stage.there.claims.lock().expect("the claim") = another;
    there.gate.keys().connect_ahead();
    let refused = ask(there.gate.keys(), Method::GET).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(there.opened() > opened + 1);
    assert_eq!(there.gate.keys().idle(), 0);
    assert_eq!(there.stage.times(FILE), asked);
}

#[tokio::test]
async fn one_ahead_that_is_stuck_costs_a_short_wait() {
    let there = There::fresh().await;
    let opened = there.opened();
    let stuck = Arc::new(Semaphore::new(0));
    let held = &there.stage.there.held;
    { held.lock().expect("what waits") }.insert(OPENED.to_owned(), Arc::clone(&stuck));
    there.gate.keys().connect_ahead();
    let tried = async {
        while there.opened() < opened + 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let tried = tokio::time::timeout(PATIENCE, tried).await;
    tried.expect("both are tried");
    held.lock().expect("what waits").remove(OPENED);
    let asking = tokio::spawn(ask(there.gate.keys(), Method::GET));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!asking.is_finished());
    assert_eq!(there.opened(), opened + 2);
    later(crate::keys::QUIET).await;
    let got = asking.await.expect("no panic");
    assert_eq!(got.expect("an answer"), StatusCode::OK);
    assert_eq!(there.opened(), opened + 3);
}
