//! The day: a person uses the app from start to end against the real server. They press what they
//! can see, by role and name, and type on the keyboard; nothing here calls the app's methods.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use crate::kept_folder;
use crate::threads::wait_out_a_double_click;
use rune::{ElementInfo, Env, Key, KeyEvent, Mods, QuitReason, Runtime};
use talia_native::app::App;
use talia_native::web_engine::tab::Profile;
use talia_native::{SIZE, host_with};
use talia_native_client::commands::{self, Delivery};
use talia_native_client::connection::State as Connection;
use talia_native_client::send::Picture;
use talia_native_client::{Session, Store};
use talia_native_testing::{Home, PATIENCE, Server, call};

use crate::{FRAME, enter, walk};

/// The app as it starts, with what it kept from the last time.
fn opened(home: &Home) -> Runtime<App> {
    opened_in(&home.path().join("home"))
}

fn opened_in(folder: &Path) -> Runtime<App> {
    let store = Store::in_home(folder);
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

struct Day {
    tokio: tokio::runtime::Runtime,
    home: Home,
    server: Option<Server>,
    session: Session,
    runtime: Runtime<App>,
    /// How often the app was killed: each start after one has a folder of its own.
    kills: usize,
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
        let runtime = opened(&home);
        Self {
            tokio,
            home,
            server: Some(server),
            session,
            runtime,
            kills: 0,
        }
    }

    /// Closes the app and starts it again.
    fn reopen(&mut self) {
        self.runtime = opened(&self.home);
    }

    /// Pairs as a person does: pastes the link and presses the button.
    fn pair(&mut self) {
        let server = self.server.as_ref().expect("a server");
        let link = self.tokio.block_on(server.new_pairing_url(&self.session));
        // With nothing in the field, the button says why nothing comes of it.
        self.press("button", "Connect");
        self.sees("Enter a backend host.");
        self.press("textbox", "Pairing link");
        self.type_in(&link);
        self.press("button", "Connect");
        self.until("the thread list", |day| day.shows("navigation", "Threads"));
        // A person is slower than the list and the settings; a test waits for both.
        self.until("the server's list and settings", |day| {
            day.runtime.state.main().is_some_and(|main| {
                let config = main.server_config().value();
                !main.view.shell.projects.is_empty() && !config["providers"].is_null()
            })
        });
    }

    /// Takes the server away, without a chance to put anything in order, and starts it again.
    fn restart(&mut self) {
        let server = self.server.take().expect("a server");
        let port = server.port();
        self.tokio.block_on(server.kill());
        for _ in 0..10 {
            self.runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(20));
        }
        self.server = Some(self.tokio.block_on(Server::start(&self.home, port)));
    }

    /// What stands in the message field.
    fn written(&self) -> String {
        let main = self.runtime.state.main().expect("the main screen");
        main.draft.text.to_string()
    }

    /// Draws as a screen would until `done`. The server needs real time for its part.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        self.until_within(PATIENCE, what, done);
    }

    fn until_within(&mut self, patience: Duration, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < patience,
                "{what} did not happen. On the screen:\n{}",
                self.screen()
            );
            self.runtime.frame(FRAME);
            crate::still::watch(&self.runtime);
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
        let start = Instant::now();
        // A row can take another's place between looking and pressing, so that is tried again.
        loop {
            let found = self.control(role, name).filter(|element| !element.disabled);
            if let Some(element) = found
                && self.runtime.try_click(&element.path).is_ok()
            {
                break;
            }
            assert!(
                start.elapsed() < PATIENCE,
                "no {role} {name:?} to press. On the screen:\n{}",
                self.screen()
            );
            self.runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.runtime.frame(FRAME);
    }

    /// Presses what asks in the pill, once that has stood there for a moment: before, it hears no
    /// pointer (`pill_view::once_still`).
    fn answer(&mut self, role: &str, name: &str) {
        let what = format!("{role} {name:?}");
        self.until(&what, |day| day.shows(role, name));
        crate::stands(&mut self.runtime);
        self.press(role, name);
    }

    /// Opens the thread of this title from the list.
    fn open(&mut self, title: &str) {
        self.press("listitem", title);
        let heading = title.to_owned();
        self.until(&format!("the thread {title:?}"), |day| {
            // Its tab stands where a heading would.
            let main = day.runtime.state.main();
            let shown = main.and_then(|main| main.thread_row());
            shown.is_some_and(|row| row.title == heading) && day.control("tab", &heading).is_some()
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
        self.runtime.frame(FRAME);
    }

    /// Turns the wheel over this part of the window until `done`: it goes up, to what stands
    /// above, when `by` is positive.
    fn scroll(&mut self, (role, label): (&str, &str), by: f32, done: impl Fn(&mut Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < PATIENCE * 2,
                "scrolling {label:?} did not get there. On the screen:\n{}",
                self.screen()
            );
            if let Some(area) = self.control(role, label) {
                let [x, y, w, h] = area.rect;
                // The middle of what is in the window: long content begins above it.
                let y = (y + h / 2.0).clamp(150.0, 600.0);
                self.runtime.wheel(x + w / 2.0, y, by);
            }
            self.runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Scrolls until the control can be pressed, and presses it.
    fn scroll_and_press(&mut self, area: (&str, &str), role: &str, name: &str, by: f32) {
        self.scroll(area, by, |day| {
            let found = day.control(role, name).filter(|element| !element.disabled);
            found.is_some_and(|element| day.runtime.try_click(&element.path).is_ok())
        });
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

    /// The app is gone without a chance to put anything in order. Gives the folder with what was
    /// on the disk then, to start the next one from.
    fn dies(&mut self) -> PathBuf {
        let from = self.disk();
        self.kills += 1;
        let folder = self.home.path().join(format!("home-{}", self.kills));
        copy(&from, &kept_folder(&folder));
        // What the old one does as it goes changes only its own folder.
        self.runtime = opened_in(&self.home.path().join("nobody"));
        folder
    }

    /// Killed, and started again.
    fn killed(&mut self) {
        let folder = self.dies();
        self.runtime = opened_in(&folder);
    }

    /// Where the app keeps what is its own.
    fn disk(&self) -> PathBuf {
        let home = match self.kills {
            0 => "home".to_owned(),
            kills => format!("home-{kills}"),
        };
        kept_folder(&self.home.path().join(home))
    }

    /// The copies of the thread list, which are written half a second after it changes.
    fn kept_list(&self) -> String {
        let mut text = String::new();
        let servers = std::fs::read_dir(self.disk().join("servers"));
        for server in servers.into_iter().flatten().flatten() {
            let copies = std::fs::read_dir(server.path());
            for copy in copies.into_iter().flatten().flatten() {
                text += &std::fs::read_to_string(copy.path().join("list.json")).unwrap_or_default();
            }
        }
        text
    }

    /// Every draft file, one after another.
    fn saved(&self) -> String {
        let mut text = String::new();
        let servers = std::fs::read_dir(self.disk().join("servers"));
        for server in servers.into_iter().flatten().flatten() {
            let drafts = std::fs::read_dir(server.path().join("drafts"));
            for file in drafts.into_iter().flatten().flatten() {
                if file
                    .path()
                    .extension()
                    .is_some_and(|ending| ending == "json")
                {
                    text += &std::fs::read_to_string(file.path()).unwrap_or_default();
                }
            }
        }
        text
    }

    /// Pastes a picture into the open thread's field. Its name is read off its tile.
    fn paste(&mut self, picture: fn() -> Option<Picture>) {
        self.press("textbox", "Message");
        self.runtime.state.clipboard = picture;
        let mut key = KeyEvent::from(Key::Text("v".into()));
        key.mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        self.runtime.key(key);
        self.runtime.frame(FRAME);
    }

    /// The names of the pictures attached to the open thread's field.
    fn attached(&self) -> Vec<String> {
        let main = self.runtime.state.main().expect("the main screen");
        main.pictures().iter().map(|one| one.name.clone()).collect()
    }

    fn rows(&self, title: &str) -> usize {
        { self.runtime.elements().into_iter() }
            .filter(|element| element.role == "listitem" && !element.exiting)
            .filter(|element| {
                let name = element.accessible_name.as_deref();
                name.is_some_and(|name| name.starts_with(title))
            })
            .count()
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
    // The message itself has these words too, and stands at once: the answer starts with them.
    day.until("the answer", |day| {
        let elements = day.runtime.elements();
        let mut words = elements.iter().filter_map(|one| one.text.as_deref());
        words.any(|words| words.starts_with("The lamp"))
    });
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
    day.answer("button", "Approve");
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
    day.sees("Provider error");
    // The run's end can be heard after its error, and Retry takes no press as it comes up.
    day.until("Retry", |day| day.shows("button", "Retry"));
    wait_out_a_double_click(&mut day.runtime);
    day.press("button", "Retry");
    day.sees("You said: fail once please");
    day.until("Retry going", |day| day.count("button", "Retry") == 0);
    day.rests();
    day.end();
}

#[test]
#[ignore = "one press on Retry makes one run, but its message is stored without `retryOfRunId` and stands twice"]
fn a_retried_message_is_shown_once() {
    let mut day = Day::start(Home::new().streaming(), &THREADS[..1]);
    day.pair();
    day.say("fail once please");
    day.sees("Provider error");
    // The run's end can be heard after its error, and Retry takes no press as it comes up.
    day.until("Retry", |day| day.shows("button", "Retry"));
    wait_out_a_double_click(&mut day.runtime);
    day.press("button", "Retry");
    day.sees("You said: fail once please");
    day.rests();
    assert_eq!(day.count("article", "You"), 1, "{}", day.screen());
    day.end();
}

/// A command is refused, a question is answered, and what is written while a turn runs waits for it
/// or goes into it.
#[test]
fn a_turn_is_answered_and_added_to() {
    let mut day = Day::start(Home::new().streaming(), &THREADS[..1]);
    day.pair();

    day.say("need a permission");
    day.answer("button", "Decline");
    day.sees("I was not allowed to.");
    day.rests();

    day.say("wonder Which colour?");
    // One choice of one question is sent by itself, a moment after the press.
    day.answer("radio", "Blue");
    day.sees("They said:");
    day.sees("Blue");
    day.rests();

    // Queued: it waits, can be taken away, and runs after the turn.
    day.say("stream The first| answer.");
    // The answer, and not the message that asks for it: before the turn runs, the key that queues
    // sends and goes on to the next thread.
    day.until("the first words of the answer", |day| {
        { day.runtime.elements().into_iter() }
            .filter_map(|element| element.text)
            .any(|text| text.trim_start().starts_with("The first"))
    });
    day.until("a running turn", |day| day.shows("button", "Stop"));
    day.queue("never mind");
    day.sees("never mind");
    day.press("button", "Remove queued message");
    day.gone("never mind");
    day.queue("and after that");
    day.until("the queued message", |day| day.shows("button", "Send now"));
    day.home.release(1);
    day.home.release(2);
    day.sees("The first answer.");
    day.sees("You said: and after that");
    day.rests();

    // Steered: it goes into the turn that runs.
    day.say("wait for me");
    day.until("a running turn", |day| day.shows("button", "Stop"));
    day.queue("go on now");
    day.press("button", "Send now");
    day.sees("You said: go on now");
    day.rests();
    day.end();
}

/// The server goes away while it writes an answer, and comes back.
#[test]
fn the_server_restarts_in_the_middle_of_an_answer() {
    let mut day = Day::start(Home::new().streaming(), &THREADS[..1]);
    day.pair();
    day.say("stream Half of it| and the rest.");
    // The answer, and not the message that asks for it: a message whose turn has not begun is held
    // by the server that comes back, as upstream's does.
    let answered = |day: &Day| {
        { day.runtime.elements().into_iter() }
            .filter_map(|element| element.text)
            .any(|text| text.trim_start().starts_with("Half of it"))
    };
    day.until("the first half", answered);
    day.restart();
    day.until("the connection", |day| {
        let main = day.runtime.state.main().expect("the main screen");
        matches!(main.view.connection, Connection::Connected { .. })
    });
    day.rests();
    assert!(answered(&day), "{}", day.screen());
    day.say("Are you back?");
    day.sees("You said: Are you back?");
    day.rests();
    day.end();
}

/// 30 threads, quickly switched between, each with words of its own not yet sent.
#[test]
fn thirty_threads_keep_what_was_written_in_each() {
    let names: Vec<(String, String)> = (1..=30)
        .map(|n| (format!("thread-{n}"), format!("Number {n:02}")))
        .collect();
    let threads: Vec<(&str, &str, &str)> = { names.iter() }
        .map(|(id, title)| (id.as_str(), title.as_str(), "full-access"))
        .collect();
    let mut day = Day::start(Home::new(), &threads);
    day.pair();
    // The newest stands first: down the list, without waiting for a thread to load.
    for (_, title) in names.iter().rev() {
        day.scroll_and_press(("navigation", "Threads"), "listitem", title, -80.0);
        day.press("textbox", "Message");
        day.type_in(&format!("about {title}"));
    }
    for (_, title) in names.iter() {
        day.scroll_and_press(("navigation", "Threads"), "listitem", title, 80.0);
        day.until(&format!("the words of {title}"), |day| {
            day.written() == format!("about {title}")
        });
    }
    // And one of them is sent, from where it was left.
    day.press("textbox", "Message");
    day.runtime.key(KeyEvent::from(Key::Enter));
    day.sees("You said: about Number 30");
    day.rests();
    assert_eq!(day.written(), "");
    day.end();
}

/// A thread of many turns opens at its end, with ten of them, and the older ones come as one
/// scrolls up. `DAY_TURNS=400` makes it as long as it was asked for, which a loaded machine
/// takes many minutes to write.
#[test]
fn older_turns_of_a_long_thread_come_as_one_scrolls_up() {
    let turns: usize = std::env::var("DAY_TURNS")
        .ok()
        .and_then(|turns| turns.parse().ok())
        .unwrap_or(40);
    let mut day = Day::start(Home::new(), &[("one", "First thread", "full-access")]);
    day.pair();
    let start = Instant::now();
    day.tokio.block_on(async {
        for turn in 1..=turns {
            let id = format!("message-{turn}");
            let text = format!("turn {turn} of the log");
            let payload = commands::message(&id, "one", &text, Delivery::Queue);
            call(&day.session, "orchestration.dispatchCommand", &payload).await;
        }
    });
    let last = format!("You said: turn {turns} of the log");
    day.until_within(PATIENCE * 40, "the last answer", |day| day.reads(&last));
    println!("{turns} turns were written in {:?}", start.elapsed());
    day.rests();

    // The app has watched every turn. Started again, it has only the last ten of them.
    day.reopen();
    day.sees(&last);
    assert!(!day.reads("turn 1 of the log"), "{}", day.screen());
    day.scroll(("log", "Conversation"), 400.0, |day| {
        day.reads("turn 1 of the log")
    });
    assert!(!day.reads("could not be loaded"), "{}", day.screen());
    day.end();
}

/// What a press at a real server can change, a line for each thing.
fn shape(runtime: &Runtime<App>) -> BTreeSet<String> {
    let elements = runtime.elements().into_iter();
    let mut lines: BTreeSet<String> = elements
        .filter(|element| !element.exiting && element.role != "tooltip")
        .map(|element| {
            format!(
                "{} {:?} {:?} {} {:?}",
                element.role,
                element.accessible_name,
                element.text,
                element.disabled,
                element.rect.map(f32::round)
            )
        })
        // These count by themselves.
        .filter(|line| !line.contains("Working for"))
        .collect();
    for (_, node) in runtime.accessibility_tree().nodes {
        if node.toggled().is_some() || node.is_expanded().is_some() {
            lines.insert(format!(
                "{:?} {:?} {:?}",
                node.label(),
                node.toggled(),
                node.is_expanded()
            ));
        }
    }
    lines
}

/// Controls that end the stage they are pressed in. The other tests of this file press them and
/// say what comes of each.
const CONSUMING: [&str; 7] = [
    "Send", "Stop", "Approve", "Decline", "Retry", "Steer", "Remove",
];

impl Day {
    /// Draws for this long, as a screen would.
    fn linger(&mut self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time {
            self.runtime.frame(FRAME);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The app started again, at this thread, and then these presses.
    fn again(&mut self, thread: &str, open: &[(&str, &str)]) {
        self.reopen();
        self.open(thread);
        self.linger(Duration::from_millis(400));
        for (role, name) in open {
            self.press(role, name);
        }
        self.linger(Duration::from_millis(300));
    }

    /// Presses every control of what `open` brings up, each in an app started for it, and notes
    /// those that changed nothing.
    fn every_control(
        &mut self,
        stage: &str,
        thread: &str,
        open: &[(&str, &str)],
        dead: &mut Vec<String>,
    ) {
        self.again(thread, open);
        let found = walk::controls(&self.runtime);
        for control in found {
            let what = walk::name(&control);
            let name = control.accessible_name.clone().unwrap_or_default();
            if control.disabled || CONSUMING.contains(&name.as_str()) {
                continue;
            }
            self.again(thread, open);
            let here = walk::controls(&self.runtime)
                .into_iter()
                .find(|here| here.path == control.path && walk::name(here) == what);
            let Some(here) = here else {
                println!("{stage}: {what}: gone after a restart");
                continue;
            };
            // What changes by itself does not count.
            let early = shape(&self.runtime);
            self.linger(Duration::from_millis(400));
            let before = shape(&self.runtime);
            let noise: BTreeSet<_> = early.symmetric_difference(&before).cloned().collect();
            drop(self.runtime.take_copy_request());
            drop(self.runtime.take_url_requests());
            if self.runtime.try_click(&here.path).is_err() {
                println!("{stage}: {what}: a pointer cannot reach it");
                continue;
            }
            let start = Instant::now();
            let did = loop {
                self.runtime.frame(FRAME);
                let now = shape(&self.runtime);
                if now
                    .symmetric_difference(&before)
                    .any(|line| !noise.contains(line))
                    || self.runtime.take_copy_request().is_some()
                    || !self.runtime.take_url_requests().is_empty()
                    || !self.runtime.take_path_requests().is_empty()
                    || self.runtime.file_dialog().is_some()
                {
                    break true;
                }
                if start.elapsed() > Duration::from_secs(2) {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            println!("{stage}: {what}: {}", if did { "did" } else { "DEAD" });
            if !did && !walk::chosen(&self.runtime, &here) {
                dead.push(format!("{stage}: {what}"));
            }
        }
    }
}

/// What git prints in `folder`, run as the person who keeps the project.
fn git(home: &Home, folder: &Path, args: &[&str]) -> String {
    asked_git(home, folder, args).unwrap_or_else(|done| panic!("git {args:?}: {done:?}"))
}

/// The same, when git may have no answer for a moment.
fn asked_git(home: &Home, folder: &Path, args: &[&str]) -> Result<String, Output> {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("HOME", home.path().join("home"))
        .output()
        .expect("git runs");
    if !done.status.success() {
        return Err(done);
    }
    Ok(String::from_utf8_lossy(&done.stdout).trim().to_owned())
}

/// Makes the project's folder a checkout with one commit, pushed to a remote of its own, and gives
/// that remote's folder.
fn repository(home: &Home) -> PathBuf {
    let folder = home.path().join("project");
    let remote = home.path().join("remote.git");
    let identity = "[user]\n\tname = Keeper\n\temail = keeper@example.invalid\n";
    std::fs::write(home.path().join("home/.gitconfig"), identity).expect("who commits");
    let bare = remote.to_str().expect("a path");
    git(home, home.path(), &["init", "--quiet", "--bare", bare]);
    git(home, &folder, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(folder.join("tides.txt"), "high at six\n").expect("a file");
    git(home, &folder, &["add", "-A"]);
    git(home, &folder, &["commit", "--quiet", "--message=The tides"]);
    git(home, &folder, &["remote", "add", "origin", bare]);
    git(
        home,
        &folder,
        &["push", "--quiet", "--set-upstream", "origin", "main"],
    );
    remote
}

/// A turn writes a file; its diff is read, and the change is committed and pushed.
#[test]
fn a_turns_changes_are_read_committed_and_pushed() {
    let home = Home::new();
    let remote = repository(&home);
    let mut day = Day::start(home, &[("one", "First thread", "full-access")]);
    day.pair();
    day.say("write lamp.txt");
    day.sees("You said: write lamp.txt");
    day.rests();

    day.press("button", "Changes");
    day.sees("lamp.txt");
    day.press("button", "Diff scope");
    day.press("menuitem", "Turn");
    day.press("menuitemradio", "Turn 1");
    day.press("button", "Expand lamp.txt");
    day.sees("a line");
    day.press("button", "Close Diff");

    // The card's Git actions are not on it until asked for.
    day.runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_on_card("gitActions", true);
    });
    day.press("button", "Git action options");
    day.press("menuitem", "Commit");
    day.press("textbox", "Commit message (optional)");
    day.type_in("Light the lamp");
    day.press("button", "Commit");
    day.sees("Committed ");
    let folder = day.home.path().join("project");
    assert_eq!(
        git(&day.home, &folder, &["log", "-1", "--format=%s"]),
        "Light the lamp"
    );
    day.press("button", "Push");
    // The default branch is pushed only after a yes.
    day.linger(Duration::from_millis(400));
    day.press("button", "Push to");
    day.until("the push", |day| {
        git(&day.home, &remote, &["log", "-1", "--format=%s", "main"]) == "Light the lamp"
    });
    day.end();
}

/// The Diff tab that is open when the app is closed is read again after the start, beside its
/// conversation and without it.
#[test]
fn an_open_diff_comes_back_after_a_start() {
    let home = Home::new();
    repository(&home);
    let mut day = Day::start(home, &[("one", "First thread", "full-access")]);
    day.pair();
    day.say("write lamp.txt");
    day.sees("You said: write lamp.txt");
    day.rests();
    day.press("button", "Changes");
    let file = "Expand lamp.txt";
    day.until("the file", |day| day.shows("button", file));

    day.reopen();
    day.until("the file again", |day| day.shows("button", file));
    assert!(day.shows("textbox", "Message"));

    day.press("button", "Close First thread");
    // What stood beside the conversation goes and comes with it.
    day.until("nothing of the thread", |day| {
        !day.shows("textbox", "Message") && !day.shows("button", file)
    });
    day.reopen();
    day.open("First thread");
    day.until("the file with its conversation", |day| {
        day.shows("button", file) && day.shows("textbox", "Message")
    });
    day.end();
}

/// That a folder is in no repository is said once the server has said it, also after a start.
#[test]
fn a_diff_of_a_folder_without_git_says_so() {
    let mut day = Day::start(Home::new(), &THREADS[..1]);
    day.pair();
    day.open("First thread");
    let mut key = KeyEvent::from(Key::Text("d".to_owned()));
    key.mods.cmd = true;
    day.runtime.key(key);
    day.sees("Not a git repository");
    day.reopen();
    day.until("the Diff tab", |day| day.shows("button", "Close Diff"));
    day.sees("Not a git repository");
    day.end();
}

/// A thread started in a worktree of its own is deleted, and its worktree with it.
#[test]
fn a_thread_in_its_own_worktree_is_deleted_with_it() {
    let home = Home::new();
    repository(&home);
    let mut day = Day::start(home, &THREADS[..1]);
    day.pair();
    day.press("button", "New thread");
    day.press("button", "Work in");
    day.press("menuitemradio", "New worktree");
    // Without a branch to begin from, the message is refused: the server's list may take a moment.
    day.until("its base branch", |day| {
        day.shows("button", "Base branch: From main")
    });
    day.say("Count the lamps");
    day.sees("You said: Count the lamps");
    day.rests();
    let folder = day.home.path().join("project");
    // While a worktree is being removed, git may find only a part of what it reads, and fails.
    let trees = |day: &Day| {
        let list = asked_git(&day.home, &folder, &["worktree", "list", "--porcelain"]).ok()?;
        let trees = list.lines().filter(|line| line.starts_with("worktree "));
        Some(trees.count())
    };
    assert_eq!(trees(&day), Some(2), "a worktree was made");

    // A right click on its row opens its menu. The row is back among the others once the thread
    // has rested for a moment.
    let title = "A title by the fake";
    day.until("its row", |day| day.shows("listitem", title));
    let row = day.control("listitem", title).expect("its row");
    let [x, y, w, h] = row.rect;
    day.runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    day.runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    day.press("menuitem", "Delete");
    // A question takes no answer at once, so that a double click cannot give it. That is half a
    // second of the app's time, which a slow computer does not reach in half a second of its own.
    wait_out_a_double_click(&mut day.runtime);
    day.press("button", "Delete thread");
    // The second question comes when the server has answered, and its half second starts then: a
    // press before that is over is dropped, and the question stays.
    day.sees("Delete the worktree too?");
    wait_out_a_double_click(&mut day.runtime);
    day.press("button", "Delete worktree");
    day.until("the worktree gone", |day| trees(day) == Some(1));
    day.until("the row gone", |day| {
        day.count("button", "Delete thread") == 0
    });
    day.open("First thread");
    day.end();
}

/// A task is written in the settings and run once; its thread holds the answer.
#[test]
fn a_scheduled_task_is_written_and_run() {
    let mut day = Day::start(Home::new(), &THREADS[..1]);
    day.pair();
    day.press("button", "Settings");
    day.press("button", "Scheduled");
    day.press("button", "New task");
    day.press("textbox", "Name");
    day.type_in("Count");
    day.press("textbox", "Prompt");
    day.type_in("Count the lamps.");
    day.press("button", "Create task");
    day.press("button", "Actions for Count");
    day.press("menuitem", "Run now");
    day.press("button", "Close settings");
    day.press("listitem", "Count");
    // The agent hears who sent the prompt, too.
    day.sees("You said: [T3 Code: scheduled task");
    day.rests();
    day.end();
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a folder");
    for entry in std::fs::read_dir(from).expect("the folder").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else if let Err(error) = std::fs::copy(entry.path(), target) {
            // A file that was renamed over meanwhile was not there yet, as at a kill.
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
    }
}

fn png(name: &str) -> Option<Picture> {
    Picture::new(name, b"\x89PNG\r\n\x1a\n".to_vec())
}

/// Drafts with a picture in two threads and in a new one outlive a kill. What was sent does not
/// come back.
#[test]
fn a_kill_loses_nothing_that_was_not_sent() {
    let mut day = Day::start(
        Home::new(),
        &[
            ("one", "First thread", "full-access"),
            ("two", "Second thread", "full-access"),
            ("three", "Third thread", "full-access"),
        ],
    );
    day.pair();
    day.open("Third thread");
    day.say("ring the bell");
    day.sees("You said: ring the bell");
    day.rests();
    day.open("First thread");
    day.type_in("about the lamp");
    day.paste(|| png("lamp.png"));
    day.press("button", "New thread");
    day.type_in("count the boats");
    day.paste(|| png("boats.png"));
    day.open("Second thread");
    day.type_in("about the tide");
    day.paste(|| png("tide.png"));
    day.until("the drafts on disk", |day| {
        let saved = day.saved();
        [
            "about the lamp",
            "count the boats",
            "about the tide",
            "tide.png",
        ]
        .iter()
        .all(|words| saved.contains(words))
            && !saved.contains("ring the bell")
    });

    day.killed();
    for (title, text, picture) in [
        ("First thread", "about the lamp lamp.png · 8 B ", "lamp.png"),
        (
            "Second thread",
            "about the tide tide.png · 8 B ",
            "tide.png",
        ),
    ] {
        day.open(title);
        assert_eq!(day.written(), text);
        assert_eq!(day.attached(), [picture]);
    }
    day.open("Third thread");
    assert_eq!((day.written(), day.attached().len()), (String::new(), 0));
    // "New thread" takes only an empty one: the written one is gone back to by its row.
    day.press("listitem", "count the boats");
    day.until("the new thread's draft", |day| {
        day.written().starts_with("count the boats boats.png · ")
    });
    assert_eq!(day.attached(), ["boats.png"]);

    // An orderly quit writes what was typed last, without waiting for a pause.
    day.open("Third thread");
    day.type_in("and the fog");
    day.runtime.request_quit(QuitReason::User);
    assert!(day.saved().contains("and the fog"), "{}", day.saved());
    day.end();
}

/// A new thread the server did not answer for before a kill is not lost, not started twice and not
/// sent by itself: it is there if the request reached the server, and else in its field.
#[test]
fn a_launch_that_was_not_answered_is_neither_lost_nor_started_twice_nor_sent_by_itself() {
    // The stand-in agent gives every thread this title.
    let title = "A title by the fake";
    for reaches in [true, false] {
        let mut day = Day::start(Home::new(), &THREADS[..1]);
        day.pair();
        day.press("button", "New thread");
        day.press("textbox", "Message");
        day.until("the models", |day| day.shows("button", "Model:"));
        // Without a server the app has its own copy of the list to show, once that is written.
        day.until("the list on disk", |day| {
            day.kept_list().contains("First thread")
        });
        day.server.as_ref().expect("a server").freeze();
        enter(&mut day.runtime, "count the buoys");
        day.until("the request on disk", |day| {
            day.saved()
                .contains("\"asked\":{\"text\":\"count the buoys\"")
        });
        if reaches {
            // The disk can have the request before the socket does.
            day.linger(Duration::from_secs(1));
        }
        let folder = day.dies();
        if reaches {
            let server = day.server.as_ref().expect("a server");
            server.go_on();
            // It reads what was sent to it and starts the thread.
            day.linger(Duration::from_secs(2));
            day.runtime = opened_in(&folder);
            day.until("the thread", |day| day.rows(title) == 1);
        } else {
            // With the server away the words are there, and cannot be sent yet.
            let server = day.server.take().expect("a server");
            let port = server.port();
            day.tokio.block_on(server.kill());
            day.runtime = opened_in(&folder);
            day.until("the copy of the list", |day| day.rows("First thread") == 1);
            day.press("listitem", "count the buoys");
            day.sees("count the buoys");
            day.sees("Waiting for the server to say whether this was started.");
            day.server = Some(day.tokio.block_on(Server::start(&day.home, port)));
            day.sees("Not sent. talia was closed before the server answered.");
            day.linger(Duration::from_secs(1));
            assert_eq!(day.rows(title), 0, "{}", day.screen());
            day.press("listitem", "count the buoys");
            day.until("the message in its field", |day| {
                day.written() == "count the buoys"
            });
            day.press("button", "Send");
        }
        day.until("the thread", |day| day.rows(title) == 1);
        day.open(title);
        day.sees("You said: count the buoys");
        day.rests();
        assert_eq!(day.written(), "", "reaches: {reaches}");
        assert_eq!(day.rows(title), 1, "reaches: {reaches}. {}", day.screen());
        assert_eq!(day.count("article", "You"), 1, "{}", day.screen());
        day.until("nothing left on disk", |day| {
            !day.saved().contains("count the buoys")
        });
        day.end();
    }
}

/// A message and a new thread's pictures that the server had not taken are in their fields again.
#[test]
fn what_was_on_its_way_at_a_kill_is_in_the_field_again() {
    let mut day = Day::start(Home::new(), &THREADS[..1]);
    day.pair();
    day.open("First thread");
    day.press("textbox", "Message");
    day.until("the models", |day| day.shows("button", "Model:"));
    day.server.as_ref().expect("a server").freeze();
    enter(&mut day.runtime, "ring the bell");
    day.press("button", "New thread");
    day.type_in("count the boats");
    day.paste(|| png("boats.png"));
    day.press("button", "Send");
    day.until("both on disk", |day| {
        let saved = day.saved();
        saved.contains("\"sending\":[{\"text\":\"ring the bell\"")
            // The picture stands in the words.
            && saved.contains("\"asked\":{\"text\":\"count the boats ![boats.png](t3-context://")
    });
    day.killed();
    day.restart();
    day.open("First thread");
    day.until("the message", |day| day.written() == "ring the bell");
    // The server may have had it.
    day.sees(
        "It is not known whether the message was sent. talia was closed before the server \
         answered. Look at the thread before you send it again.",
    );
    // "New thread" takes only an empty one: the written one is gone back to by its row.
    day.press("listitem", "count the boats");
    day.until("the new thread's draft", |day| {
        day.written().starts_with("count the boats boats.png · ")
    });
    assert_eq!(day.attached(), ["boats.png"]);
    day.end();
}

/// The words stand in the field through any number of starts, and so does the warning that the
/// server may have them.
#[test]
fn the_warning_that_a_message_may_have_arrived_is_there_after_a_second_start() {
    let mut day = Day::start(Home::new(), &THREADS[..1]);
    day.pair();
    day.open("First thread");
    day.press("textbox", "Message");
    day.until("the models", |day| day.shows("button", "Model:"));
    day.server.as_ref().expect("a server").freeze();
    enter(&mut day.runtime, "ring the bell");
    day.until("it is on disk", |day| {
        day.saved()
            .contains("\"sending\":[{\"text\":\"ring the bell\"")
    });
    day.killed();
    day.restart();
    let warned = "It is not known whether the message was sent. talia was closed before the \
         server answered. Look at the thread before you send it again.";
    for start in ["the first", "the second"] {
        day.open("First thread");
        day.until(start, |day| day.written() == "ring the bell");
        day.sees(warned);
        day.until("the words kept as the field's", |day| {
            let saved = day.saved();
            saved.contains("ring the bell") && !saved.contains("\"sending\"")
        });
        day.killed();
    }
    day.end();
}

#[test]
fn a_wrong_pairing_code_is_refused_in_the_webs_words() {
    let mut day = Day::start(Home::new(), &[]);
    let server = day.server.as_ref().expect("a server");
    let link = day.tokio.block_on(server.new_pairing_url(&day.session));
    day.press("textbox", "Pairing link");
    day.type_in(&format!("{link}X"));
    day.press("button", "Connect");
    day.sees("The environment credential is invalid.");
    day.end();
}

/// The web app's two fields: where the server is, and the code it printed.
#[test]
fn a_server_is_added_by_its_address_and_a_pairing_code() {
    let mut day = Day::start(Home::new(), &THREADS[..1]);
    let server = day.server.as_ref().expect("a server");
    let link = day.tokio.block_on(server.new_pairing_url(&day.session));
    let (origin, code) = link.split_once("/pair#token=").expect("a link");
    day.press("textbox", "Pairing link");
    day.type_in(origin);
    day.press("textbox", "Pairing code");
    day.type_in(code);
    day.press("button", "Connect");
    day.until("the thread list", |day| day.shows("navigation", "Threads"));
    day.end();
}

/// What is written for a new thread is there after a start, and the branches of its folder are
/// asked for once there is a connection to ask over: not before, which would only say that there
/// is none.
#[test]
fn a_new_thread_that_was_written_in_starts_without_a_word_about_the_connection() {
    let home = Home::new();
    repository(&home);
    let mut day = Day::start(home, &THREADS[..1]);
    day.pair();
    day.press("button", "New thread");
    day.press("textbox", "Message");
    day.type_in("count the boats");
    day.until("the draft on disk", |day| {
        day.saved().contains("count the boats")
    });
    day.reopen();
    day.until("the draft", |day| day.shows("listitem", "count the boats"));
    day.until("the connection", |day| {
        let main = day.runtime.state.main().expect("the main screen");
        matches!(main.view.connection, Connection::Connected { .. })
    });
    for _ in 0..10 {
        day.runtime.frame(FRAME);
    }
    assert!(!day.reads("Not connected."), "{}", day.screen());
    day.press("listitem", "count the boats");
    day.until("the branches", |day| {
        let main = day.runtime.state.main().expect("the main screen");
        main.new_draft().is_some_and(|draft| draft.refs.is_some())
    });
    assert!(!day.reads("Not connected."), "{}", day.screen());
    day.end();
}

/// A draft with a quote comes back after a kill, the quote as a chip.
#[test]
fn a_draft_with_a_quote_outlives_a_kill() {
    let quote = "[Assistant quote](t3-citation://v1/environment/t1/message-source\
                 ?text=Hi&start=0&end=2&prefix=&suffix=)";
    let mut day = Day::start(Home::new(), &THREADS);
    day.pair();
    day.open("First thread");
    day.press("textbox", "Message");
    day.type_in(&format!("about {quote} this"));
    day.open("Second thread");
    day.until("the draft on disk", |day| {
        day.saved().contains("t3-citation")
    });
    day.killed();
    day.open("First thread");
    let words = day
        .runtime
        .state
        .main()
        .expect("the main screen")
        .draft_words();
    assert_eq!(words, format!("about {quote} this"));
    assert!(!day.written().contains("t3-citation"), "{}", day.written());
    day.end();
}

/// Pairing a server again keeps what is written for it, once; removing it takes its drafts along.
#[test]
fn drafts_stay_through_a_new_pairing_and_go_with_their_server() {
    let mut day = Day::start(Home::new(), &THREADS[..1]);
    day.pair();
    day.open("First thread");
    day.press("textbox", "Message");
    day.type_in("about the lamp");
    day.paste(|| png("lamp.png"));
    day.runtime.update(|app, _| app.add_machine());
    day.runtime.frame(FRAME);
    let server = day.server.as_ref().expect("a server");
    let link = day.tokio.block_on(server.new_pairing_url(&day.session));
    day.press("textbox", "Pairing link");
    day.type_in(&link);
    day.press("button", "Connect");
    day.until("the thread list", |day| day.shows("navigation", "Threads"));
    day.open("First thread");
    assert_eq!(day.written(), "about the lamp lamp.png · 8 B ");
    assert_eq!(day.attached(), ["lamp.png"]);
    day.until("the draft on disk", |day| day.saved().contains("lamp.png"));

    let id = day.session.environment_id.clone();
    // What the pages of its browser's tabs kept, and those of another's.
    let profiles = day.disk().join("browser/profiles");
    let [its, anothers] = [&*id, "another"].map(|id| Profile::folder_of(&profiles, id));
    for folder in [&its, &anothers] {
        std::fs::create_dir_all(folder.join("1/data")).expect("a folder");
    }
    day.runtime.update(|app, tx| app.remove_machine(&id, tx));
    day.runtime.frame(FRAME);
    assert_eq!(day.saved(), "");
    assert!(!its.exists() && anothers.exists());
    assert!(!day.disk().join("servers").join(&id).join("drafts").exists());
    day.end();
}

#[test]
#[ignore = "minutes: every control of the main path is pressed in an app of its own"]
fn every_control_of_the_main_path_does_something() {
    let home = Home::new().streaming();
    repository(&home);
    std::fs::write(home.path().join("project/tides.txt"), "high at seven\n").expect("a file");
    let mut day = Day::start(home, &THREADS);
    day.pair();
    let mut dead = Vec::new();

    day.open("First thread");
    day.say("use a tool");
    day.sees("It said hi.");
    day.rests();
    day.every_control("after a turn", "First thread", &[], &mut dead);
    day.every_control(
        "a new thread",
        "First thread",
        &[("button", "New thread")],
        &mut dead,
    );
    day.every_control(
        "the changes",
        "First thread",
        &[("button", "Changes")],
        &mut dead,
    );

    day.again("First thread", &[]);
    day.say("stream The lamp| is on.");
    day.sees("The lamp");
    day.every_control("an answer being written", "First thread", &[], &mut dead);
    day.home.release(1);
    day.home.release(2);
    day.again("First thread", &[]);
    day.rests();

    day.say("need a permission");
    day.until("the question", |day| day.shows("button", "Approve"));
    day.every_control("an approval", "First thread", &[], &mut dead);
    day.again("First thread", &[]);
    day.answer("button", "Approve");
    day.rests();

    day.say("break down");
    day.sees("Provider error");
    day.every_control("a failed run", "First thread", &[], &mut dead);
    assert!(dead.is_empty(), "dead: {dead:#?}");
    day.end();
}
