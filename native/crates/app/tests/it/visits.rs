//! The mark that says a thread was seen, where the server does not take it (finding 284): it is
//! not sent again and again.

use std::cell::Cell;
use std::sync::Arc;

use rune::Runtime;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::window::actions;
use crate::{FRAME, scene_timed, settle};

const DENIED: &str = "EnvironmentAuthorizationError";
const FIRST: &str = "2026-12-22T10:00:00.000Z";
const LATER: &str = "2026-12-22T10:05:00.000Z";

thread_local! {
    static NOW: Cell<Millis> = const { Cell::new(scenes::NOW) };
}

fn clock() -> Millis {
    NOW.get()
}

fn pass(runtime: &mut Runtime<App>, millis: Millis) {
    NOW.set(NOW.get() + millis);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    settle(runtime);
}

/// The window, and the server's side of the visits of the thread `t2`.
struct Server {
    runtime: Runtime<App>,
    answered: usize,
}

impl Server {
    /// `t2` has an answer that nobody has seen, and is opened.
    fn new() -> Self {
        NOW.set(scenes::NOW);
        let mut server = Self {
            runtime: scene_timed("tools", clock),
            answered: 0,
        };
        server.answer_ended(FIRST);
        server.runtime.update(|app, _| {
            app.main_mut().expect("the main screen").open_thread("t2");
        });
        pass(&mut server.runtime, 0);
        server
    }

    fn answer_ended(&mut self, at: &'static str) {
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut shell = (*main.view.shell).clone();
            for row in shell.threads.iter_mut().filter(|row| row.id == "t2") {
                let marks = &mut Arc::make_mut(row).marks;
                marks.updated = at.into();
                marks.completed = Some(at.into());
                marks.visited = None;
            }
            main.view.shell = Arc::new(shell);
        });
        pass(&mut self.runtime, 0);
    }

    fn visits(&self) -> Vec<u64> {
        let calls = actions(&self.runtime).iter();
        calls
            .filter_map(|action| match action {
                Action::Call { number, call }
                    if call.payload["type"] == "thread.visit"
                        && call.payload["threadId"] == "t2" =>
                {
                    Some(*number)
                }
                _ => None,
            })
            .collect()
    }

    /// Time goes by a second at a time, and every visit is turned down.
    fn refuses(&mut self, tag: &str, seconds: u32) -> usize {
        for _ in 0..seconds {
            let visits = self.visits();
            for &number in &visits[self.answered..] {
                let refusal = Refusal {
                    tag: tag.to_owned(),
                    text: "No.".to_owned(),
                };
                let main = self.runtime.state.main_mut().expect("the main screen");
                main.heard(Event::Answered {
                    number,
                    answer: Err(refusal),
                });
            }
            self.answered = visits.len();
            pass(&mut self.runtime, 1_000);
        }
        self.visits().len()
    }

    fn reconnects(&mut self) {
        for state in [
            Connection::Connecting { failures: 1 },
            Connection::Connected { failures: 0 },
        ] {
            self.runtime.update(move |app, _| {
                app.main_mut().expect("the main screen").view.connection = state;
            });
            pass(&mut self.runtime, 1_000);
        }
    }
}

#[test]
fn a_visit_that_may_not_be_told_is_not_told_again_until_another_answer_ends() {
    let mut server = Server::new();
    assert_eq!(server.refuses(DENIED, 60), 1);
    server.answer_ended(LATER);
    assert_eq!(server.refuses(DENIED, 60), 2);
}

#[test]
fn a_visit_that_was_not_taken_goes_once_more_over_a_new_connection() {
    let mut server = Server::new();
    assert_eq!(server.refuses(DENIED, 5), 1);
    server.reconnects();
    assert_eq!(server.refuses(DENIED, 60), 2);
    // One that was lost with the connection goes as well.
    server.answer_ended(LATER);
    assert_eq!(server.refuses(NOT_REACHED, 1), 3);
    server.reconnects();
    assert_eq!(server.visits().len(), 4);
}

#[test]
fn a_visit_that_fails_otherwise_waits_longer_each_time_and_is_left_alone_at_last() {
    let mut server = Server::new();
    // At once, then after 2, 4, 8 and 16 seconds: the next is due after the minute.
    assert_eq!(server.refuses("OrchestrationV2DispatchCommandError", 60), 5);
    assert_eq!(
        server.refuses("OrchestrationV2DispatchCommandError", 240),
        6
    );
}
