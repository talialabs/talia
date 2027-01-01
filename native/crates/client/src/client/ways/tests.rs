//! When a better way takes over, against sockets whose other end the test holds.

use tokio::sync::mpsc;

use super::*;
use crate::client::calls::tests::{link, worker};
use crate::connect::Unlearned;
use crate::offline::Keeper;
use crate::routes::Found;
use crate::store::{Direct, Ends, GivenBy, Learned, Store, Token};
use crate::transport::Trust;

const OWN: &str = "http://192.168.1.10:3773";
const TAILNET: &str = "https://desk.example.ts.net";
const FARTHER: &str = "https://desk.example.com";

fn route(saved: &str) -> Route {
    route_to("", saved)
}

fn route_to(environment_id: &str, saved: &str) -> Route {
    let session = Session {
        origin: saved.to_owned(),
        environment_id: environment_id.to_owned(),
        label: String::new(),
        token: "made-up".into(),
    };
    Route::paired(saved, session)
}

async fn landed(saved: &str) -> Landed {
    let (near, _far) = tokio::io::duplex(1 << 10);
    let near: Box<dyn crate::transport::Stream> = Box::new(near);
    let role = tokio_tungstenite::tungstenite::protocol::Role::Client;
    Landed {
        route: route(saved),
        socket: tokio_tungstenite::WebSocketStream::from_raw_socket(near, role, None).await,
        capabilities: serde_json::from_value(json!({})).expect("capabilities"),
        release: None,
        cut: Default::default(),
    }
}

/// Connected over the second of two ways.
fn over_the_second() -> (Worker, mpsc::UnboundedReceiver<Event>) {
    behind(OWN)
}

/// The same, where this is the first.
fn behind(first: &str) -> (Worker, mpsc::UnboundedReceiver<Event>) {
    let (mut worker, _actions, said) = worker();
    assert!(worker.change_ways(vec![route(first), route(FARTHER)]));
    worker.gate.open(route(FARTHER));
    worker.went_over(Some(&Tried::default()), false);
    (worker, said)
}

fn call(number: u64, call: Call) -> Action {
    Action::Call { number, call }
}

#[tokio::test(start_paused = true)]
async fn it_goes_over_to_a_better_way_only_when_nothing_would_be_cut_off() {
    let (mut worker, _said) = over_the_second();
    let (mut link, _server) = link().await;
    let change = Call::change("projects.mutate", json!({"type": "project.delete"}));
    worker.act(&mut link, call(1, change)).await.ok();
    assert!(worker.is_asking(&link));
    worker.take_looked(vec![(OWN.to_owned(), Some(Ok(landed(OWN).await)))]);
    // The request may have been done: it is waited for, and not asked a second time.
    assert!(worker.switch_or_look(&link).is_ok());
    assert_eq!(worker.ways.when(), Some(Instant::now() + STILL_BUSY));
    worker.commands.clear();
    let ended = worker.switch_or_look(&link);
    assert!(matches!(ended, Err(Ended::Switch(next)) if next.route.saved() == OWN));

    // One that waited too long may be dead: the way is tried anew.
    worker.take_looked(vec![(OWN.to_owned(), Some(Ok(landed(OWN).await)))]);
    tokio::time::sleep(KEPT_READY).await;
    assert!(worker.switch_or_look(&link).is_ok());
    assert!(worker.ways.ready.is_none() && worker.ways.looking.is_some());
}

#[tokio::test(start_paused = true)]
async fn whether_the_line_is_quick_is_found_out_anew_with_each_connection() {
    let (mut worker, _said) = over_the_second();
    let quick = |worker: &Worker| {
        let way = worker.publisher.borrow().way.clone();
        way.expect("a way").quick
    };
    worker.answered_after(Duration::from_millis(3));
    assert!(quick(&worker));
    // Its other end is gone, so that it ends at once.
    let next = landed(OWN).await;
    drop(worker.stay(next, None).await);
    assert!(!worker.ways.quick);
    assert!(!quick(&worker));
}

#[tokio::test(start_paused = true)]
async fn a_plain_read_holds_no_better_way_up_and_a_message_does() {
    let (mut worker, _said) = over_the_second();
    let (mut link, _server) = link().await;
    // One that may take minutes. The next connection asks it again.
    let read = Call::read("server.getConfig", json!({}));
    worker.act(&mut link, call(1, read)).await.ok();
    assert_eq!(worker.commands.len(), 1);
    assert!(!worker.is_asking(&link));
    let message = Call::command(json!({"type": "thread.delete", "threadId": "thread"}));
    let message = call(2, message.repeatable());
    worker.act(&mut link, message).await.ok();
    assert!(worker.is_asking(&link));
    worker.commands.pop();
    worker.take_looked(vec![(OWN.to_owned(), Some(Ok(landed(OWN).await)))]);
    let ended = worker.switch_or_look(&link);
    assert!(matches!(ended, Err(Ended::Switch(next)) if next.route.saved() == OWN));
}

#[tokio::test(start_paused = true)]
async fn while_something_is_asked_for_long_a_better_way_is_not_opened_again_and_again() {
    let (mut worker, _said) = over_the_second();
    let (mut link, _server) = link().await;
    let change = Call::change("projects.mutate", json!({"type": "project.delete"}));
    worker.act(&mut link, call(1, change)).await.ok();
    worker.take_looked(vec![(OWN.to_owned(), Some(Ok(landed(OWN).await)))]);
    tokio::time::sleep(KEPT_READY).await;
    assert!(worker.switch_or_look(&link).is_ok());
    assert!(worker.ways.ready.is_none() && worker.ways.looking.is_none());
    assert_eq!(worker.ways.when(), Some(Instant::now() + LOOK_AFTER));
}

