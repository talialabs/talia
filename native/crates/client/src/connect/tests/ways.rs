//! A machine of the account that this device was also paired with. The address it was paired at is a
//! door to the stand-in that a test opens and shuts, so that it is known what came by which way.

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use super::*;
use crate::Action;
use crate::client::{InUse, View};
use crate::connection::WayOut;
use crate::keys::Shut;
use crate::store::Session;

mod back;
mod found;

const PAIRED: &str = "made-up token of the pairing";
/// The address over the account, as it is saved.
const ACCOUNT: &str = "https://0123456789abcdef.connect.invalid";

/// Passes on what comes to it while it is open. Shut, it hangs up, also on who is inside.
struct Door {
    origin: String,
    open: watch::Sender<bool>,
}

impl Door {
    async fn to(origin: &str, open: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let behind = origin.strip_prefix("http://").expect("plain").to_owned();
        let (open, is_open) = watch::channel(open);
        tokio::spawn(async move {
            while let Ok((mut outside, _)) = listener.accept().await {
                let (behind, mut is_open) = (behind.clone(), is_open.clone());
                if !*is_open.borrow() {
                    continue;
                }
                tokio::spawn(async move {
                    let mut inside = TcpStream::connect(behind).await.expect("the machine");
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut outside, &mut inside) => {}
                        _ = is_open.wait_for(|open| !*open) => {}
                    }
                });
            }
        });
        Self {
            origin: format!("http://127.0.0.1:{port}"),
            open,
        }
    }

    fn paired(&self, token: &str) -> Route {
        let session = Session {
            origin: self.origin.clone(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: token.into(),
        };
        Route::paired(&self.origin, session)
    }
}

/// A client with both ways.
struct Both {
    stage: Stage,
    account: Account,
    door: Door,
    client: Client,
}

impl Both {
    async fn new(open: bool) -> Self {
        let stage = Stage::new().await;
        let door = Door::to(&stage.there.machine, open).await;
        Self::by(stage, door, PAIRED).await
    }

    async fn by(stage: Stage, door: Door, token: &str) -> Self {
        *stage.there.paired.lock().expect("the token") = Some(PAIRED.to_owned());
        let account = stage.signed_in().await;
        let machine = stage.machine(&account).await;
        let others = vec![Route::over_connect(ACCOUNT, machine)];
        let client = Client::start_over(door.paired(token), others, None, || {});
        Self {
            stage,
            account,
            door,
            client: client.expect("a thread"),
        }
    }

    async fn until(&mut self, what: &str, done: impl FnMut(&View) -> bool) -> View {
        let view = tokio::time::timeout(PATIENCE, self.client.until(done)).await;
        view.unwrap_or_else(|_| panic!("not in time: {what}"))
            .expect(what)
    }

    /// The app tells of these ways.
    fn has_ways(&self, own: Route, account: Option<Route>) {
        let ways = [own].into_iter().chain(account).collect();
        self.client.act(Action::Ways(ways));
    }

    /// Waits until it is connected over the way that is saved under this address.
    async fn over(&mut self, saved: &str) -> InUse {
        let over = |view: &View| {
            matches!(view.connection, State::Connected { .. })
                && view.way.as_ref().is_some_and(|way| way.saved == saved)
        };
        self.until(saved, over).await.way.expect("a way")
    }

    /// Nothing that opens the machine at one address was ever sent to the other.
    fn nothing_was_mixed(&self) {
        let signed = self.stage.there.signed.lock().expect("signed").clone();
        let door = self.door.origin.strip_prefix("http://").expect("plain");
        assert!(!signed.is_empty());
        for (host, sent) in signed {
            let own = host == door;
            assert_eq!(sent.contains(PAIRED), own, "{host}");
            assert_eq!(sent.starts_with("DPoP "), !own, "{host}");
        }
    }
}

