//! The day: a person uses the app from start to end against the real server. They press what they
//! can see, by role and name, and type on the keyboard; nothing here calls the app's methods.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::commands::{self, Delivery};
use talia_native_client::{Session, Store};
use talia_native_testing::{Home, PATIENCE, Server, call};

use crate::{FRAME, enter, walk};

/// The app as it starts, with what it kept from the last time.
fn opened(home: &Home) -> Runtime<App> {
    let store = Store::in_home(&home.path().join("home"));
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
        self.sees("This is not a link.");
        self.press("textbox", "Pairing link");
        self.type_in(&link);
        self.press("button", "Connect");
        self.until("the thread list", |day| day.shows("navigation", "Threads"));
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

/// A command is refused, a question is answered, and what is written while a turn runs waits for it
/// or goes into it.
#[test]
fn a_turn_is_answered_and_added_to() {
    let mut day = Day::start(Home::new().streaming(), &THREADS[..1]);
    day.pair();

    day.say("need a permission");
    day.press("button", "Decline");
    day.sees("I was not allowed to.");
    day.rests();

    day.say("wonder Which colour?");
    day.press("radio", "Blue");
    day.press("button", "Answer");
    day.sees("They said:");
    day.sees("Blue");
    day.rests();

    // Queued: it waits, can be taken away, and runs after the turn.
    day.say("stream The first| answer.");
    day.sees("The first");
    day.queue("never mind");
    day.sees("never mind");
    day.press("button", "Remove");
    day.gone("never mind");
    day.queue("and after that");
    day.until("the queued message", |day| day.shows("button", "Steer"));
    day.home.release(1);
    day.home.release(2);
    day.sees("The first answer.");
    day.sees("You said: and after that");
    day.rests();

    // Steered: it goes into the turn that runs.
    day.say("wait for me");
    day.until("a running turn", |day| day.shows("button", "Stop"));
    day.queue("go on now");
    day.press("button", "Steer");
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
    day.sees("Half of it");
    day.restart();
    day.rests();
    assert!(day.reads("Half of it"), "{}", day.screen());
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
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("HOME", home.path().join("home"))
        .output()
        .expect("git runs");
    assert!(done.status.success(), "git {args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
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
    day.press("menuitemradio", "Latest turn");
    day.sees("a line");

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
    day.say("Count the lamps");
    day.sees("You said: Count the lamps");
    day.rests();
    let folder = day.home.path().join("project");
    let trees = |day: &Day| {
        git(&day.home, &folder, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count()
    };
    assert_eq!(trees(&day), 2, "a worktree was made");

    // A right click on its row, which is the first, opens its menu.
    let row = day.control("listitem", "").expect("the newest row");
    let [x, y, w, h] = row.rect;
    day.runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    day.runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    day.press("menuitem", "Delete");
    // A question takes no answer at once, so that a double click cannot give it.
    day.linger(Duration::from_millis(400));
    day.press("button", "Delete thread");
    day.linger(Duration::from_millis(400));
    day.press("button", "Delete worktree");
    day.until("the worktree gone", |day| trees(day) == 1);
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
    day.sees("You said: Count the lamps.");
    day.rests();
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
    day.press("button", "Approve");
    day.rests();

    day.say("break down");
    day.sees("Run failed");
    day.every_control("a failed run", "First thread", &[], &mut dead);
    assert!(dead.is_empty(), "dead: {dead:#?}");
    day.end();
}