#[tokio::test(start_paused = true)]
async fn after_a_sleep_that_only_the_clocks_tell_of_the_ways_are_looked_at_anew() {
    let (mut worker, _said) = over_the_second();
    let ahead = crate::client::wake::tests::wall(&mut worker);
    let (mut link, _server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    worker.take_looked(vec![(OWN.to_owned(), None)]);
    // Nothing is opened for this test.
    let later = Instant::now() + COOL_DOWN;
    worker.ways.cooled.insert(OWN.to_owned(), later);
    ahead.store(3600, std::sync::atomic::Ordering::Relaxed);
    // It ends at once: nobody holds the client.
    let ended = worker.converse(&mut link, &mut incoming).await;
    assert!(matches!(ended, Ended::Closed));
    assert!(worker.ways.silent.is_empty(), "it may be back by now");
}

#[tokio::test(start_paused = true)]
async fn a_better_way_that_stays_away_is_looked_at_less_and_less() {
    let (mut worker, _said) = over_the_second();
    assert_eq!(worker.ways.when(), Some(Instant::now() + LOOK_AFTER));
    let mut waits = Vec::new();
    for _ in 0..6 {
        worker.take_looked(vec![(OWN.to_owned(), None)]);
        let silence = &worker.ways.silent[OWN];
        waits.push(seconds_to(silence.until(LONGEST_SILENCE)) / 60);
        let in_use = seconds_to(silence.until(LONGEST_IN_USE));
        assert_eq!(in_use, LONGEST_IN_USE.as_secs());
    }
    assert_eq!(waits, [2, 4, 8, 16, 30, 30]);
    worker.look();
    assert!(worker.ways.looking.is_none());
    // On another network it may be there at once.
    worker.look_anew();
    assert!(worker.ways.looking.is_some());
}

fn seconds_to(at: Instant) -> u64 {
    at.duration_since(Instant::now()).as_secs()
}

/// How often the better way is looked at within so many minutes, while nobody answers there.
async fn looks(worker: &mut Worker, link: &Link, minutes: u32) -> u32 {
    let first = worker.gate.routes()[0].saved().to_owned();
    let end = Instant::now() + Duration::from_secs(60) * minutes;
    let mut looks = 0;
    while let Some(at) = worker.ways.when().filter(|at| *at <= end) {
        tokio::time::sleep_until(at).await;
        assert!(worker.switch_or_look(link).is_ok());
        // Nothing is opened for this test.
        if worker.ways.looking.take().is_some() {
            looks += 1;
            // As long as it takes to find nobody.
            tokio::time::sleep(crate::routes::CHECK).await;
            worker.looked(vec![(first.clone(), None)], Vec::new());
        }
    }
    looks
}

/// What it costs in data and battery.
#[tokio::test(start_paused = true)]
async fn a_better_way_is_looked_at_every_two_minutes_in_use_and_twice_an_hour_hidden() {
    let (mut worker, _said) = behind(TAILNET);
    let (link, _server) = link().await;
    assert_eq!(looks(&mut worker, &link, 60).await, 30);
    // It was silent for so long that the wait is the longest at once: half an hour, and the rest of
    // the minute.
    worker.ways.hide(true);
    assert_eq!(looks(&mut worker, &link, 120).await, 3);
    worker.ways.hide(false);
    assert_eq!(looks(&mut worker, &link, 10).await, 5);

    let (mut worker, _said) = behind(TAILNET);
    worker.ways.hide(true);
    assert_eq!(looks(&mut worker, &link, 60).await, 5, "the first hour");

    // On the way with Tailscale: an address at home is not asked more often for that.
    let (mut worker, _said) = behind(OWN);
    assert_eq!(looks(&mut worker, &link, 60).await, 5);
}

/// Connected over the last of two or three ways, the account's first.
fn behind_the_account(machine: &Machine, between: Option<&str>) -> Worker {
    let (mut worker, _actions, _said) = worker();
    let account = Route::over_connect(ACCOUNT, machine.clone());
    let to = |saved| route_to(machine.environment_id(), saved);
    let mut others: Vec<Route> = between.into_iter().map(to).collect();
    let farther = to(FARTHER);
    others.push(farther.clone());
    worker.gate = Gate::by(account, others, Trust::default());
    assert!(worker.gate.has(&farther));
    worker.gate.open(farther);
    worker.went_over(Some(&Tried::default()), false);
    worker
}

/// Each try asks the account's service. Counted are the tries, which there were none of before.
#[tokio::test]
async fn the_way_over_the_account_is_tried_as_often_as_another_one_is_looked_at() {
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let random: [fn() -> f64; 2] = [|| 0.0, || 1.0];
    for (hidden, often) in [(false, 30), (true, 5)] {
        for random in random {
            let mut worker = behind_the_account(&machine, None);
            worker.ways.random = Random(random);
            worker.ways.hide(hidden);
            let (link, _server) = link().await;
            let end = Instant::now() + Duration::from_secs(60 * 60);
            let mut tries = 0;
            loop {
                let ways = &worker.ways;
                let next = ways.when().into_iter().chain(ways.try_at).min();
                let Some(at) = next.filter(|at| *at <= end) else {
                    break;
                };
                tokio::time::sleep_until(at).await;
                match worker.ways.try_at.is_some_and(|try_at| try_at <= at) {
                    true => worker.try_account_again(),
                    false => assert!(worker.switch_or_look(&link).is_ok()),
                }
                if worker.ways.trying.take().is_some() {
                    tries += 1;
                    tokio::time::sleep(crate::routes::CHECK).await;
                    worker.account_tried(ACCOUNT.to_owned(), None);
                }
            }
            assert_eq!(tries, often, "{hidden} {}", random());
        }
    }
}

/// After an outage all apps began to count at the same moment.
#[tokio::test]
async fn only_a_try_that_the_clock_makes_is_put_off() {
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let (link, _server) = link().await;
    let random: [(fn() -> f64, u64); 2] = [(|| 0.0, 3), (|| 1.0, 20)];
    for (random, seconds) in random {
        let mut worker = behind_the_account(&machine, Some(TAILNET));
        worker.ways.random = Random(random);
        assert!(worker.switch_or_look(&link).is_ok());
        worker.ways.looking = None;
        worker.looked(vec![(TAILNET.to_owned(), None)], Vec::new());
        assert!(worker.ways.trying.is_none());
        let at = Instant::now() + Duration::from_secs(seconds);
        assert_eq!(worker.ways.try_at, Some(at));
        // Somebody presses before that.
        worker.hears_press();
        worker.look_anew();
        worker.ways.looking = None;
        worker.looked(vec![(TAILNET.to_owned(), None)], Vec::new());
        assert!(worker.ways.trying.is_some() && worker.ways.try_at.is_none());
    }
}

/// Else each return to the window would ask the service.
#[tokio::test]
async fn a_window_that_is_seen_again_does_not_hurry_the_account() {
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let mut worker = behind_the_account(&machine, None);
    worker.look();
    worker.ways.trying = None;
    worker.account_tried(ACCOUNT.to_owned(), None);
    tokio::time::sleep(LOOK_AFTER).await;
    worker.look_if_seen();
    assert!(worker.ways.trying.is_none() && worker.ways.try_at.is_none());
    tokio::time::sleep(LONGEST_IN_USE - LOOK_AFTER).await;
    worker.look_if_seen();
    assert!(worker.ways.trying.is_some());
}

/// It was begun before the person put the ways in another order, signed out, or signed in again.
#[tokio::test]
async fn a_try_that_lands_too_late_is_let_go() {
    let of_two = crate::connect::tests::machine_of_two_sign_ins().await;
    let (_there, machine, signed_in_anew) = of_two;
    let farther = route_to(machine.environment_id(), FARTHER);
    let account = |machine: &Machine| Route::over_connect(ACCOUNT, machine.clone());
    for (ways, is_dropped) in [
        (vec![account(&machine), farther.clone()], false),
        (vec![farther.clone(), account(&machine)], true),
        (vec![farther.clone()], true),
        (vec![account(&signed_in_anew), farther.clone()], true),
    ] {
        let mut worker = behind_the_account(&machine, None);
        let mut came = landed(ACCOUNT).await;
        came.route = account(&machine);
        worker.change_ways(ways);
        worker.account_tried(ACCOUNT.to_owned(), Some(Ok(came)));
        assert_eq!(worker.ways.ready.is_none(), is_dropped);
    }
}

/// It comes before the other way or behind it: one that is there spares the service the question.
#[tokio::test]
async fn the_account_is_tried_only_when_no_other_better_way_is_there() {
    let (_there, machine) = crate::connect::tests::machine().await;
    for is_there in [true, false] {
        let mut worker = behind_the_account(&machine, Some(TAILNET));
        worker.look();
        assert!(worker.ways.looking.take().is_some() && worker.ways.trying.is_none());
        let came = match is_there {
            true => Some(Ok(landed(TAILNET).await)),
            false => None,
        };
        worker.looked(vec![(TAILNET.to_owned(), came)], Vec::new());
        assert_eq!(worker.ways.trying.is_none(), is_there);
        assert_eq!(worker.ways.ready.is_some(), is_there);
    }
}

/// The service can take most of a minute to say nothing.
#[tokio::test]
async fn a_try_of_the_account_that_hangs_holds_nothing_back() {
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let (link, _server) = link().await;
    let mut worker = behind_the_account(&machine, Some(TAILNET));
    worker.look();
    worker.ways.looking = None;
    worker.looked(vec![(TAILNET.to_owned(), None)], Vec::new());
    assert!(worker.ways.trying.is_some());

    tokio::time::sleep(ACCOUNT_GAP).await;
    worker.ways.silent.clear();
    worker.look();
    assert!(worker.ways.looking.take().is_some());
    let tailnet = worker.gate.routes()[1].clone();
    let mut came = landed(TAILNET).await;
    came.route = tailnet.clone();
    worker.looked(vec![(TAILNET.to_owned(), Some(Ok(came)))], Vec::new());
    assert!(worker.ways.trying.is_some(), "it still hangs");
    assert!(matches!(
        worker.switch_or_look(&link),
        Err(Ended::Switch(_))
    ));
    // What it comes to now changes nothing.
    worker.gate.open(tailnet);
    worker.went_over(None, true);
    assert!(worker.ways.trying.is_none());
}

/// Presses, changes of the network and a wake come one after the other.
#[tokio::test]
async fn the_service_has_some_seconds_between_two_tries() {
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let mut worker = behind_the_account(&machine, None);
    let begun = Instant::now();
    worker.look_anew();
    assert!(worker.ways.trying.is_some() && worker.ways.try_at.is_none());
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        worker.hears_press();
        worker.look_anew();
        assert!(worker.ways.trying.is_some(), "it goes on");
        assert_eq!(worker.ways.try_at, Some(begun + ACCOUNT_GAP));
    }
    // It may have failed over the network of before, which says nothing of the one now.
    worker.ways.trying = None;
    worker.account_tried(ACCOUNT.to_owned(), None);
    assert!(worker.ways.silent.is_empty());
    tokio::time::sleep_until(begun + ACCOUNT_GAP).await;
    let again = Instant::now();
    worker.try_account_again();
    assert!(worker.ways.trying.is_some() && worker.ways.try_at.is_none());

    // Also when the last one is over.
    worker.ways.trying = None;
    worker.account_tried(ACCOUNT.to_owned(), None);
    worker.look_anew();
    assert!(worker.ways.trying.is_none());
    assert_eq!(worker.ways.try_at, Some(again + ACCOUNT_GAP));
}

