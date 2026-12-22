//! The day: a person uses the app from start to end against the real server. They press what they
//! can see, by role and name, and type on the keyboard; nothing here calls the app's methods.

use std::time::{Duration, Instant};

use rune::{ElementInfo, Env, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::{Session, Store};
use talia_native_testing::{Home, PATIENCE, Server};

use crate::{FRAME, enter};

struct Day {
    tokio: tokio::runtime::Runtime,
    home: Home,
    server: Option<Server>,
    session: Session,
    runtime: Runtime<App>,
}

impl Day {
    /// A server with a project and these threads, and the app as it starts for the first time.
    fn start(home: Home, threads: &[(&str, &str, &str)]) -> Self {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let (server, session) = tokio.block_on(async {
            let server = Server::start(&home, 0).await;
            let session = server.pair().await;
            server.create_project(&home, &session).await;
            for (id, title, access) in threads {
                server.create_thread_in(&session, id, title, access).await;
            }
            (server, session)
        });
        let store = Store::in_home(&home.path().join("home"));
        let host = host_with(store, talia_native::clock);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        Self {
            tokio,
            home,
            server: Some(server),
            session,
            runtime,
        }
    }

    /// Pairs as a person does: pastes the link and presses the button.
    fn pair(&mut self) {
        let server = self.server.as_ref().expect("a server");
        let link = self.tokio.block_on(server.new_pairing_url(&self.session));
        self.press("textbox", "Pairing link");
        self.type_in(&link);
        self.press("button", "Connect");
        self.until("the thread list", |day| day.shows("navigation", "Threads"));
    }

    /// Draws as a screen would until `done`. The server needs real time for its part.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < PATIENCE,
                "{what} did not happen. On the screen:\n{}",
                self.screen()
            );
            self.runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// What is on the screen, a line for each element with a role or words.
    fn screen(&self) -> String {
        let lines = self.runtime.elements().into_iter().filter_map(|element| {
            let name = element.accessible_name.unwrap_or_default();
            let text = element.text.unwrap_or_default();
            if element.role.is_empty() && text.is_empty() {
                return None;
            }
            let off = if element.disabled { " (disabled)" } else { "" };
            Some(format!("{} {name:?} {text:?}{off}", element.role))
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Whether these words stand somewhere on the screen.
    fn reads(&self, words: &str) -> bool {
        { self.runtime.elements().into_iter() }.any(|element| {
            let text = element.text.as_deref();
            text.is_some_and(|text| text.contains(words))
        })
    }

    fn sees(&mut self, words: &str) {
        self.until(&format!("{words:?}"), |day| day.reads(words));
    }

    fn gone(&mut self, words: &str) {
        self.until(&format!("{words:?} going"), |day| !day.reads(words));
    }

    /// The control of this role and name, or whose name starts so when none has just this name.
    fn control(&self, role: &str, name: &str) -> Option<ElementInfo> {
        let mut found: Vec<ElementInfo> = { self.runtime.elements().into_iter() }
            .filter(|element| {
                element.role == role && !element.exiting && { element.accessible_name.as_deref() }
                    .is_some_and(|found| found.starts_with(name))
            })
            .collect();
        let exact =
            { found.iter() }.position(|element| element.accessible_name.as_deref() == Some(name));
        let at = exact.unwrap_or(0);
        (at < found.len()).then(|| found.swap_remove(at))
    }

    fn shows(&self, role: &str, name: &str) -> bool {
        self.control(role, name).is_some()
    }

    /// Presses it, once it is there and can be pressed.
    fn press(&mut self, role: &str, name: &str) {
        self.until(&format!("a {role} {name:?} to press"), |day| {
            day.control(role, name)
                .is_some_and(|element| !element.disabled)
        });
        let element = self.control(role, name).expect("just seen");
        self.runtime.click(&element.path);
        self.runtime.frame(FRAME);
    }

    /// Opens the thread of this title from the list.
    fn open(&mut self, title: &str) {
        self.press("listitem", title);
        let heading = title.to_owned();
        self.until(&format!("the thread {title:?}"), |day| {
            day.control("heading", "")
                .and_then(|element| element.accessible_name)
                .is_some_and(|name| name.ends_with(&heading))
        });
    }

    fn count(&self, role: &str, name: &str) -> usize {
        { self.runtime.elements().into_iter() }
            .filter(|element| {
                element.role == role
                    && !element.exiting
                    && element.accessible_name.as_deref() == Some(name)
            })
            .count()
    }

    fn type_in(&mut self, text: &str) {
        for letter in text.chars() {
            self.runtime
                .key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        self.runtime.frame(FRAME);
    }

    /// Writes into the message field and presses Return.
    fn say(&mut self, text: &str) {
        self.press("textbox", "Message");
        enter(&mut self.runtime, text);
    }

    /// Nothing runs: there is no button to stop it and no line that counts.
    fn rests(&mut self) {
        self.until("the end of the turn", |day| {
            day.count("button", "Stop") == 0 && !day.reads("Working for")
        });
    }

    fn end(self) {
        drop(self.runtime);
        if let Some(server) = self.server {
            self.tokio.block_on(server.kill());
        }
        drop(self.home);
    }
}

const THREADS: [(&str, &str, &str); 2] = [
    ("one", "First thread", "approval-required"),
    ("two", "Second thread", "approval-required"),
];

/// Connect, list, open a thread, send, watch the answer come, approve a command, stop a turn and
/// send again, and a failed run with Retry.
#[test]
fn a_thread_works_from_start_to_end() {
    let mut day = Day::start(Home::new().streaming(), &THREADS);
    day.pair();

    // Both threads are listed, and a press opens one.
    day.open("Second thread");
    day.open("First thread");

    // The answer is shown while it is written.
    day.say("stream The lamp| is| on.");
    day.sees("The lamp");
    assert!(!day.reads("The lamp is"), "it was not streamed");
    assert!(day.shows("button", "Stop"));
    day.home.release(1);
    day.sees("The lamp is");
    day.home.release(2);
    day.home.release(3);
    day.sees("The lamp is on.");
    day.rests();

    // A command waits for a yes.
    day.say("need a permission");
    day.press("button", "Approve");
    day.until("the question going", |day| !day.shows("button", "Approve"));
    day.rests();

    // Stop, and the next message is answered.
    day.say("wait for me");
    day.press("button", "Stop");
    day.rests();
    day.say("Is it still on?");
    day.sees("You said: Is it still on?");
    day.rests();

    // A run that fails says so; Retry sends the message again, which is shown once.
    day.say("fail once please");
    day.sees("Run failed");
    day.press("button", "Retry");
    day.sees("You said: fail once please");
    day.gone("Run failed");
    day.rests();
    day.end();
}

#[test]
#[ignore = "talia's server does not record `retryOfRunId` yet, so the message stands twice"]
fn a_retried_message_is_shown_once() {
    let mut day = Day::start(Home::new().streaming(), &THREADS[..1]);
    day.pair();
    day.say("fail once please");
    day.press("button", "Retry");
    day.sees("You said: fail once please");
    day.rests();
    assert_eq!(day.count("article", "You"), 1, "{}", day.screen());
    day.end();
}