#[tokio::test]
async fn a_machine_is_reached_over_the_account_while_its_own_address_is_away() {
    let mut both = Both::new(false).await;
    let way = both.over(ACCOUNT).await;
    assert_eq!(way.origin, both.stage.there.machine);

    // It answers there again. What is connected stays so all the while.
    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    let own = both.door.origin.clone();
    let mut broke = false;
    both.until("its own address", |view| {
        broke |= !matches!(view.connection, State::Connected { .. });
        view.way.as_ref().is_some_and(|way| way.saved == own)
    })
    .await;
    assert!(!broke, "the connection ended before the next one was open");

    // And away again.
    both.door.open.send_replace(false);
    both.over(ACCOUNT).await;
    both.nothing_was_mixed();
}

#[tokio::test]
async fn a_machine_keeps_its_own_way_when_the_person_signs_out() {
    let mut both = Both::new(true).await;
    let own = both.door.origin.clone();
    both.over(&own).await;
    // Its own way is the first: the account was not asked for anything.
    assert_eq!(both.stage.times("machine/oauth/token"), 0);
    let sockets = both.stage.times("machine/ws");
    both.account.sign_out();
    both.has_ways(both.door.paired(PAIRED), None);
    let (done, kept) = std::sync::mpsc::channel();
    both.client.act(Action::Keep(done));
    let kept = tokio::task::spawn_blocking(move || kept.recv());
    let _ = kept.await.expect("no panic");
    both.over(&own).await;
    assert_eq!(both.stage.times("machine/ws"), sockets, "it stayed");
}

#[tokio::test]
async fn signed_out_while_over_the_account_it_goes_on_trying_its_own_way() {
    let mut both = Both::new(false).await;
    both.over(ACCOUNT).await;
    both.account.sign_out();
    let away = |view: &View| matches!(view.connection, State::Waiting { .. });
    both.until("the wait for its own way", away).await;
    // The app takes the way away a moment later.
    both.has_ways(both.door.paired(PAIRED), None);
    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    let own = both.door.origin.clone();
    both.over(&own).await;
    both.nothing_was_mixed();
}

#[tokio::test]
async fn taken_out_of_the_account_a_machine_is_still_reached_by_its_own_way() {
    let mut both = Both::new(false).await;
    both.over(ACCOUNT).await;
    let refused = json!({
        "_tag": "RelayEnvironmentConnectNotAuthorizedError", "code": "x", "traceId": "t",
        "reason": "environment_link_not_found",
    });
    let path = format!("/v1/environments/{MACHINE}/connect");
    let instead = &both.stage.there.instead;
    { instead.lock().expect("instead") }.insert(path, (403, refused));
    both.stage.there.end_sessions();
    both.has_ways(both.door.paired(PAIRED), None);
    let away = |view: &View| matches!(view.connection, State::Waiting { .. });
    both.until("the wait for its own way", away).await;
    // With the way over the account, which is refused for good, it is still only a wait.
    let machine = both.stage.machine(&both.account).await;
    let way = Route::over_connect(ACCOUNT, machine);
    both.has_ways(both.door.paired(PAIRED), Some(way));
    let asked = both
        .stage
        .times(&format!("/v1/environments/{MACHINE}/connect"));
    let mut tries = 0;
    both.until("another wait", |view| {
        tries += usize::from(matches!(view.connection, State::Waiting { .. }));
        assert!(!matches!(view.connection, State::Blocked { .. }));
        tries > 1
    })
    .await;
    assert!(
        both.stage
            .times(&format!("/v1/environments/{MACHINE}/connect"))
            >= asked
    );
    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    let own = both.door.origin.clone();
    both.over(&own).await;
}