/// It may ask the person each time, so nothing that runs by itself asks it again.
#[tokio::test]
async fn a_keychain_that_refused_is_asked_again_only_at_a_press() {
    let (_there, machine, person) = crate::connect::tests::machine_behind_a_keychain().await;
    assert!(machine.pass().await.is_err());
    let before = person.times();
    assert_eq!(before, 1);
    tokio::time::pause();
    let (link, _server) = link().await;
    let mut worker = behind_the_account(&machine, None);
    for _ in 0..10 {
        tokio::time::sleep(LOOK_AFTER).await;
        assert!(worker.switch_or_look(&link).is_ok());
        assert!(worker.ways.try_at.is_none());
        worker.look_anew();
        assert!(worker.ways.trying.is_none() && worker.ways.try_at.is_none());
    }
    assert_eq!(person.times(), before);

    let presses: [fn(&mut Worker); 2] = [
        |worker| {
            worker.hears_press();
            worker.look_anew();
        },
        |worker| {
            worker.put_in_order(Vec::new());
            worker.look_at_new_ways();
        },
    ];
    for press in presses {
        tokio::time::sleep(ACCOUNT_GAP).await;
        press(&mut worker);
        assert!(worker.ways.trying.is_some());
        // Once.
        let before = person.times();
        let (saved, came) = tried(&mut worker.ways.trying).await;
        assert!(matches!(came, Some(Err(_))));
        worker.account_tried(saved, came);
        assert_eq!(person.times(), before + 1);
        worker.ways.silent.clear();
        tokio::time::sleep(ACCOUNT_GAP).await;
        worker.look_anew();
        assert!(worker.ways.trying.is_none() && worker.ways.try_at.is_none());
    }
}

/// To show the machine again is no press on something that means "try again".
#[tokio::test]
async fn a_server_that_is_shown_again_does_not_ask_the_keychain_again() {
    let (_there, machine, person) = crate::connect::tests::machine_behind_a_keychain().await;
    assert!(machine.pass().await.is_err());
    let account = || Route::over_connect(ACCOUNT, machine.clone());

    // Connected over another way, which goes on being looked past.
    let (mut link, _server) = link().await;
    let mut beside = behind_the_account(&machine, None);
    beside.ways.account_broke(Some(COOL_DOWN));
    beside.act(&mut link, Action::Reach).await.ok();
    assert!(beside.ways.trying.is_none() && beside.ways.broke.is_some());
    assert!(machine.waits_for_a_press());

    // Not connected, and there is no other way: it waits on.
    let (mut worker, actions, _said) = worker();
    worker.gate = Gate::by(account(), Vec::new(), Trust::default());
    let soon = || Some(Instant::now() + Duration::from_millis(50));
    actions.send(Action::Reach).expect("it is there");
    let ended = worker.pause(soon()).await;
    assert!(matches!(ended, Ok(connection::Event::Due)));
    actions.send(Action::Reach).expect("it is there");
    let ended = worker.attempt().await;
    assert!(matches!(ended, Ok(connection::Event::Failed { .. })));
    assert!(machine.waits_for_a_press());
    // One with another way is tried at once.
    let farther = route_to(machine.environment_id(), FARTHER);
    worker.gate = Gate::by(account(), vec![farther], Trust::default());
    actions.send(Action::Reach).expect("it is there");
    assert!(matches!(
        worker.pause(None).await,
        Ok(connection::Event::RetryNow)
    ));
    assert!(machine.waits_for_a_press());

    // The person presses.
    let before = person.times();
    worker.gate = Gate::by(account(), Vec::new(), Trust::default());
    actions.send(Action::RetryNow).expect("it is there");
    assert!(matches!(
        worker.pause(None).await,
        Ok(connection::Event::RetryNow)
    ));
    assert!(!machine.waits_for_a_press());
    assert_eq!(
        person.times(),
        before,
        "the attempt asks, and not the press"
    );
}

/// The same for a way that is opened with this device's key.
#[tokio::test]
async fn a_server_that_is_shown_again_does_not_ask_for_the_key_again() {
    let (_there, key, _person) = crate::connect::tests::device_key_behind_a_keychain().await;
    let session = Session {
        origin: TAILNET.to_owned(),
        environment_id: String::new(),
        label: String::new(),
        token: Token::bound(&"made-up".into(), Ends::Unused),
    };
    let by_key = Route::paired_with(TAILNET, session, Some(&key));
    assert!(by_key.by_key().is_some());
    let (mut worker, actions, _said) = worker();
    worker.gate = Gate::by(by_key.clone(), Vec::new(), Trust::default());
    assert!(!worker.waits_for_a_press(), "nobody was asked");
    assert!(key.known_key().await.is_err());
    assert!(worker.waits_for_a_press());
    actions.send(Action::Reach).expect("it is there");
    let soon = Some(Instant::now() + Duration::from_millis(50));
    let ended = worker.pause(soon).await;
    assert!(matches!(ended, Ok(connection::Event::Due)));
    // Connected.
    let (mut link, _server) = link().await;
    worker.act(&mut link, Action::Reach).await.ok();
    assert!(key.waits_for_a_press());

    // A way that asks for nothing is tried, and the key is left alone.
    worker.gate = Gate::by(by_key.clone(), vec![route(FARTHER)], Trust::default());
    assert!(!worker.waits_for_a_press());
    actions.send(Action::Reach).expect("it is there");
    let ended = worker.pause(None).await;
    assert!(matches!(ended, Ok(connection::Event::RetryNow)));
    assert!(key.waits_for_a_press());

    worker.gate = Gate::by(by_key, Vec::new(), Trust::default());
    actions.send(Action::RetryNow).expect("it is there");
    let ended = worker.pause(None).await;
    assert!(matches!(ended, Ok(connection::Event::RetryNow)));
    assert!(!key.waits_for_a_press(), "the person presses");
}

