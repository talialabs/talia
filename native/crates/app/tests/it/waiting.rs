//! A settle without a connection waits for one (the web app's "Waiting to sync").

use std::sync::Arc;

use rune::Runtime;
use serde_json::Value;
use talia_native::app::App;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, Refusal, Store, View};
use talia_native_testing::{Home, Server};

use crate::one_list::{pair_both, serve, serve_signed_in, started};
use crate::server::until;
use crate::threads::choose;
use crate::window::{actions, main_of};
use crate::{scene, settle};

const WAITS: &str = "Waiting to sync with its environment";

/// The settles sent so far: the numbers their answers go by, and the whole command.
fn settles(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let mut all = Vec::new();
    for action in actions(runtime) {
        if let Action::Call { number, call } = action
            && call.payload["type"] == "thread.settle"
        {
            all.push((*number, call.payload.clone()));
        }
    }
    all
}

fn told(runtime: &Runtime<App>) -> usize {
    let changes = actions(runtime).iter().filter(|action| {
        matches!(action, Action::Call { call, .. }
            if call.payload["type"].as_str().is_some_and(|kind| kind.contains("settle")))
    });
    changes.count()
}

/// The server's list arrives, or the connection is gone.
fn shown(runtime: &mut Runtime<App>, list: &View, connected: bool) {
    let mut view = list.clone();
    view.connection = if connected {
        Connection::Connected { failures: 0 }
    } else {
        Connection::Waiting {
            failures: 1,
            reason: "The server did not answer".to_owned(),
        }
    };
    runtime.update(|app, _| app.main_mut().expect("a screen").show_at_once(view));
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("a screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn refusal(tag: &str, text: &str) -> Result<Value, Refusal> {
    Err(Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    })
}

/// Whether the thread is shown as waiting, and in which section.
fn row(runtime: &Runtime<App>, id: &str) -> (bool, Section) {
    let row = main_of(runtime).view.shell.thread(id).expect("the thread");
    (row.pending, row.section)
}

fn says(runtime: &Runtime<App>, name: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| one.accessible_name.as_deref() == Some(name))
}

/// The scene without a connection, with `t3` settled by its button.
fn settled_away() -> (Runtime<App>, View, Value) {
    let mut runtime = scene("several");
    let list = main_of(&runtime).view.clone();
    shown(&mut runtime, &list, false);
    runtime.click("t3/card/row-settle");
    settle(&mut runtime);
    let (number, command) = settles(&runtime).last().expect("a settle").clone();
    answer(&mut runtime, number, refusal(NOT_REACHED, NOT_CONNECTED));
    (runtime, list, command)
}

#[test]
fn a_settle_without_a_connection_is_shown_as_waiting_and_sent_once() {
    let (mut runtime, list, command) = settled_away();
    assert_eq!(row(&runtime, "t3"), (true, Section::Settled));
    assert_eq!(main_of(&runtime).notices_said(), []);
    runtime.update(|app, _| app.main_mut().expect("a screen").settled_open = Some(true));
    settle(&mut runtime);
    assert!(says(&runtime, WAITS));
    assert_eq!(settles(&runtime).len(), 1);

    shown(&mut runtime, &list, true);
    shown(&mut runtime, &list, true);
    let all = settles(&runtime);
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].1, command, "the id it was given first");
    answer(&mut runtime, all[1].0, Ok(serde_json::json!({})));
    assert!(!says(&runtime, WAITS));
    shown(&mut runtime, &list, true);
    assert_eq!(settles(&runtime).len(), 2);
}

#[test]
fn undo_takes_a_waiting_settle_back_without_a_word_to_the_server() {
    let (mut runtime, list, _) = settled_away();
    runtime.click("undo-last");
    settle(&mut runtime);
    assert_eq!(row(&runtime, "t3"), (false, Section::Active));
    assert_eq!(
        told(&runtime),
        1,
        "only the settle that found no connection"
    );
    shown(&mut runtime, &list, true);
    assert_eq!(told(&runtime), 1);
    assert_eq!(main_of(&runtime).notices_said(), []);
}

#[test]
fn a_thread_that_changed_in_between_is_left_as_the_server_has_it() {
    let (mut runtime, mut list, _) = settled_away();
    let shell = Arc::make_mut(&mut list.shell);
    let changed = shell.threads.iter_mut().find(|row| row.id == "t3");
    Arc::make_mut(changed.expect("the thread")).seen = "something newer".into();
    shown(&mut runtime, &list, true);
    assert_eq!(row(&runtime, "t3"), (false, Section::Active));
    assert_eq!(settles(&runtime).len(), 1);
}

#[test]
fn a_waiting_settle_the_server_refuses_is_said() {
    let (mut runtime, list, _) = settled_away();
    shown(&mut runtime, &list, true);
    let number = settles(&runtime).last().expect("sent").0;
    answer(&mut runtime, number, refusal("Refused", "It is running."));
    let said = main_of(&runtime).notices_said();
    let titles: Vec<&str> = said.iter().map(|(_, title, _)| title.as_str()).collect();
    assert_eq!(titles, ["Failed to settle thread"]);
    assert_eq!(row(&runtime, "t3"), (false, Section::Active));
}

