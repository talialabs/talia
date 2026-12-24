//! A page that was asked for before there was a connection, as after a start of the app.

use rune::Runtime;
use serde_json::Value;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, Server};
use talia_native::{SIZE, scenes};
use talia_native_client::connection::State;
use talia_native_client::issues::Entry;
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, News, Refusal};

use crate::{scene, scene_in, settle};

/// The second server of the window, which is not the one in front.
const FAR: &str = "env-far";

/// Both servers show what the scene shows.
fn two_servers(scene_name: &str) -> Runtime<App> {
    let mut runtime = scene_in("tools", SIZE, || scenes::NOW);
    runtime.update(|app, _| {
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == scene_name)
            .expect("the scene");
        fill(app);
        app.put_aside_scripted(FAR);
        fill(app);
    });
    settle(&mut runtime);
    runtime
}

fn server(runtime: &mut Runtime<App>, far: bool) -> &mut Main {
    let app = &mut runtime.state;
    let main = if far {
        app.scripted_aside(FAR)
    } else {
        app.main_mut()
    };
    main.expect("the server")
}

fn show(main: &mut Main, connection: State) {
    let mut view = main.view.clone();
    view.connection = connection;
    main.show_at_once(view);
}

/// The calls made since `from`: their numbers and methods.
fn calls(main: &Main, from: usize) -> Vec<(u64, &'static str)> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let made = actions[from..].iter();
    made.filter_map(|action| match action {
        Action::Call { number, call } => Some((*number, call.method)),
        _ => None,
    })
    .collect()
}

fn made(main: &Main) -> usize {
    match &main.server {
        Server::Scripted(actions) => actions.len(),
        Server::Live(_) => panic!("a scene has no server"),
    }
}