/// The person has the question before them: another try would only wait behind it.
#[tokio::test]
async fn nothing_is_tried_while_the_keychain_is_asked() {
    let (_there, machine, person) = crate::connect::tests::machine_behind_a_keychain().await;
    person.thinks(true);
    let asks = machine.clone();
    let asks = tokio::spawn(async move { asks.pass().await.is_ok() });
    person.is_asked(1).await;
    let mut worker = behind_the_account(&machine, None);
    worker.hears_press();
    worker.look_anew();
    assert!(worker.ways.trying.is_none() && worker.ways.try_at.is_some());
    worker.try_account_again();
    assert!(worker.ways.trying.is_none() && worker.ways.try_at.is_some());
    person.thinks(false);
    assert!(!asks.await.expect("no panic"));
    worker.try_account_again();
    assert!(worker.ways.trying.is_none() && worker.ways.try_at.is_none());
    assert_eq!(person.times(), 1);
}

/// Each break loses what was under way, however long it held before.
#[tokio::test]
async fn an_account_that_breaks_again_and_again_is_set_aside_for_longer_each_time() {
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let mut worker = behind_the_account(&machine, None);
    worker
        .gate
        .open(Route::over_connect(ACCOUNT, machine.clone()));
    let held = STABLE_AFTER * 2;
    let aside = |worker: &Worker| {
        // Without a connection it goes on being the first.
        assert!(worker.ways.plan(&worker.gate, 0).cooled.is_empty());
        let broke = worker.ways.broke.as_ref().expect("it broke");
        seconds_to(broke.from) / 60
    };
    worker.way_broke(held, 0);
    assert_eq!(aside(&worker), 0, "once is nothing");
    for minutes in [5, 10, 20, 30, 30] {
        tokio::time::sleep(Duration::from_secs(60 * aside(&worker))).await;
        tokio::time::sleep(held).await;
        worker.way_broke(held, 0);
        assert_eq!(aside(&worker), minutes);
    }
    // The account comes back last, and is gone over to when that is over.
    let farther = worker.gate.routes()[1].clone();
    worker.gate.open(farther.clone());
    worker.look();
    assert!(worker.ways.trying.is_none());
    worker.hears_press();
    worker.look();
    assert!(worker.ways.trying.take().is_some());
    worker
        .gate
        .open(Route::over_connect(ACCOUNT, machine.clone()));
    worker.way_broke(held, 0);
    assert_eq!(aside(&worker), 0, "the count begins anew");

    // Twice in a long time is nothing either, and another way is not held to it.
    tokio::time::sleep(BROKE_AGAIN).await;
    worker.way_broke(held, 0);
    assert_eq!(aside(&worker), 0);
    worker.gate.open(farther);
    for _ in 0..3 {
        worker.way_broke(held, 0);
    }
    assert!(worker.ways.cooled.is_empty());
}

/// The machine was away for long and is just starting.
#[tokio::test(start_paused = true)]
async fn one_failure_after_a_long_silence_is_no_reason_to_wait_for_long() {
    let (mut worker, _said) = behind(TAILNET);
    let comes = |worker: &mut Worker, came| {
        worker.take_looked(vec![(TAILNET.to_owned(), came)]);
    };
    let waits = |worker: &Worker| {
        let silence = &worker.ways.silent[TAILNET];
        seconds_to(silence.until(LONGEST_SILENCE)) / 60
    };
    for _ in 0..6 {
        comes(&mut worker, None);
    }
    assert_eq!(waits(&worker), 30);
    comes(&mut worker, Some(Err(Unopened::Failed("starting".into()))));
    assert_eq!(waits(&worker), 2, "the count begins anew");
    for _ in 0..6 {
        comes(&mut worker, Some(Err(Unopened::Failed("starting".into()))));
    }
    tokio::time::sleep(Duration::from_secs(120)).await;
    worker.look();
    assert!(worker.ways.looking.take().is_some());
}