#[test]
fn what_waits_outlives_the_app_and_is_done_once_on_its_own_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    eprintln!("mark 1");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    eprintln!("mark 2");
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    eprintln!("mark 3");
    let (b, session, link_b) = serve_signed_in(&tokio, &second, "two", "Second thread");
    eprintln!("mark 4");
    let folder = own.path().join("home");
    eprintln!("mark 5");
    let store = Store::in_home(&folder);
    eprintln!("mark 6");
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    eprintln!("mark 7");
    tokio.block_on(b.create_thread(&session, "three", "Third thread"));
    eprintln!("mark 8");
    let ids = [id_a.as_str(), id_b.as_str()];
    eprintln!("mark 9");
    let waits = |runtime: &Runtime<App>, id: &str| {
        of_any(runtime, &ids, id, |row| row.pending) == Some(true)
    };
    eprintln!("mark 10");
    let settled = |runtime: &Runtime<App>, id: &str| {
        of_any(runtime, &ids, id, |row| row.settled) == Some(true)
    };
    eprintln!("mark 11");
    let snoozed = |runtime: &Runtime<App>, id: &str| {
        of_any(runtime, &ids, id, |row| row.snooze.is_some()) == Some(true)
    };
    eprintln!("mark 12");
    let port = b.port();
    eprintln!("mark 13");
    let mut runtime = started(&store);
    eprintln!("mark 14");
    until(&mut runtime, "both servers' threads", |runtime| {
        ["one/card", "two/card", "three/card"]
            .iter()
            .all(|card| runtime.find(card).is_some())
    });
    eprintln!("mark 15");
    tokio.block_on(b.kill());
    eprintln!("mark 16");
    // Pressed until the app has seen that the server is gone.
    runtime.click("two/card/row-settle");
    eprintln!("mark 17");
    until(&mut runtime, "the settle to wait", |runtime| {
        waits(runtime, "two")
    });
    eprintln!("mark 18");
    runtime.click("three/card/row-snooze");
    eprintln!("mark 19");
    settle(&mut runtime);
    eprintln!("mark 20");
    choose(&mut runtime, "In 1 hour");
    eprintln!("mark 21");
    until(&mut runtime, "the snooze to wait", |runtime| {
        waits(runtime, "three")
    });
    eprintln!("mark 22");
    assert!(!waits(&runtime, "one"));
    eprintln!("mark 23");
    drop(runtime);
    eprintln!("mark 24");

    let mut runtime = started(&store);
    eprintln!("mark 25");
    until(&mut runtime, "what waits, after a start", |runtime| {
        waits(runtime, "two") && waits(runtime, "three")
    });
    eprintln!("mark 26");
    assert_eq!(set_aside(&second), Vec::<String>::new());
    eprintln!("mark 27");
    let b = tokio.block_on(Server::start(&second, port));
    eprintln!("mark 28");
    until(&mut runtime, "the server's own answers", |runtime| {
        settled(runtime, "two")
            && snoozed(runtime, "three")
            && !waits(runtime, "two")
            && !waits(runtime, "three")
    });
    eprintln!("mark 29");
    assert!(!settled(&runtime, "one") && !snoozed(&runtime, "one"));
    eprintln!("mark 30");
    drop(runtime);
    eprintln!("mark 31");

    // Another start finds nothing left to send.
    let mut runtime = started(&store);
    eprintln!("mark 32");
    until(&mut runtime, "the server's list", |runtime| {
        settled(runtime, "two") && snoozed(runtime, "three")
    });
    eprintln!("mark 33");
    assert!(!waits(&runtime, "two") && !waits(&runtime, "three"));
    eprintln!("mark 34");
    drop(runtime);
    eprintln!("mark 35");
    let once = ["three thread.snoozed", "two thread.settled"];
    eprintln!("mark 36");
    assert_eq!(set_aside(&second), once);
    eprintln!("mark 37");
    assert_eq!(set_aside(&first), Vec::<String>::new());
    eprintln!("mark 38");
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
    eprintln!("mark 39");
}

/// Every settle and snooze in the server's own history, and what took one back.
fn set_aside(home: &Home) -> Vec<String> {
    const READ: &str = "import sqlite3, sys
for row in sqlite3.connect(sys.argv[1]).execute(\"select stream_id || ' ' || event_type \"
    \"from orchestration_events where event_type in ('thread.settled', 'thread.snoozed', \"
    \"'thread.unsettled', 'thread.unsnoozed') order by 1\"):
    print(row[0])";
    let history = home.path().join("base/userdata/statev2.sqlite");
    let read = std::process::Command::new("python3")
        .args(["-I", "-c", READ])
        .arg(history)
        .output()
        .expect("python3");
    assert!(read.status.success(), "{read:?}");
    let rows = String::from_utf8(read.stdout).expect("text");
    rows.lines().map(str::to_owned).collect()
}

/// The row of a thread, on whichever server's screen has it.
fn of_any<T>(
    runtime: &Runtime<App>,
    servers: &[&str],
    id: &str,
    read: impl Fn(&ThreadRow) -> T,
) -> Option<T> {
    let parked = servers.iter();
    let parked = parked.filter_map(|server| runtime.state.machines.parked(server));
    let mut screens = runtime.state.main().into_iter().chain(parked);
    screens.find_map(|main| main.view.shell.thread(id).map(|row| read(row)))
}