fn refusals(asked: &[(u64, &'static str)]) -> Vec<Event> {
    (asked.iter())
        .map(|(number, _)| Event::Answered {
            number: *number,
            answer: Err(Refusal {
                tag: NOT_REACHED.into(),
                text: NOT_CONNECTED.into(),
            }),
        })
        .collect()
}

/// Every one of `asked` is refused for want of a connection and the connection opens: in one turn,
/// as the client's news is taken, or with the refusals in a turn before.
fn connect(main: &mut Main, asked: &[(u64, &'static str)], one_turn: bool) {
    let mut events = refusals(asked);
    let mut view = main.view.clone();
    view.connection = State::Connected { failures: 0 };
    if one_turn {
        events = main.hear_refused(&view, events);
    } else {
        for event in std::mem::take(&mut events) {
            main.heard(event);
        }
    }
    main.show_at_once(view);
    for event in events {
        main.heard(event);
    }
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements().into_iter();
    let mut names = elements.filter_map(|one| one.accessible_name);
    names.any(|name| name.contains(words))
}

fn answer_forgetting(main: &mut Main, from: usize) {
    for (number, method) in calls(main, from) {
        if method == "pullRequests.invalidate" {
            let answer = Ok(Value::Null);
            main.heard(Event::Answered { number, answer });
        }
    }
}

/// Opens something on both servers while their first attempts are under way. Each is connected
/// after the other. What it asked and was refused is asked once more; what the client still holds
/// is not asked a second time.
fn asked_again(scene_name: &str, open: impl Fn(&mut Main)) {
    // `Some`: refused, in the turn of the connection or before it. `None`: held by the client.
    for refused in [Some(true), Some(false), None] {
        let mut runtime = two_servers(scene_name);
        let mut asked = Vec::new();
        for far in [false, true] {
            let main = server(&mut runtime, far);
            show(main, State::Connecting { failures: 0 });
            let from = made(main);
            open(main);
            asked.push(calls(main, from));
            assert!(!asked[asked.len() - 1].is_empty(), "nothing was asked");
        }
        settle(&mut runtime);
        for (far, asked) in [false, true].into_iter().zip(asked) {
            let main = server(&mut runtime, far);
            let from = made(main);
            match refused {
                Some(one_turn) => connect(main, &asked, one_turn),
                None => show(main, State::Connected { failures: 0 }),
            }
            // A page that read in vain has the server forget what it kept before it reads again.
            answer_forgetting(main, from);
            let again = calls(main, from);
            for (_, method) in &asked {
                let times = again.iter().filter(|(_, one)| one == method).count();
                let wanted = usize::from(refused.is_some());
                assert_eq!(times, wanted, "{method}, {far} {refused:?}: {again:?}");
            }
            settle(&mut runtime);
        }
        assert!(!says(&runtime, NOT_CONNECTED), "{refused:?}");
    }
}

#[test]
fn restored_issues_beside_the_list_are_read_when_each_server_connects() {
    asked_again("issues", |main| {
        let first: Entry = (main.issues.listing())
            .and_then(|listing| listing.entries.first().cloned())
            .expect("an issue");
        main.select_issue(&first);
    });
}

#[test]
fn restored_pull_requests_beside_the_list_are_read_when_each_server_connects() {
    asked_again("pulls", |main| {
        let first = (main.pulls.groups().iter())
            .flat_map(|group| &group.entries)
            .next()
            .cloned()
            .expect("a pull request");
        main.select_pull(&first);
    });
}

/// The pane of a terminal, measured as its view does it. The server has no shell of it.
fn terminal(main: &mut Main) {
    main.hear_terminals(&serde_json::json!({"type": "snapshot", "terminals": []}));
    main.open_surface(Surface::Terminal("term-1".to_owned()));
    main.terminal_cell("term-1", 8.0, 16.0);
    main.terminal_area("term-1", 480.0, 480.0, 16.0);
}

fn opened(main: &Main, from: usize) -> usize {
    let calls = calls(main, from).into_iter();
    calls.filter(|(_, one)| *one == "terminal.open").count()
}

#[test]
fn restored_terminals_wait_for_their_server() {
    let mut runtime = two_servers("tools");
    for far in [false, true] {
        let main = server(&mut runtime, far);
        show(main, State::Connecting { failures: 0 });
        let from = made(main);
        terminal(main);
        assert_eq!(opened(main, from), 0, "{far}");
    }
    for far in [false, true] {
        let main = server(&mut runtime, far);
        let from = made(main);
        show(main, State::Connected { failures: 0 });
        assert_eq!(opened(main, from), 1, "{far}");
    }
}

#[test]
fn restored_terminal_that_was_not_reached_is_opened_again() {
    let mut runtime = scene("tools");
    let main = server(&mut runtime, false);
    let from = made(main);
    terminal(main);
    let asked: Vec<_> = (calls(main, from).into_iter())
        .filter(|(_, one)| *one == "terminal.open")
        .collect();
    assert_eq!(asked.len(), 1);
    // The connection broke before the client took it.
    let waiting = State::Waiting {
        failures: 1,
        reason: "gone".to_owned(),
    };
    show(main, waiting);
    for event in refusals(&asked) {
        main.heard(event);
    }
    let from = made(main);
    show(main, State::Connected { failures: 0 });
    assert_eq!(opened(main, from), 1);
}

#[test]
fn restored_refusals_of_every_kind_are_heard_before_the_view_that_connects() {
    let mut runtime = scene("tools");
    let main = server(&mut runtime, false);
    show(main, State::Connecting { failures: 0 });
    let refusal = || Refusal {
        tag: NOT_REACHED.into(),
        text: NOT_CONNECTED.into(),
    };
    let other = Event::Streamed {
        number: 9005,
        news: News::Again,
    };
    let heard = vec![
        Event::Answered {
            number: 9001,
            answer: Err(refusal()),
        },
        Event::Access {
            number: 9002,
            answer: Err(refusal()),
        },
        Event::Fetched {
            number: 9003,
            file: Err(refusal()),
        },
        Event::Streamed {
            number: 9004,
            news: News::Ended(Some(refusal())),
        },
        other.clone(),
    ];
    let mut view = main.view.clone();
    view.connection = State::Connected { failures: 0 };
    assert_eq!(main.hear_refused(&view, heard), [other]);
}