/// Nothing encrypts it, and the person was not asked yet: nobody calls it more often for that.
#[tokio::test]
async fn an_address_that_waits_for_a_yes_keeps_its_long_waits() {
    // By a name nobody can tell that it is at home.
    const NAMED: &str = "http://desk.example.com:3773";
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let (mut worker, _actions, _said) = worker();
    worker.ways.told = Arc::new(FoundWays {
        account: ACCOUNT.to_owned(),
        found: vec![found(NAMED)],
        ..FoundWays::default()
    });
    let account = Route::over_connect(ACCOUNT, machine);
    worker.gate = Gate::by(account.clone(), Vec::new(), Trust::default());
    worker.gate.open(account);
    worker.went_over(Some(&Tried::default()), false);
    let waiting: Vec<_> = { worker.waiting().into_iter() }
        .map(|way| way.saved().to_owned())
        .collect();
    assert_eq!(waiting, [NAMED]);
    for _ in 0..6 {
        worker.take_there(vec![(NAMED.to_owned(), false)]);
    }
    tokio::time::sleep(Duration::from_secs(10 * 60)).await;
    worker.look();
    worker.look_if_seen();
    assert!(worker.ways.looking.is_none());
    tokio::time::sleep(LONGEST_SILENCE).await;
    worker.look();
    assert!(worker.ways.looking.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_window_that_is_seen_again_looks_once_the_last_look_is_a_minute_old() {
    let (mut worker, _said) = behind(TAILNET);
    worker.ways.hide(true);
    for _ in 0..6 {
        worker.take_looked(vec![(TAILNET.to_owned(), None)]);
    }
    worker.ways.hide(false);
    worker.look_if_seen();
    assert!(worker.ways.looking.is_none(), "it was tried just now");
    tokio::time::sleep(LOOK_AFTER).await;
    worker.look_if_seen();
    assert!(worker.ways.looking.take().is_some());
    // Somebody who comes and goes.
    worker.looked(vec![(TAILNET.to_owned(), None)], Vec::new());
    tokio::time::sleep(Duration::from_secs(6)).await;
    worker.look_if_seen();
    assert!(worker.ways.looking.is_none());

    // One that waits for something to end is not thrown away.
    tokio::time::sleep(LOOK_AFTER).await;
    worker.take_looked(vec![(TAILNET.to_owned(), Some(Ok(landed(TAILNET).await)))]);
    worker.look_if_seen();
    assert!(worker.ways.ready.is_some() && worker.ways.looking.is_none());
}

/// Each time it is asked it is sent the sign-in, and it may shut out who comes too often.
#[tokio::test(start_paused = true)]
async fn a_way_that_takes_no_sign_in_is_not_asked_more_often() {
    let (mut worker, _said) = behind(TAILNET);
    for _ in 0..6 {
        let no = Unopened::SignIn("no".into());
        worker.take_looked(vec![(TAILNET.to_owned(), Some(Err(no)))]);
    }
    tokio::time::sleep(LONGEST_IN_USE).await;
    worker.look();
    assert!(worker.ways.looking.is_none());
    worker.look_if_seen();
    assert!(worker.ways.looking.is_none());
}

/// Its numbers come back at this computer, and the system says nothing.
#[tokio::test(start_paused = true)]
async fn tailscale_that_is_back_has_the_better_way_looked_at_but_not_one_that_did_not_hold() {
    let (mut worker, _said) = behind(TAILNET);
    let is_on = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let numbers = Arc::clone(&is_on);
    let set = |on| is_on.store(on, std::sync::atomic::Ordering::Relaxed);
    worker.ways.tailscale.numbers = Box::new(move || {
        let on = numbers.load(std::sync::atomic::Ordering::Relaxed);
        let number = std::net::IpAddr::from([100, 64, 0, 1]);
        on.then_some(number).into_iter().collect()
    });
    worker.went_over(Some(&Tried::default()), false);
    worker.take_looked(vec![(TAILNET.to_owned(), None)]);
    assert_eq!(worker.ways.read_when(), Some(Instant::now() + READ_EVERY));
    // It was on all the while: the fault is at the other end.
    worker.mind_tailscale();
    assert!(worker.ways.looking.is_none());
    set(false);
    worker.mind_tailscale();
    assert!(worker.ways.looking.is_none());
    set(true);
    worker.mind_tailscale();
    assert!(worker.ways.looking.take().is_some());
    // It may not have got through yet: once more, a moment later.
    worker.take_looked(vec![(TAILNET.to_owned(), None)]);
    worker.mind_tailscale();
    assert!(worker.ways.looking.is_none());
    tokio::time::sleep(GETS_THROUGH).await;
    worker.mind_tailscale();
    assert!(worker.ways.looking.take().is_some());
    worker.take_looked(vec![(TAILNET.to_owned(), None)]);
    tokio::time::sleep(GETS_THROUGH).await;
    worker.mind_tailscale();
    assert!(worker.ways.looking.is_none(), "once");

    // Hidden, the look of each minute reads them.
    let (link, _server) = link().await;
    worker.take_looked(vec![(TAILNET.to_owned(), None)]);
    worker.ways.hide(true);
    assert_eq!(worker.ways.read_when(), None);
    set(false);
    assert!(worker.switch_or_look(&link).is_ok());
    set(true);
    assert!(worker.switch_or_look(&link).is_ok());
    assert!(worker.ways.looking.take().is_some());

    let until = Instant::now() + COOL_DOWN;
    worker.ways.cooled.insert(TAILNET.to_owned(), until);
    worker.ways.hide(false);
    set(false);
    worker.mind_tailscale();
    set(true);
    worker.mind_tailscale();
    assert!(worker.ways.looking.is_none(), "it did not hold");
}

const SSH: &str = "http://0123456789abcdef.ssh.invalid";

/// Connected over SSH alone, to a machine that told its address on Tailscale just now. Tailscale is off
/// at this computer.
async fn over_ssh_alone() -> (impl Sized, Worker) {
    let (device, key) = crate::connect::tests::device_key().await;
    let (kept, worker) = over_ssh_with(&key);
    ((device, kept), worker)
}

fn over_ssh_with(key: &crate::connect::DeviceKey) -> (impl Sized + use<>, Worker) {
    tokio::time::pause();
    let session = Session {
        origin: "http://127.0.0.1:9".to_owned(),
        environment_id: String::new(),
        label: String::new(),
        token: "made-up".into(),
    };
    let ssh = Route::paired_with(SSH, session, Some(key));
    let (mut worker, actions, said) = worker();
    let nobody = std::net::SocketAddr::from(([127, 0, 0, 1], 9));
    let trust = Trust::leading(&["desk.example.ts.net"], nobody, &[]);
    worker.gate = Gate::by(ssh.clone(), Vec::new(), trust);
    worker.gate.open(ssh);
    worker.state = State::Connected { failures: 0 };
    worker.ways.pairs = true;
    worker.ways.learning.gives = true;
    worker.went_over(Some(&Tried::default()), false);
    assert_eq!(worker.ways.read_when(), None, "there is nothing better");
    let told = json!([{"httpBaseUrl": TAILNET, "kind": "tailnet"}]);
    let told = json!({"type": "snapshot", "config": {"directEndpoints": told}});
    worker.hear_addresses(&mut [told]);
    ((actions, said), worker)
}

/// What came of asking for a session there.
async fn asked(worker: &mut Worker) {
    let Came::Tended(at, tended) = worker.ways.came().await else {
        panic!("something else came");
    };
    assert_eq!(at, TAILNET);
    assert!(matches!(tended, Tended::Unlearned(Unlearned::Away)));
    worker.take_tended(at, tended);
}

/// There is no way over it yet that could be looked at, as the session for that is had there.
#[tokio::test]
async fn tailscale_that_is_on_has_the_address_asked_that_ssh_told_but_not_one_that_said_no() {
    let (_kept, mut worker) = over_ssh_alone().await;
    let (is_on, on) = tokio::sync::watch::channel(false);
    worker.ways.tailscale.numbers = Box::new(move || {
        let number = std::net::IpAddr::from([100, 64, 0, 1]);
        on.borrow().then_some(number).into_iter().collect()
    });
    let at = |worker: &Worker| worker.ways.learning.when();
    asked(&mut worker).await;
    let later = Some(Instant::now() + LOOK_AFTER * 2);
    assert_eq!(at(&worker), later);
    assert!(worker.ways.read_when().is_some());
    worker.mind_tailscale();
    assert_eq!(at(&worker), later);

    is_on.send_replace(true);
    worker.mind_tailscale();
    assert_eq!(at(&worker), Some(Instant::now()));
    // It may not get through yet: once more, a moment later.
    worker.tend();
    asked(&mut worker).await;
    tokio::time::sleep(GETS_THROUGH).await;
    worker.mind_tailscale();
    assert_eq!(at(&worker), Some(Instant::now()));

    // The machine lets nobody in: that has nothing to do with Tailscale.
    let no = Tended::Unlearned(Unlearned::NotLet);
    worker.take_tended(TAILNET.to_owned(), no);
    let later = at(&worker);
    assert!(later > Some(Instant::now()));
    is_on.send_replace(false);
    worker.mind_tailscale();
    is_on.send_replace(true);
    worker.mind_tailscale();
    worker.tend();
    assert_eq!(at(&worker), later);
    assert_eq!(worker.ways.read_when(), None);
}

/// What SSH gives opens nothing there, and neither an update nor "Add route" nor "Use again" would help.
#[tokio::test]
async fn an_address_for_the_account_alone_is_neither_asked_nor_hinted_at_over_ssh() {
    let (_kept, mut worker) = over_ssh_alone().await;
    let tells = |worker: &mut Worker, account_only: bool| {
        let told =
            json!([{"httpBaseUrl": TAILNET, "kind": "tailnet", "accountOnly": account_only}]);
        let told = json!({"type": "snapshot", "config": {"directEndpoints": told}});
        worker.hear_addresses(&mut [told]);
    };
    for account_only in [true, false] {
        tells(&mut worker, account_only);
        assert_eq!(worker.waits_for_tailscale(), !account_only);
    }
    worker.use_found(TAILNET, false);
    for account_only in [true, false] {
        tells(&mut worker, account_only);
        assert_eq!(worker.ways.told.removed.is_empty(), account_only);
    }
    worker.use_found(TAILNET, true);
    worker.ways.learning.gives = false;
    for account_only in [true, false] {
        tells(&mut worker, account_only);
        assert_eq!(worker.ways.told.older, !account_only);
    }
}

/// It is not at home, so it has the short waits. Removed, nothing asks there.
#[tokio::test]
async fn what_was_given_over_ssh_is_looked_at_as_any_better_way_until_it_is_removed() {
    let (_kept, mut worker) = over_ssh_alone().await;
    asked(&mut worker).await;
    // The session before was refused there.
    worker.note_silent(TAILNET.to_owned(), Why::Refused);
    worker.note_refused(TAILNET.to_owned());
    let giver = worker.gate.active().giver().expect("SSH");
    let learned = Learned {
        found: Found {
            origin: TAILNET.to_owned(),
            tailscale: true,
            held: true,
            sure: true,
            account_only: false,
        },
        own: SSH.to_owned(),
        pairing: giver.pairing(),
        last: 0,
        token: "made-up".into(),
        given: Some(GivenBy {
            session: "the second".to_owned(),
            by: "the first".to_owned(),
        }),
    };
    worker.take_tended(TAILNET.to_owned(), Tended::Learned(Box::new(learned)));
    assert_eq!(saved(&worker), [TAILNET, SSH]);
    assert!(worker.ways.looking.take().is_some(), "another session");
    assert!(worker.ways.refused.is_empty());
    let (link, _server) = link().await;
    assert_eq!(looks(&mut worker, &link, 60).await, 30);

    assert!(worker.use_found(TAILNET, false));
    assert_eq!(saved(&worker), [SSH]);
    // A look from before that comes to its end now.
    let no = Unopened::SignIn("no".into());
    worker.looked(vec![(TAILNET.to_owned(), Some(Err(no)))], Vec::new());
    assert!(worker.ways.refused.is_empty() && worker.ways.silent.is_empty());
    worker.look_at_new_ways();
    worker.look_past_silence();
    worker.look_if_seen();
    assert!(worker.ways.looking.is_none());
    assert_eq!(worker.ways.when(), None);
    assert_eq!(worker.ways.read_when(), None);
}

/// What is opened with this device's key needs the Keychain, which may ask the person each time.
#[tokio::test]
async fn a_key_that_the_keychain_refused_is_wanted_again_only_at_a_press() {
    let (_there, key, person) = crate::connect::tests::device_key_behind_a_keychain().await;
    let (_kept, mut worker) = over_ssh_with(&key);
    asked(&mut worker).await;
    let learned = Learned {
        found: Found {
            origin: TAILNET.to_owned(),
            tailscale: true,
            held: true,
            sure: true,
            account_only: false,
        },
        own: SSH.to_owned(),
        pairing: worker.gate.active().giver().expect("SSH").pairing(),
        last: 0,
        token: "made-up".into(),
        given: None,
    };
    let refuses = || async {
        let asked = person.times();
        assert!(key.known_key().await.is_err());
        assert_eq!(person.times(), asked + 1);
    };
    refuses().await;
    // No session is asked for, and no way that has one is looked at.
    worker.ways.learning.hurry();
    worker.tend();
    assert!(worker.ways.learning.when().is_none() && worker.to_learn().is_empty());
    worker.hears_press();
    assert_eq!(worker.to_learn().len(), 1);

    worker.take_tended(TAILNET.to_owned(), Tended::Learned(Box::new(learned)));
    worker.ways.looking = None;
    refuses().await;
    worker.look_anew();
    assert!(worker.ways.looking.is_none());
    worker.hears_press();
    worker.look_anew();
    assert!(worker.ways.looking.is_some());
}

/// What refused goes on waiting, and what is open already is not thrown away.
#[tokio::test(start_paused = true)]
async fn tailscale_that_is_back_clears_only_what_was_silent() {
    let (mut worker, _said) = behind(TAILNET);
    let no = Unopened::SignIn("no".into());
    worker.take_looked(vec![(TAILNET.to_owned(), Some(Err(no)))]);
    worker.look_past_silence();
    assert!(worker.ways.looking.is_none());

    worker.take_looked(vec![(TAILNET.to_owned(), Some(Ok(landed(TAILNET).await)))]);
    worker.look_past_silence();
    assert!(worker.ways.ready.is_some() && worker.ways.looking.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_way_that_does_not_hold_goes_behind_the_others_for_a_while() {
    let (mut worker, _said) = over_the_second();
    let short = Duration::from_secs(5);
    worker.way_broke(short, 0);
    assert!(
        worker.ways.plan(&worker.gate, 0).cooled.is_empty(),
        "once is nothing"
    );
    worker.way_broke(STABLE_AFTER, 3);
    assert!(
        worker.ways.plan(&worker.gate, 0).cooled.is_empty(),
        "it held"
    );
    worker.way_broke(short, 1);
    assert_eq!(worker.ways.plan(&worker.gate, 0).cooled, [1].into());

    // One that has just taken over is not tried again at once.
    worker.gate.open(route(OWN));
    worker.went_over(None, true);
    worker.way_broke(short, 0);
    assert_eq!(worker.ways.plan(&worker.gate, 0).cooled, [0, 1].into());
    tokio::time::sleep(COOL_DOWN).await;
    assert!(worker.ways.plan(&worker.gate, 0).cooled.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_way_that_worked_last_has_one_turn_before_the_others() {
    let (mut worker, _actions, _said) = worker();
    let first = |worker: &Worker| worker.ways.plan(&worker.gate, 0).first;
    worker.ways.recall(Some(FARTHER.to_owned()));
    // The ways are told of one after the other: an attempt without it does not use it up.
    worker.change_ways(vec![route(OWN)]);
    assert_eq!(first(&worker), None);
    worker.drop_hint();
    worker.change_ways(vec![route(OWN), route(FARTHER)]);
    assert_eq!(first(&worker), Some(1));
    worker.drop_hint();
    assert_eq!(first(&worker), None);

    // Connected over it: those before it are looked at at once, and not after a minute.
    worker.ways.recall(Some(FARTHER.to_owned()));
    worker.gate.open(route(FARTHER));
    worker.went_over(Some(&Tried::default()), false);
    assert!(worker.ways.looking.is_some());
    assert_eq!(first(&worker), None);
}

#[tokio::test(start_paused = true)]
async fn a_new_order_forgets_the_way_that_worked_last() {
    let (mut worker, _actions, _said) = worker();
    worker.change_ways(vec![route(OWN), route(FARTHER)]);
    worker.ways.recall(Some(FARTHER.to_owned()));
    worker.change_ways(vec![route(FARTHER), route(OWN)]);
    assert_eq!(worker.ways.plan(&worker.gate, 0).first, None);
    assert_eq!(worker.ways.remembered, None);

    // Put behind one that the client does not know yet, its own list is the same.
    worker.ways.recall(Some(FARTHER.to_owned()));
    let (mut link, _server) = link().await;
    assert!({ worker.act(&mut link, Action::NewOrder(Vec::new())).await }.is_ok());
    assert_eq!(worker.ways.plan(&worker.gate, 0).first, None);
    assert_eq!(worker.ways.remembered, None);
}

/// Upstream's `reorderRoutes` forgets it whether there is a connection or not. Until the app has gone
/// over, or where it does not get to it, the next start would begin with the way of before.
#[tokio::test]
async fn a_new_order_while_connected_counts_at_the_next_start() {
    const ACCOUNT: &str = "https://0123456789abcdef.connect.invalid";
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("app"));
    let session = Session {
        origin: OWN.to_owned(),
        environment_id: "environment".to_owned(),
        label: "A machine".to_owned(),
        token: "made-up".into(),
    };
    store.save(&session).expect("saved");
    let keeper = || Some(Keeper::new(store.clone(), &session));
    let on_disk = |mut worker: Worker| async move {
        let (done, wait) = std::sync::mpsc::channel();
        worker.keep_now(done);
        // The sender goes once it is written.
        let written = tokio::task::spawn_blocking(move || wait.recv());
        let _ = written.await.expect("no panic");
        worker
    };

    let (mut worker, _actions, _said) = worker();
    worker.kept = keeper();
    worker.change_ways(vec![route(FARTHER), route(OWN), route(ACCOUNT)]);
    worker.gate.open(route(FARTHER));
    worker.state = State::Connected { failures: 0 };
    worker.went_over(Some(&Tried::default()), false);
    let mut worker = on_disk(worker).await;
    let mut next = self::worker().0;
    next.kept = keeper();
    next.show_kept_list().await;
    assert_eq!(next.ways.hint.as_deref(), Some(FARTHER));

    // The account is put first. The app ends before it has gone over.
    worker.change_ways(vec![route(ACCOUNT), route(FARTHER), route(OWN)]);
    assert_eq!(worker.ways.remembered, None);
    drop(on_disk(worker).await);
    let mut next = self::worker().0;
    next.kept = keeper();
    next.show_kept_list().await;
    // The ways are told of one after the other, while an attempt runs.
    next.change_ways(vec![route(FARTHER)]);
    next.change_ways(vec![route(ACCOUNT), route(FARTHER), route(OWN)]);
    let plan = next.ways.plan(&next.gate, 0);
    assert_eq!((plan.first, plan.cooled.len()), (None, 0));
}

/// The app's own sign-in is replaced by one that may do more, while the server is in use.
#[tokio::test(start_paused = true)]
async fn a_way_that_was_paired_anew_goes_over_beside_the_connection() {
    let paired = |token: &str| {
        let session = Session {
            origin: OWN.to_owned(),
            environment_id: String::new(),
            label: String::new(),
            token: token.into(),
        };
        Route::paired(OWN, session)
    };
    let (mut worker, _actions, _said) = worker();
    assert!(worker.change_ways(vec![paired("before")]));
    assert!(!worker.gate.open(paired("before")));
    worker.went_over(Some(&Tried::default()), false);
    let (mut link, _server) = link().await;

    // The connection stays, and the new token is tried beside it.
    let told = worker.act(&mut link, Action::Ways(vec![paired("after")]));
    assert!(told.await.is_ok());
    assert_eq!(worker.gate.at(), Some(1));
    assert!(worker.ways.looking.is_some());
    // Told once more, it is no other.
    assert!(!worker.change_ways(vec![paired("after")]));

    // Where it does not open, the way goes on with the token of before.
    assert!(!worker.gate.open(paired("before")));
    assert_eq!(worker.gate.routes().len(), 2);
    assert!(worker.gate.open(paired("after")), "it is let go");
    assert_eq!(worker.gate.at(), Some(0));
    assert_eq!(worker.gate.routes().len(), 1);
}

/// The addresses that a machine tells itself come and go while it is connected.
#[tokio::test(start_paused = true)]
async fn what_was_held_against_a_way_goes_with_it() {
    const GONE: &str = "http://192.168.1.11:3773";
    let (mut worker, _said) = over_the_second();
    worker.take_looked(vec![(OWN.to_owned(), None), (GONE.to_owned(), None)]);
    let until = Instant::now() + COOL_DOWN;
    worker.ways.cooled.insert(GONE.to_owned(), until);
    worker.ways.forget_gone(&worker.gate);
    assert!(worker.ways.silent.contains_key(OWN) && !worker.ways.silent.contains_key(GONE));
    assert!(worker.ways.cooled.is_empty());

    // Connected over one that is gone: every other one is looked at.
    assert_eq!(worker.places_before(), 1);
    worker.gate.open(route(GONE));
    assert_eq!(worker.places_before(), 2);
}

/// An address that goes and comes back while it is looked at: what the look says of it then is of
/// before, and it is looked at anew at once.
#[tokio::test(start_paused = true)]
async fn a_look_that_is_under_way_says_nothing_of_a_way_that_came_back() {
    let (mut worker, _said) = over_the_second();
    worker.look();
    assert!(worker.ways.looking.is_some());
    let gone = Gate::by(route(FARTHER), Vec::new(), Trust::default());
    worker.ways.forget_gone(&gone);
    assert!(worker.ways.looking.is_none(), "it is given up");
    worker.look();
    let looking = worker.ways.looking.as_ref().expect("a look");
    assert_eq!(looking.at, [OWN]);
    // One that is there all the while goes on.
    worker.ways.forget_gone(&worker.gate);
    assert!(worker.ways.looking.is_some());
}

/// Else an address that the machine tells while others are looked at waits for the next minute.
#[tokio::test(start_paused = true)]
async fn what_comes_during_a_look_is_looked_at_after_it() {
    const NEXT: &str = "http://192.168.1.11:3773";
    let (mut worker, _said) = over_the_second();
    worker.look();
    let ways = vec![route(OWN), route(NEXT), route(FARTHER)];
    worker.gate.change(ways);
    worker.look();
    let at = |worker: &Worker| worker.ways.looking.as_ref().map(|one| one.at.clone());
    assert_eq!(at(&worker), Some(vec![OWN.to_owned()]));
    worker.ways.looking = None;
    worker.looked(vec![(OWN.to_owned(), None)], Vec::new());
    assert_eq!(at(&worker), Some(vec![NEXT.to_owned()]));
    // Nothing is new after that one.
    worker.ways.looking = None;
    worker.looked(vec![(NEXT.to_owned(), None)], Vec::new());
    assert_eq!(at(&worker), None);
}

/// The app's own sign-in is replaced while an address comes: the token of before stays one way.
#[tokio::test(start_paused = true)]
async fn the_ways_the_app_gave_are_each_there_once() {
    let paired = |token: &str| {
        let session = Session {
            origin: OWN.to_owned(),
            environment_id: String::new(),
            label: String::new(),
            token: token.into(),
        };
        Route::paired(OWN, session)
    };
    let (mut worker, _actions, _said) = worker();
    assert!(worker.change_ways(vec![paired("before"), route(FARTHER)]));
    worker.gate.open(paired("before"));
    assert!(worker.change_ways(vec![paired("after"), route(FARTHER)]));
    assert_eq!(worker.gate.routes().len(), 3);
    let own = worker.own_ways();
    let saved: Vec<_> = own.iter().map(Route::saved).collect();
    assert_eq!(saved, [OWN, FARTHER]);
    assert!(!worker.change_ways(own));
}

const ACCOUNT: &str = "https://0123456789abcdef.connect.invalid";

fn found(origin: &str) -> Found {
    Found {
        origin: origin.to_owned(),
        tailscale: false,
        held: false,
        sure: false,
        account_only: false,
    }
}

/// An app from before kept this address at home, to which the person said yes.
fn with_one_from_before() -> Worker {
    let (mut worker, _actions, _said) = worker();
    worker.ways.unencrypted.allowed = true;
    worker.ways.yes = Yes::new(true);
    worker.ways.told = Arc::new(FoundWays {
        account: ACCOUNT.to_owned(),
        found: vec![found(OWN)],
        from_before: true,
        ..FoundWays::default()
    });
    worker
}

fn saved(worker: &Worker) -> Vec<&str> {
    worker.gate.routes().iter().map(Route::saved).collect()
}

/// It has an older talia, or its configuration does not come.
#[tokio::test]
async fn a_machine_that_tells_no_list_is_waited_for_a_minute_and_no_longer() {
    let (_there, machine) = crate::connect::tests::machine().await;
    tokio::time::pause();
    let mut worker = with_one_from_before();
    let account = Route::over_connect(ACCOUNT, machine);
    worker.gate = Gate::by(account.clone(), Vec::new(), Trust::default());
    worker.change_ways(vec![account.clone()]);
    assert_eq!(saved(&worker), [ACCOUNT, OWN]);
    worker.gate.open(account);
    worker.went_over(Some(&Tried::default()), false);
    let (link, _server) = link().await;
    assert_eq!(worker.ways.when(), Some(Instant::now() + LOOK_AFTER));
    worker.look();
    assert!(worker.ways.looking.is_none(), "the list may come");

    tokio::time::sleep(LOOK_AFTER).await;
    assert!(worker.switch_or_look(&link).is_ok());
    assert_eq!(saved(&worker), [OWN, ACCOUNT]);
    assert!(worker.ways.looking.is_some(), "the one at home is tried");
    // The next start waits for the list again, and what is paired until then is not sure either.
    assert!(worker.ways.told.from_before && worker.ways.is_in_doubt(OWN));
}

#[tokio::test(start_paused = true)]
async fn without_the_account_nobody_wakes_for_what_is_in_doubt() {
    let mut worker = with_one_from_before();
    worker.change_ways(vec![route(FARTHER)]);
    worker.gate.open(route(FARTHER));
    worker.went_over(Some(&Tried::default()), false);
    assert_eq!(worker.ways.when(), None);
}

/// Paired while the machine let everybody in there who is paired.
#[tokio::test]
async fn a_pairing_from_before_is_not_used_where_the_account_alone_opens_the_address() {
    let (_there, machine) = crate::connect::tests::machine().await;
    let mut worker = with_one_from_before();
    let told = Arc::make_mut(&mut worker.ways.told);
    (told.from_before, told.paired) = (false, vec![found(OWN)]);
    worker.ways.direct = vec![Direct {
        found: found(OWN),
        link: "made-up".to_owned(),
        token: "made-up".into(),
        expires_at: 0,
        sure: true,
    }];
    let account = Route::over_connect(ACCOUNT, machine);
    worker.gate = Gate::by(account.clone(), Vec::new(), Trust::default());
    worker.change_ways(vec![account.clone()]);
    worker.gate.open(account);
    let by_account = |worker: &Worker| {
        let mut ways = worker.gate.routes().iter();
        let way = ways.find(|way| way.saved() == OWN).expect("the address");
        way.is_opened_by_account()
    };
    assert!(!by_account(&worker));
    for account_only in [true, false] {
        let told = json!([{"httpBaseUrl": OWN, "kind": "lan", "accountOnly": account_only}]);
        let mut events = [json!({"type": "snapshot", "config": {"directEndpoints": told}})];
        worker.hear_addresses(&mut events);
        assert_eq!(by_account(&worker), account_only);
        // It is kept, for when the machine lets it in there again.
        assert!(worker.ways.told.is_paired(OWN));
    }
}

/// Over SSH, and at an address that was given there, the machine does not say that it has one for the
/// devices of the account.
#[tokio::test]
async fn an_address_for_the_account_alone_is_kept_while_another_sign_in_is_in_use() {
    let (_there, machine) = crate::connect::tests::machine().await;
    let (_device, key) = crate::connect::tests::device_key().await;
    let mut worker = with_one_from_before();
    let told = Arc::make_mut(&mut worker.ways.told);
    told.from_before = false;
    told.found[0].account_only = true;
    // A way to another machine would be left out.
    let of = machine.environment_id().to_owned();
    let account = Route::over_connect(ACCOUNT, machine);
    let session = Session {
        origin: TAILNET.to_owned(),
        environment_id: of,
        label: String::new(),
        token: "made-up".into(),
    };
    let other = Route::paired_with(TAILNET, session, Some(&key));
    worker.gate = Gate::by(account.clone(), vec![other.clone()], Trust::default());
    worker.change_ways(vec![other.clone(), account.clone()]);
    assert!(saved(&worker).contains(&OWN));
    let tells_none = |worker: &mut Worker| {
        let none = json!({"type": "snapshot", "config": {"directEndpoints": []}});
        worker.hear_addresses(&mut [none]);
    };
    worker.gate.open(other);
    tells_none(&mut worker);
    assert!(saved(&worker).contains(&OWN));
    // Over the account it says so itself.
    worker.gate.open(account);
    tells_none(&mut worker);
    assert!(!saved(&worker).contains(&OWN));
}

/// What was known of the machine stays after that, and nobody else says that it is different now.
#[tokio::test]
async fn a_sign_in_of_its_own_is_used_again_once_the_account_is_gone() {
    let (_there, machine) = crate::connect::tests::machine().await;
    let (_device, key) = crate::connect::tests::device_key().await;
    let mut worker = with_one_from_before();
    let told = Arc::make_mut(&mut worker.ways.told);
    told.from_before = false;
    told.found[0].account_only = true;
    // A way to another machine would be left out.
    let of = machine.environment_id().to_owned();
    let account = Route::over_connect(ACCOUNT, machine);
    let session = Session {
        origin: "http://127.0.0.1:9".to_owned(),
        environment_id: of,
        label: String::new(),
        token: "made-up".into(),
    };
    let ssh = Route::paired_with(SSH, session, Some(&key));
    worker.ways.learning.ways = vec![Learned {
        found: found(OWN),
        own: SSH.to_owned(),
        pairing: ssh.giver().expect("SSH").pairing(),
        last: 0,
        token: "made-up".into(),
        given: None,
    }];
    worker.gate = Gate::by(ssh.clone(), vec![account.clone()], Trust::default());
    worker.change_ways(vec![ssh.clone(), account]);
    let by_account = |worker: &Worker| {
        let mut ways = worker.gate.routes().iter();
        let way = ways.find(|way| way.saved() == OWN).expect("the address");
        way.is_opened_by_account()
    };
    assert!(by_account(&worker), "the account alone opens it");
    worker.change_ways(vec![ssh]);
    assert!(!by_account(&worker), "signed out");
}

/// The way over the account is another one since.
#[tokio::test]
async fn what_was_paired_over_another_account_does_not_come_back_with_the_list() {
    let (_there, machine) = crate::connect::tests::machine().await;
    let mut worker = with_one_from_before();
    let told = Arc::make_mut(&mut worker.ways.told);
    told.account = "https://fedcba9876543210.connect.invalid".to_owned();
    told.paired = vec![found(OWN)];
    worker.ways.direct = vec![Direct {
        found: found(OWN),
        link: "made-up".to_owned(),
        token: "made-up".into(),
        expires_at: 0,
        sure: false,
    }];
    let account = Route::over_connect(ACCOUNT, machine);
    worker.gate = Gate::by(account.clone(), Vec::new(), Trust::default());
    worker.change_ways(vec![account.clone()]);
    worker.gate.open(account);
    let told = json!([{"httpBaseUrl": OWN, "kind": "lan"}]);
    let mut events = [json!({"type": "snapshot", "config": {"directEndpoints": told}})];
    worker.hear_addresses(&mut events);
    assert_eq!(worker.ways.told.account, ACCOUNT);
    assert!(worker.ways.direct.is_empty() && worker.ways.told.paired.is_empty());
}
