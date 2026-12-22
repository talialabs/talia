//! The day: a person uses the app from start to end against the real server. They press what they
//! can see, by role and name, and type on the keyboard; nothing here calls the app's methods.

use std::time::{Duration, Instant};

use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};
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

    /// The control of this role whose name starts so.
    fn control(&self, role: &str, name: &str) -> Option<ElementInfo> {
        { self.runtime.elements().into_iter() }.find(|element| {
            element.role == role
                && !element.exiting
                && element
                    .accessible_name
                    .as_deref()
                    .is_some_and(|found| found.starts_with(name))
        })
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

    /// Writes and presses Return with the key that queues.
    fn queue(&mut self, text: &str) {
        self.press("textbox", "Message");
        self.type_in(text);
        let mut key = KeyEvent::from(Key::Enter);
        key.mods = Mods {
            cmd: true,
            ..Mods::NONE
        };
        self.runtime.key(key);
    }

    /// Nothing runs: there is no button to stop it and no line that counts.
    fn rests(&mut self) {
        self.until("the end of the turn", |day| {
            !day.shows("button", "Stop") && !day.reads("Working for")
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

#[test]
fn look_around() {
    let mut day = Day::start(
        Home::new().streaming(),
        &[("one", "First thread", "approval-required")],
    );
    day.pair();
    day.say("use a tool");
    day.sees("It said hi.");
    day.rests();
    println!("{}", day.screen());
    day.say("stream The lamp | is | on.");
    day.sees("The lamp");
    println!("{}", day.screen());
    day.home.release(1);
    day.sees("is");
    day.home.release(2);
    day.home.release(3);
    day.sees("The lamp is on.");
    day.rests();
    day.say("need a permission");
    day.sees("make");
    println!("{}", day.screen());
    day.end();
}
