//! What the server turns down is not asked for again with every change of the screen.

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event, Follow, News, Refusal, STALLED};

use crate::window::actions;
use crate::{scene, settle};

fn denied() -> Refusal {
    Refusal {
        tag: "EnvironmentAuthorizationError".into(),
        text: "The authenticated token is missing required scope: orchestration:operate.".into(),
    }
}

/// The server says something: the view comes again.
fn heard_again(runtime: &mut Runtime<App>) {
    for _ in 0..3 {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let view = main.view.clone();
            main.show_at_once(view);
        });
        settle(runtime);
    }
}

fn reconnect(runtime: &mut Runtime<App>) {
    for connection in [
        Connection::Connecting { failures: 0 },
        Connection::Connected { failures: 0 },
    ] {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(runtime);
    }
}

fn follows(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Follow)> {
    let found = |action: &Action| match action {
        Action::Follow { number, follow } if follow.method == method => {
            Some((*number, follow.clone()))
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(found).collect()
}

fn ends(runtime: &mut Runtime<App>, number: u64, why: Refusal) {
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .heard(Event::Streamed {
                number,
                news: News::Ended(Some(why)),
            });
    });
}

#[test]
fn a_stream_that_was_refused_is_not_followed_again_until_a_new_connection() {
    for (name, method) in [
        ("environments", "subscribeTerminalMetadata"),
        ("environments", "subscribeDeviceState"),
        ("browser", "subscribePreviewEvents"),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        heard_again(&mut runtime);
        let before = follows(&runtime, method);
        let [(number, follow)] = before.as_slice() else {
            panic!("{method} is followed {} times", before.len());
        };
        let (number, follow) = (*number, follow.clone());
        let stalled = Refusal {
            tag: STALLED.into(),
            text: "The database is locked.".into(),
        };
        ends(&mut runtime, number, stalled);
        heard_again(&mut runtime);
        assert_eq!(
            follows(&runtime, method).len(),
            1,
            "{method} while it waits"
        );

        ends(&mut runtime, number, denied());
        heard_again(&mut runtime);
        assert_eq!(follows(&runtime, method).len(), 1, "{method} refused");

        reconnect(&mut runtime);
        heard_again(&mut runtime);
        assert_eq!(follows(&runtime, method).len(), 2, "{method} once more");
        // What the server fails, the client asks again itself, after longer and longer.
        assert_eq!(follow, Follow::retrying(follow.method, json!({})));
    }
}

#[test]
fn a_load_that_was_refused_is_not_asked_for_with_every_change() {
    let mut runtime = scene("details-load");
    let asked = |runtime: &Runtime<App>| {
        let load = |action: &Action| match action {
            Action::Call { number, call } if call.method == "server.getHostResources" => {
                Some(*number)
            }
            _ => None,
        };
        actions(runtime)
            .iter()
            .filter_map(load)
            .collect::<Vec<u64>>()
    };
    // The scene has answered its first question: a new connection asks anew.
    let answered = asked(&runtime).len();
    reconnect(&mut runtime);
    let before = asked(&runtime);
    assert_eq!(before.len(), answered + 1);
    let number = before[answered];
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .heard(Event::Answered {
                number,
                answer: Err(denied()),
            });
    });
    heard_again(&mut runtime);
    assert_eq!(asked(&runtime).len(), before.len());
}