#[tokio::test]
async fn another_machine_at_its_own_address_is_sent_nothing() {
    let stage = Stage::new().await;
    let other = StandIn::start().await;
    *other.claims.lock().expect("the claim") = Some("environment-9".to_owned());
    *other.paired.lock().expect("the token") = Some(PAIRED.to_owned());
    let door = Door::to(&other.machine, true).await;
    let mut both = Both::by(stage, door, PAIRED).await;
    both.over(ACCOUNT).await;
    // Neither when it is looked at again beside the connection.
    let looked = other.count("machine/.well-known/t3/environment");
    assert_eq!(looked, 1);
    both.client.act(Action::RetryNow);
    let again = async {
        while other.count("machine/.well-known/t3/environment") == looked {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let again = tokio::time::timeout(PATIENCE, again).await;
    again.expect("it is looked at again");
    both.over(ACCOUNT).await;
    assert_eq!(*other.signed.lock().expect("signed"), []);
    assert_eq!(other.count("machine/ws"), 0);
}

#[tokio::test]
async fn a_machine_that_refuses_the_pairing_is_reached_over_the_account() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let own = door.origin.clone();
    let mut both = Both::by(stage, door, "another token").await;
    let way = both.over(ACCOUNT).await;
    assert_eq!(way.refused, [own]);
}

/// A way that is given up while it is in use: the next one is taken, and nothing else changes.
#[tokio::test]
async fn a_way_that_is_taken_away_is_used_no_longer() {
    let mut both = Both::new(false).await;
    both.over(ACCOUNT).await;
    both.door.open.send_replace(true);
    both.has_ways(both.door.paired(PAIRED), None);
    let own = both.door.origin.clone();
    both.over(&own).await;
    both.nothing_was_mixed();
}

/// A machine with two addresses: the first that is taken is used, in whatever order they are put.
#[tokio::test]
async fn it_goes_over_to_what_is_put_first_and_stays_when_another_is_removed() {
    let mut both = Both::new(true).await;
    let own = both.door.origin.clone();
    both.over(&own).await;
    let machine = both.stage.machine(&both.account).await;
    let account = Route::over_connect(ACCOUNT, machine);
    let second = Door::to(&both.stage.there.machine, true).await;
    let third = Door::to(&both.stage.there.machine, true).await;
    let (first, not_taken) = (both.door.paired(PAIRED), third.paired("another token"));
    let act = |both: &Both, ways: &[&Route]| {
        let ways = ways.iter().map(|way| (*way).clone()).collect();
        both.client.act(Action::Ways(ways));
    };
    let two = second.paired(PAIRED);
    let mut broke = false;
    act(&both, &[&not_taken, &two, &first, &account]);
    both.until("what is first and is taken", |view| {
        broke |= !matches!(view.connection, State::Connected { .. });
        view.way
            .as_ref()
            .is_some_and(|way| way.saved == second.origin)
    })
    .await;
    assert!(!broke, "the connection ended before the next one was open");
    let refused = |view: &View| {
        view.way
            .as_ref()
            .is_some_and(|way| way.refused == [third.origin.clone()])
    };
    both.until("that one is not taken", refused).await;

    // One that is not in use goes, and what was said of it.
    let sockets = both.stage.times("machine/ws");
    act(&both, &[&two, &first, &account]);
    both.until("it is gone", |view| {
        view.way.as_ref().is_some_and(|way| way.refused.is_empty())
    })
    .await;
    assert_eq!(both.over(&second.origin).await.saved, second.origin);
    assert_eq!(both.stage.times("machine/ws"), sockets, "it stayed");

    // The one in use goes: the next is taken.
    act(&both, &[&first, &account]);
    both.over(&own).await;
    // What is put first may be the account.
    act(&both, &[&account, &first]);
    both.over(ACCOUNT).await;
}

impl Both {
    /// The app starts anew and remembers that its own address worked last. The account is before it.
    async fn starts_with_the_account_first(&mut self) {
        let own = self.door.origin.clone();
        self.over(&own).await;
        let store = self.stage.store();
        let session = Session {
            origin: self.door.origin.clone(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: PAIRED.into(),
        };
        store.save(&session).expect("saved");
        let own = self.door.paired(PAIRED);
        let kept = Some((&session, store.clone()));
        let client = Client::start_over(own.clone(), Vec::new(), kept, || {});
        self.client = client.expect("a thread");
        self.over(&session.origin).await;
        let written = self.client.keep_now();
        // The sender goes once it is on the disk.
        let on_disk = tokio::task::spawn_blocking(move || written.recv());
        let _ = on_disk.await.expect("no panic");

        let machine = self.stage.machine(&self.account).await;
        let account = Route::over_connect(ACCOUNT, machine);
        let client = Client::start_over(account, vec![own], Some((&session, store)), || {});
        self.client = client.expect("a thread");
    }
}

/// What worked last opens first, and then the order of the person counts.
#[tokio::test]
async fn the_way_that_worked_last_gives_way_to_the_account_that_was_put_first() {
    let mut both = Both::new(true).await;
    both.starts_with_the_account_first().await;
    both.over(ACCOUNT).await;
    both.nothing_was_mixed();
}

/// The account's service is away when the app starts, and there again later.
#[tokio::test]
async fn retry_now_goes_back_to_the_account_that_was_put_first() {
    let mut both = Both::new(true).await;
    let there = Arc::clone(&both.stage.there);
    { there.instead.lock().expect("instead") }.insert(asked_for(), (503, json!({})));
    let machine = both.stage.machine(&both.account).await;
    let account = Route::over_connect(ACCOUNT, machine);
    let others = vec![both.door.paired(PAIRED)];
    let client = Client::start_over(account, others, None, || {});
    both.client = client.expect("a thread");
    let own = both.door.origin.clone();
    both.over(&own).await;
    assert!(there.count(&asked_for()) > 0);
    { there.instead.lock().expect("instead") }.remove(&asked_for());
    both.client.act(Action::RetryNow);
    both.over(ACCOUNT).await;
}

/// The person comes home while the account's service says nothing.
#[tokio::test]
async fn an_account_that_hangs_does_not_hold_up_the_way_home() {
    let mut both = Both::new(false).await;
    let second = Door::to(&both.stage.there.machine, true).await;
    let (home, two) = (both.door.paired(PAIRED), second.paired(PAIRED));
    let client = Client::start_over(home.clone(), vec![two.clone()], None, || {});
    both.client = client.expect("a thread");
    both.over(&second.origin).await;

    let there = Arc::clone(&both.stage.there);
    let machine = both.stage.machine(&both.account).await;
    there.holds(&asked_for());
    let asked = there.count(&asked_for());
    let account = Route::over_connect(ACCOUNT, machine);
    both.client.act(Action::Ways(vec![account, home, two]));
    let hangs = async {
        while there.count(&asked_for()) == asked {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let hangs = tokio::time::timeout(PATIENCE, hangs).await;
    hangs.expect("the account is tried");
    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    let own = both.door.origin.clone();
    both.over(&own).await;
}

/// The account's service is out. The machine lets this device in through its tunnel all the same,
/// as it did at a start.
#[tokio::test]
async fn in_an_outage_it_goes_back_to_the_account_through_the_tunnel() {
    let stage = Stage::new().await;
    for can in [
        &stage.there.outlasts,
        &stage.there.outlasts_by_tunnel,
        &stage.there.finds_out,
    ] {
        can.store(true, Ordering::SeqCst);
    }
    let door = Door::to(&stage.there.machine, false).await;
    let mut both = Both::by(stage, door, PAIRED).await;
    // Once with the service.
    both.over(ACCOUNT).await;
    { both.stage.there.cut.lock().expect("the cuts") }.insert(asked_for());
    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    both.starts_with_the_account_first().await;
    both.over(ACCOUNT).await;
    let without = both.stage.there.outlasting.lock().expect("what was asked");
    assert!(!without.is_empty(), "the machine was asked without it");
}

/// "Add route" while the machine is not reached at its own address.
#[tokio::test]
async fn a_way_that_is_added_is_tried_at_once() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, false).await;
    *stage.there.paired.lock().expect("the token") = Some(PAIRED.to_owned());
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let client = Client::start_over(door.paired(PAIRED), Vec::new(), None, || {});
    let mut both = Both {
        stage,
        account,
        door,
        client: client.expect("a thread"),
    };
    let away = |view: &View| matches!(view.connection, State::Waiting { .. });
    both.until("the wait for its own way", away).await;
    let way = Route::over_connect(ACCOUNT, machine);
    both.has_ways(both.door.paired(PAIRED), Some(way));
    both.over(ACCOUNT).await;
    both.nothing_was_mixed();
}

impl Both {
    /// The Keychain did not give the token of the pairing. `instead`: what the service says when it
    /// is asked for the machine.
    async fn shut(instead: Option<(u16, Value)>) -> Self {
        let stage = Stage::new().await;
        if let Some(instead) = instead {
            let mut all = stage.there.instead.lock().expect("instead");
            all.insert(asked_for(), instead);
        }
        let door = Door::to(&stage.there.machine, true).await;
        *stage.there.paired.lock().expect("the token") = Some(PAIRED.to_owned());
        let account = stage.signed_in().await;
        let machine = stage.machine(&account).await;
        let why = Shut::Blocked(NO_TOKEN.to_owned(), WayOut::None);
        let own = Route::shut(&door.origin, MACHINE, why);
        let others = vec![Route::over_connect(ACCOUNT, machine)];
        let client = Client::start_over(own, others, None, || {});
        Self {
            stage,
            account,
            door,
            client: client.expect("a thread"),
        }
    }
}

const NO_TOKEN: &str = "There is no token.";

fn asked_for() -> String {
    format!("/v1/environments/{MACHINE}/connect")
}

fn has_no_token(view: &View) -> bool {
    matches!(&view.connection, State::Blocked { reason, .. } if reason.words == NO_TOKEN)
}

#[tokio::test]
async fn an_own_way_that_cannot_be_begun_is_taken_once_it_can() {
    let mut both = Both::shut(None).await;
    let way = both.over(ACCOUNT).await;
    assert!(way.refused.is_empty(), "the machine refused nothing");
    let own = both.door.origin.clone();
    let account = both.stage.machine(&both.account).await;
    let account = Route::over_connect(ACCOUNT, account);
    both.has_ways(both.door.paired(PAIRED), Some(account));
    let mut broke = false;
    both.until("its own address", |view| {
        broke |= !matches!(view.connection, State::Connected { .. });
        view.way.as_ref().is_some_and(|way| way.saved == own)
    })
    .await;
    assert!(!broke, "the connection ended before the next one was open");
    both.nothing_was_mixed();
}

#[tokio::test]
async fn without_the_account_an_own_way_that_cannot_be_begun_says_why() {
    let mut both = Both::shut(None).await;
    both.over(ACCOUNT).await;
    both.account.sign_out();
    let why = Shut::Blocked(NO_TOKEN.to_owned(), WayOut::None);
    both.has_ways(Route::shut(&both.door.origin, MACHINE, why), None);
    both.until("why", has_no_token).await;
    let own = both.door.origin.clone();
    both.has_ways(both.door.paired(PAIRED), None);
    both.over(&own).await;
    both.nothing_was_mixed();
}

/// Each connection of a program to a forwarded port would ask the service twice a second.
#[tokio::test]
async fn a_socket_for_which_there_is_no_session_does_not_ask_the_service_again() {
    for status in [502, 530] {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        let route = Route::over_connect(ACCOUNT, stage.machine(&account).await);
        { stage.there.instead.lock().expect("instead") }.insert(asked_for(), (status, json!({})));
        let mut gate = Gate::by(route.clone(), Vec::new(), Trust::default());
        gate.open(route);
        let keys = gate.keys();
        let opened = tokio::time::timeout(PATIENCE, keys.socket_when_connected("/ws", true)).await;
        assert!(opened.expect("an end").is_err(), "{status}");
        assert_eq!(stage.times(&asked_for()), 1, "{status}");
    }
}

/// The service does not answer for a while: that is waited for, whatever is with the own way.
#[tokio::test]
async fn while_the_account_is_away_it_is_tried_again() {
    let mut both = Both::shut(Some((503, json!({})))).await;
    let there = Arc::clone(&both.stage.there);
    for times in 1..=2 {
        both.until("a wait", |view| {
            assert!(!has_no_token(view));
            let waits = matches!(view.connection, State::Waiting { .. });
            waits && there.count(&asked_for()) >= times
        })
        .await;
        if times == 2 {
            { there.instead.lock().expect("instead") }.remove(&asked_for());
        }
        // The wait itself is not sat through.
        both.client.act(Action::RetryNow);
    }
    both.over(ACCOUNT).await;
}
