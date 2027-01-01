//! Threads of two real servers side by side: what is done in a pane is done on the server of that
//! pane, whichever has the keyboard, also when it is heard late.

use std::path::Path;
use std::sync::Arc;

use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::notices::Notice;
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native_client::commits::Stacked;
use talia_native_client::handoff::Handoff;
use talia_native_client::requests::Decision;
use talia_native_client::tabs::{Content, Direction, Layout, Target};
use talia_native_client::thread::Kind;
use talia_native_client::{Session, Store};
use talia_native_testing::{Home, Server, call};

use crate::beside::panel_to_tabs;
use crate::one_list::{pair_both, started};
use crate::server::{now, until};
use crate::threads::{choose, right_click, wait_out_a_double_click};
use crate::viewer::DIAGRAM;
use crate::{FRAME, enter, settle};

/// Two servers with a thread each that asks before it does something, and the app that knows both.
struct Two {
    tokio: tokio::runtime::Runtime,
    homes: [Home; 2],
    servers: [Option<Server>; 2],
    store: Store,
    _own: Home,
    ids: [String; 2],
    sessions: [Session; 2],
    runtime: Runtime<App>,
}

const THREADS: [&str; 2] = ["one", "two"];
const A: usize = 0;
const B: usize = 1;

impl Two {
    fn new() -> Self {
        Self::with(|_| ())
    }

    /// `prepare` changes the home of each before its server starts.
    fn with(prepare: impl Fn(&Home)) -> Self {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let homes = [Home::new(), Home::new()];
        for home in &homes {
            let folder = home.path().join("project");
            std::fs::create_dir_all(&folder).expect("the project's folder");
            std::fs::write(folder.join("notes.txt"), "start\n").expect("a file");
            prepare(home);
        }
        let serve = |at: usize| {
            tokio.block_on(async {
                let server = Server::start(&homes[at], 0).await;
                let session = server.pair().await;
                server.create_project(&homes[at], &session).await;
                let access = "approval-required";
                let thread = THREADS[at];
                server
                    .create_thread_in(&session, thread, thread, access)
                    .await;
                let link = server.new_pairing_url(&session).await;
                (server, session, link)
            })
        };
        let ((a, session_a, link_a), (b, session_b, link_b)) = (serve(A), serve(B));
        let own = Home::new();
        let store = Store::in_home(&own.path().join("home"));
        let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
        let runtime = started(&store);
        let mut two = Self {
            tokio,
            homes,
            servers: [Some(a), Some(b)],
            store,
            _own: own,
            ids: [id_a, id_b],
            sessions: [session_a, session_b],
            runtime,
        };
        two.until("both threads in the list", |two| {
            two.of(B).is_some_and(|main| main.thread().is_some())
                && two.runtime.find("one/card").is_some()
        });
        two
    }

    /// The second server's thread is shown, and the first one's is opened to its side.
    fn side_by_side() -> Self {
        Self::new().put_side_by_side()
    }

    fn put_side_by_side(self) -> Self {
        let mut two = self;
        right_click(&mut two.runtime, "one");
        choose(&mut two.runtime, "Open to the side");
        two.until("both threads", Self::shows_both);
        assert_eq!(two.front(), A);
        two
    }

    fn shows_both(&self) -> bool {
        [A, B].into_iter().all(|at| {
            let open = self.of(at).and_then(|main| main.thread());
            open.is_some_and(|thread| thread.id == THREADS[at])
                && self.find(at, "message").is_some()
        })
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = std::time::Instant::now();
        while !done(self) {
            let patience = talia_native_testing::PATIENCE;
            assert!(start.elapsed() < patience, "{what}: {}", self.said());
            self.runtime.frame(FRAME);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // What is there now is drawn before it is pressed.
        self.runtime.frame(FRAME);
    }

    fn said(&self) -> String {
        let elements = self.runtime.elements();
        let words = elements.iter().filter_map(|one| one.text.as_deref());
        words.collect::<Vec<_>>().join(" | ")
    }

    /// One of them is on the window.
    fn alone(&self) -> bool {
        let shown = [A, B].into_iter().filter_map(|at| self.of(at));
        shown.filter(|main| main.is_shown()).count() == 1
    }

    /// Which one has the keyboard.
    fn front(&self) -> usize {
        self.shown().expect("one is shown")
    }

    /// None until the app has opened one.
    fn shown(&self) -> Option<usize> {
        let current = self.runtime.state.machines.current.as_ref();
        self.ids.iter().position(|id| Some(id) == current)
    }

    fn of(&self, at: usize) -> Option<&Main> {
        if self.shown() == Some(at) {
            self.runtime.state.main()
        } else {
            self.runtime.state.machines.parked(&self.ids[at])
        }
    }

    fn change<T>(&mut self, at: usize, change: impl FnOnce(&mut Main) -> T) -> T {
        let pane = self.of(at).expect("a server").keyboard_pane();
        let mut change = Some(change);
        let mut result = None;
        self.runtime.update(|app, _| {
            let main = app.main_with_mut(pane).expect("a server on the window");
            result = change.take().map(|change| change(main));
        });
        result.expect("it ran")
    }

    /// The path of what stands in the pane of this server.
    fn find(&self, at: usize, path: &str) -> Option<String> {
        let main = self.of(at)?;
        let place = main.pane_ref(main.keyboard_pane())?.place();
        let (inside, end) = (format!("pane:{place}/"), format!("/{path}"));
        let elements = self.runtime.elements();
        let mut paths = elements.iter().map(|one| &*one.path);
        let found = paths.find(|path| path.contains(&inside) && path.ends_with(&end));
        found.map(str::to_owned)
    }

    fn click(&mut self, at: usize, path: &str) {
        let found = self.find(at, path);
        let found = found.unwrap_or_else(|| panic!("no {path}: {}", self.said()));
        self.runtime.click(&found);
        self.runtime.frame(FRAME);
    }

    fn types(&mut self, words: &str) {
        for letter in words.chars() {
            self.runtime
                .key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        self.runtime.frame(FRAME);
    }

    fn draft(&self, at: usize) -> String {
        self.of(at).expect("a server").draft.text.to_string()
    }

    /// All that was said in the thread of this server.
    fn talk(&self, at: usize) -> Vec<String> {
        let thread = self.of(at).and_then(|main| main.thread());
        let items = thread.into_iter().flat_map(|thread| thread.items.iter());
        items
            .filter_map(|item| match &item.kind {
                Kind::User { text, .. } | Kind::Assistant { text, .. } => Some(text.to_string()),
                _ => None,
            })
            .collect()
    }

    fn has_said(&self, at: usize, words: &str) -> bool {
        self.talk(at).iter().any(|one| one == words) && !self.of(at).is_some_and(Main::is_running)
    }

    fn asks(&self, at: usize) -> bool {
        self.of(at)
            .is_some_and(|main| main.approvals().next().is_some())
            && self.find(at, "approve").is_some()
    }

    fn disk(&self, at: usize, file: &str) -> String {
        let path = self.homes[at].path().join("project").join(file);
        std::fs::read_to_string(path).unwrap_or_default()
    }

    fn end(self) {
        drop(self.runtime);
        for server in self.servers.into_iter().flatten() {
            self.tokio.block_on(server.kill());
        }
    }
}

fn has(path: &Path) -> bool {
    path.exists()
}

#[test]
fn a_message_an_approval_and_an_answer_go_to_the_server_of_their_pane() {
    let mut two = Two::side_by_side();

    // What is written in one field is in no other, and stays while the other is used.
    two.click(A, "message");
    two.types("for one");
    two.click(B, "message");
    assert_eq!(two.front(), B);
    two.types("for two");
    assert_eq!([two.draft(A), two.draft(B)], ["for one", "for two"]);
    enter(&mut two.runtime, "");
    two.until("the second's answer", |two| {
        two.has_said(B, "You said: for two")
    });
    assert_eq!(two.talk(A), Vec::<String>::new());
    assert_eq!(
        [two.draft(A).as_str(), two.draft(B).as_str()],
        ["for one", ""]
    );
    two.click(A, "message");
    assert_eq!(two.front(), A);
    enter(&mut two.runtime, "");
    two.until("the first's answer", |two| {
        two.has_said(A, "You said: for one")
    });
    assert_eq!(two.talk(B), ["for two", "You said: for two"]);

    // The button of the other pane sends that pane's message.
    two.click(B, "message");
    two.types("by the button");
    two.click(A, "message");
    two.click(B, "send");
    two.until("the answer to the button", |two| {
        two.has_said(B, "You said: by the button")
    });
    assert_eq!(two.talk(A).len(), 2);

    // Both ask. The one without the keyboard is answered, and the other goes on asking.
    for at in [A, B] {
        two.click(at, "message");
        enter(&mut two.runtime, "need a permission");
    }
    two.until("both ask", |two| two.asks(A) && two.asks(B));
    assert_eq!(two.front(), B);
    crate::stands(&mut two.runtime);
    two.click(A, "approve");
    two.until("the first is allowed", |two| {
        two.has_said(A, "I was allowed to.")
    });
    assert!(two.asks(B));
    two.click(A, "message");
    crate::stands(&mut two.runtime);
    two.click(B, "decline");
    two.until("the second is not", |two| {
        two.has_said(B, "I was not allowed to.")
    });
    assert!(!two.talk(A).iter().any(|one| one == "I was not allowed to."));

    // A question is answered where it was asked.
    for at in [A, B] {
        two.click(at, "message");
        enter(&mut two.runtime, "wonder Which colour?");
    }
    two.until("both questions", |two| {
        two.find(A, "choice:1").is_some() && two.find(B, "choice:1").is_some()
    });
    crate::stands(&mut two.runtime);
    two.click(A, "choice:1");
    let blue = r#"They said: {"Which colour?":"Blue"}"#;
    two.until("the first's answer", |two| two.has_said(A, blue));
    assert!(two.find(B, "choice:1").is_some());
    assert!(!two.talk(B).iter().any(|one| one == blue));
    two.end();
}

#[test]
fn a_linked_tab_beside_the_shown_server_shows_its_rows() {
    let two = Two::new();
    // The second server is linked to the first, which has a thread that is open nowhere.
    two.tokio.block_on(async {
        let server = two.servers[A].as_ref().expect("the first");
        let (mine, theirs) = (&two.sessions[A], &two.sessions[B]);
        server.create_thread(mine, "far", "Tide tables").await;
        let message = json!({
            "type": "message.dispatch", "commandId": "command-ask",
            "createdBy": "user", "creationSource": "web",
            "threadId": "far", "messageId": "command-ask",
            "text": "When is high water?", "attachments": [],
            "dispatchMode": {"type": "start_immediately"},
        });
        call(mine, "orchestration.dispatchCommand", &message).await;
        let code = server.new_pairing_url(mine).await;
        let (_, code) = code.split_once("#token=").expect("a code");
        let body = json!({"url": server.origin, "pairingCode": code, "access": "full-access"});
        call(theirs, "peerLinks.link", &body).await;
    });
    let mut two = two.put_side_by_side();
    let first = two.ids[A].clone();
    two.click(B, "message");
    two.change(B, |main| {
        main.open_linked_thread(&first, "far", "Tower", None);
        panel_to_tabs(main);
    });
    two.click(A, "message");
    two.until("the rows of the linked thread", |two| {
        let mut elements = two.runtime.elements().into_iter();
        elements.any(|one| {
            let words = one.text.or(one.accessible_name);
            words.is_some_and(|words| words.contains("You said: When is high water?"))
        })
    });
    assert_eq!(two.front(), A);
    two.end();
}

#[test]
fn a_paste_that_comes_late_goes_to_the_field_it_was_asked_for() {
    let mut two = Two::side_by_side();
    // The machine's own clipboard is not looked at for a picture.
    two.runtime.state.clipboard = || None;
    let mac = cfg!(target_os = "macos");
    let mut typed = String::new();
    // As it is: Rune lets go of it with the caret. As plain text: it arrives where it was asked.
    for (shift, pasted) in [(false, ""), (true, "late")] {
        two.click(A, "message");
        two.runtime.key(KeyEvent {
            key: Key::Command('v'),
            mods: Mods {
                cmd: true,
                ctrl: !mac,
                logo: mac,
                shift,
                ..Mods::default()
            },
        });
        two.runtime.frame(FRAME);
        let (pastes, reads) = (
            two.runtime.take_paste_requests(),
            two.runtime.take_clipboard_read_requests(),
        );
        two.click(B, "message");
        two.types("mine");
        typed.push_str("mine");
        let late = ClipboardContent::new("late");
        if shift {
            let id = reads.first().expect("the clipboard is read").id;
            two.runtime.complete_clipboard_read(id, late);
        } else {
            let id = pastes.first().expect("the clipboard is asked").id;
            two.runtime.complete_paste(id, Some(late));
        }
        two.runtime.frame(FRAME);
        assert_eq!(two.draft(B), typed);
        assert_eq!(two.draft(A), pasted, "{shift}");
    }
    two.end();
}

#[test]
fn a_file_and_a_shell_are_those_of_the_panes_server() {
    let mut two = Two::side_by_side();
    // Both have the same file open, and each changes its own.
    for at in [A, B] {
        two.click(at, "message");
        two.change(at, |main| {
            main.open_surface(Surface::File("notes.txt".to_owned()));
            // The side panel is of one thread alone.
            panel_to_tabs(main);
        });
    }
    two.until("both editors", |two| {
        two.find(A, "editor").is_some() && two.find(B, "editor").is_some()
    });
    for (at, letter) in [(A, "a"), (B, "b"), (A, "A")] {
        two.click(at, "editor");
        two.change(at, |main| {
            let edit = main.file_editor_mut("notes.txt").expect("the editor");
            (edit.anchor, edit.focus) = (0, 0);
        });
        two.types(letter);
    }
    two.until("both are written", |two| {
        two.disk(A, "notes.txt") == "Aastart\n" && two.disk(B, "notes.txt") == "bstart\n"
    });

    // A shell of each, in the same folder of two machines.
    for at in [A, B] {
        two.click(at, "new-tab");
        two.until("the new tab", |two| two.find(at, "new-tab-list").is_some());
        assert_eq!(two.front(), at);
        two.runtime.click("open:t");
        two.until("the terminal", |two| {
            let main = two.of(at).expect("a server");
            main.held_terminal()
                .and_then(|id| main.terminal(id))
                .is_some_and(|term| term.screen.text().contains('$'))
        });
    }
    let screen = |two: &Two, at: usize| {
        let terminal = two.of(at).and_then(Main::held_terminal);
        format!("screen:{}", terminal.expect("a terminal"))
    };
    for (at, words) in [(A, "alpha"), (B, "beta"), (A, "gamma")] {
        let path = screen(&two, at);
        two.click(at, &path);
        enter(&mut two.runtime, &format!("echo {words} >> shell.txt"));
        two.until("the shell has done it", |two| {
            two.disk(at, "shell.txt").contains(words)
        });
    }
    assert_eq!(two.disk(A, "shell.txt"), "alpha\ngamma\n");
    assert_eq!(two.disk(B, "shell.txt"), "beta\n");
    two.end();
}

#[test]
fn a_deleted_thread_is_that_of_its_own_server() {
    let mut two = Two::side_by_side();
    two.click(B, "message");
    assert_eq!(two.front(), B);
    right_click(&mut two.runtime, "one");
    choose(&mut two.runtime, "Delete…");
    // The question is of the first server's thread, and the second one has the keyboard.
    wait_out_a_double_click(&mut two.runtime);
    two.runtime.click("delete-confirm");
    two.until("it is gone", |two| {
        two.runtime.find("one/card").is_none()
            && two
                .of(A)
                .expect("a server")
                .view
                .shell
                .thread("one")
                .is_none()
    });
    let left = two.of(B).expect("a server");
    assert!(left.view.shell.thread("two").is_some());
    assert_eq!(left.thread_id(), Some("two"));
    two.end();
}

#[test]
fn both_are_there_after_a_restart_and_a_server_that_is_away_leaves_its_pane() {
    let mut two = Two::side_by_side();
    two.click(B, "message");
    settle(&mut two.runtime);
    two.runtime = started(&two.store);
    two.until("both threads again", Two::shows_both);
    let ids = two.ids.clone();
    assert_eq!(two.front(), B);

    // The first one goes away: its pane stays, says so and sends nothing to the other.
    let first = two.servers[A].take().expect("it runs");
    two.tokio.block_on(first.kill());
    two.until("a word about it", |two| two.find(A, "connection").is_some());
    two.click(A, "message");
    enter(&mut two.runtime, "is anyone there");
    two.click(B, "message");
    enter(&mut two.runtime, "still here");
    two.until("the other goes on", |two| {
        two.has_said(B, "You said: still here")
    });
    assert_eq!(two.talk(B), ["still here", "You said: still here"]);

    // So it is when it is away at the start.
    two.runtime = started(&two.store);
    two.until("the other", |two| {
        two.of(B).is_some_and(|main| main.thread().is_some())
    });
    two.until("the pane of the one that is away", |two| {
        two.find(A, "connection").is_some()
    });

    // The cross of its tab takes it off the window, also for the next start.
    two.click(A, "close");
    two.until("only the other", |two| two.alone());
    assert_eq!(two.front(), B);
    assert!(two.runtime.state.machines.parked(&ids[A]).is_some());
    two.runtime = started(&two.store);
    two.until("the other alone", |two| {
        two.of(B).is_some_and(|main| main.thread().is_some()) && two.of(A).is_some()
    });
    assert!(two.alone());
    assert!(!has(&two.homes[A].path().join("project/shell.txt")));
    two.end();
}

/// The keys that go to the pane beside.
fn go(two: &mut Two, key: Key) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: mac,
        logo: mac,
        shift: !mac,
        alt: true,
        ctrl: false,
    };
    two.runtime.key(KeyEvent { key, mods });
    two.runtime.frame(FRAME);
    two.runtime.frame(FRAME);
}

#[test]
fn the_keyboard_goes_from_server_to_server_and_the_last_tab_takes_one_off() {
    let mut two = Two::side_by_side();
    // The first stands right of the second.
    go(&mut two, Key::Left);
    assert_eq!(two.front(), B);
    two.types("left");
    go(&mut two, Key::Left);
    assert_eq!(two.front(), B);
    go(&mut two, Key::Right);
    assert_eq!(two.front(), A);
    two.types("right");
    assert_eq!([two.draft(A), two.draft(B)], ["right", "left"]);

    // `mod+w` closes the only tab of the first: the second is alone, and has the keyboard.
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        ..Mods::default()
    };
    two.runtime.key(KeyEvent {
        key: Key::Command('w'),
        mods,
    });
    two.until("the second alone", |two| two.alone());
    assert_eq!(two.front(), B);
    two.types("!");
    assert_eq!(two.draft(B), "left!");

    // Its thread and what was written are there when it is opened again.
    until(&mut two.runtime, "the row", |runtime| {
        runtime.find("one/card").is_some()
    });
    two.runtime.click("one/card");
    two.until("the first again", |two| two.front() == A);
    assert_eq!(two.draft(A), "right");
    assert!(two.alone());
    two.end();
}

/// The time of a turn that is begun here counts from the key, in the pane it is begun in.
#[test]
fn a_turn_counts_from_the_key_on_the_server_of_its_pane() {
    let mut two = Two::side_by_side();
    let since = |two: &Two, at: usize| {
        // Not `pill_face`: what the server says of its agent can stand before the turn.
        let face = two.of(at).and_then(|main| main.work_face(now()))?;
        face.since
    };
    two.click(A, "message");
    assert_eq!([since(&two, A), since(&two, B)], [None, None]);
    two.types("wait for me");
    let before = now();
    two.runtime.key(KeyEvent::from(Key::Enter));
    two.runtime.frame(FRAME);
    let began = since(&two, A).unwrap_or_else(|| panic!("rests from the key on: {}", two.said()));
    assert!(began <= now() && began > before - 5_000);
    assert_eq!(since(&two, B), None);
    two.until("it works", |two| {
        assert_eq!(since(two, A), Some(began));
        two.of(A).is_some_and(Main::is_running) && two.find(A, "stop").is_some()
    });
    assert_eq!([since(&two, A), since(&two, B)], [Some(began), None]);
    two.click(A, "stop");
    two.until("it is stopped", |two| {
        !two.of(A).is_some_and(Main::is_running)
    });
    two.end();
}

#[test]
fn a_stop_is_for_the_server_of_its_pane() {
    let mut two = Two::side_by_side();
    for at in [A, B] {
        two.click(at, "message");
        enter(&mut two.runtime, "wait for me");
    }
    let runs = |two: &Two, at: usize| two.of(at).is_some_and(Main::is_running);
    two.until("both work", |two| {
        [A, B].into_iter().all(|at| {
            let works = two.of(at).is_some_and(|main| main.works_since().is_some());
            works && runs(two, at) && two.find(at, "stop").is_some()
        })
    });
    // The second has the keyboard, the first is stopped.
    assert_eq!(two.front(), B);
    two.click(A, "stop");
    two.until("the first is stopped", |two| !runs(two, A));
    settle(&mut two.runtime);
    assert!(runs(&two, B));
    two.click(A, "message");
    two.click(B, "stop");
    two.until("the second too", |two| !runs(two, B));
    two.end();
}

/// Nothing is pressed in the pane but its message field: the key alone says what is done.
#[test]
fn a_key_that_stops_or_answers_does_it_only_where_the_keyboard_is() {
    let mut two = Two::side_by_side();
    let runs = |two: &Two, at: usize| two.of(at).is_some_and(Main::is_running);
    for (at, other) in [(A, B), (B, A)] {
        for one in [other, at] {
            two.click(one, "message");
            enter(&mut two.runtime, "wait for me");
        }
        two.until("both work", |two| {
            { [A, B].into_iter() }.all(|at| runs(two, at) && two.find(at, "stop").is_some())
        });
        assert_eq!(two.front(), at);
        key(&mut two, Key::Escape);
        two.until("one is stopped", |two| !runs(two, at));
        settle(&mut two.runtime);
        assert!(runs(&two, other));
        two.click(other, "message");
        key(&mut two, Key::Escape);
        two.until("the other too", |two| !runs(two, other));
    }

    for at in [B, A] {
        two.click(at, "message");
        enter(&mut two.runtime, "wonder Which colour?");
    }
    two.until("both questions", |two| {
        two.find(A, "choice:1").is_some() && two.find(B, "choice:1").is_some()
    });
    // No key answers a question that has only just come.
    two.runtime.frame(1.0);
    let blue = r#"They said: {"Which colour?":"Blue"}"#;
    for (at, other) in [(A, Some(B)), (B, None)] {
        two.click(at, "pill-answer");
        two.runtime.key(KeyEvent {
            key: Key::Text("2".to_owned()),
            mods: Mods {
                alt: true,
                ctrl: cfg!(target_os = "macos"),
                ..Mods::default()
            },
        });
        two.until("the answer", |two| two.has_said(at, blue));
        if let Some(other) = other {
            assert!(two.find(other, "choice:1").is_some());
            assert!(!two.has_said(other, blue));
        }
    }
    two.end();
}

#[test]
fn a_server_that_is_removed_takes_its_panes_along_and_what_is_left_keeps_its_own() {
    // The one without the keyboard, and the one with it.
    for removed in [A, B] {
        let left = 1 - removed;
        let mut two = Two::side_by_side();
        for (at, words) in [(A, "for one"), (B, "for two")] {
            two.click(at, "message");
            two.types(words);
        }
        assert_eq!(two.front(), B);
        let pane = two.of(removed).expect("a server").keyboard_pane();
        let gone = two.ids[removed].clone();
        crate::machines::forget(&mut two.runtime, &gone);
        two.until("only the other", |two| {
            two.shown() == Some(left) && two.alone()
        });
        assert!(two.runtime.state.main_with(pane).is_none());
        assert!(two.runtime.state.machines.parked(&gone).is_none());
        assert_eq!(two.draft(left), ["for one", "for two"][left]);
        two.click(left, "message");
        enter(&mut two.runtime, "");
        let said = ["You said: for one", "You said: for two"][left];
        two.until("the answer", |two| two.has_said(left, said));

        // Nor is it there at the next start.
        two.runtime = started(&two.store);
        two.until("the other alone", |two| {
            two.of(left).is_some_and(|main| main.thread().is_some())
        });
        assert!(two.of(removed).is_none());
        assert!(two.alone());
        two.end();
    }
}

#[test]
fn a_row_goes_among_the_panes_of_any_server_and_an_edge_is_the_windows() {
    let mut two = Two::side_by_side();
    // Another thread of each, to have something to drag.
    let more = ["one-more", "two-more"];
    for (at, thread) in [(A, more[A]), (B, more[B])] {
        let server = two.servers[at].as_ref().expect("it runs");
        two.tokio.block_on(async {
            let session = &two.sessions[at];
            server.create_thread(session, thread, thread).await;
        });
    }
    two.until("the new threads", |two| {
        { more.iter() }.all(|thread| two.runtime.find(&format!("{thread}/card")).is_some())
    });
    // The rows still move to their places, and a press takes the one that is drawn there.
    settle(&mut two.runtime);
    let middle = |two: &Two, path: &str, across: f32| {
        let all = two.runtime.elements();
        let found = all.iter().find(|one| one.path.ends_with(path));
        let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {path}")).rect;
        [x + w * across, y + h / 2.0]
    };
    let drag = |two: &mut Two, from: [f32; 2], to: [f32; 2]| {
        two.runtime.pointer_move(from[0], from[1]);
        two.runtime.pointer_down(from[0], from[1]);
        for share in [0.5, 1.0] {
            let [x, y] = [0, 1].map(|side| from[side] + (to[side] - from[side]) * share);
            two.runtime.pointer_move(x, y);
            settle(&mut two.runtime);
        }
        two.runtime.pointer_up(to[0], to[1]);
        settle(&mut two.runtime);
    };
    let body = |two: &Two, at: usize| two.of(at).expect("a server").pane_frames()[0].frame;
    let columns = |two: &Two| [A, B].map(|at| two.of(at).map_or(0, |main| main.panes().len()));

    // The first has the keyboard. A row of the second opens beside the first's pane.
    assert_eq!(two.front(), A);
    let from = middle(&two, "two-more/card", 0.5);
    let over = |frame: talia_native_client::tabs::Frame| {
        let x = frame.left + (frame.right - frame.left) * 0.9;
        [x as f32, ((frame.top + frame.bottom) / 2.0) as f32]
    };
    let to = over(body(&two, A));
    drag(&mut two, from, to);
    assert_eq!((columns(&two), two.front()), ([1, 2], B));
    assert_eq!(two.of(B).and_then(Main::thread_id), Some("two-more"));
    assert_eq!(two.of(A).and_then(Main::thread_id), Some("one"));

    // Over a message field it is added there, of whichever server the field is: to one that is not
    // linked with the thread's server as a file.
    two.click(A, "message");
    let from = middle(&two, "one-more/card", 0.5);
    let field = two.find(B, "composer").expect("a field");
    let to = middle(&two, &field, 0.5);
    drag(&mut two, from, to);
    two.until("the thread's file", |two| {
        two.of(B).is_some_and(|main| !main.files().is_empty())
    });
    assert!(two.draft(A).is_empty());
    assert!(two.of(A).is_some_and(|main| main.files().is_empty()));
    // Its chip is all that the field of the second says, and stays so.
    let chips = |two: &Two| two.of(B).map_or(0, |main| main.draft.pills().count());
    let kept = two.draft(B);
    assert_eq!(chips(&two), 1, "{kept}");
    let field = two.find(A, "composer").expect("a field");
    let to = middle(&two, &field, 0.5);
    drag(&mut two, from, to);
    assert!(!two.draft(A).is_empty());
    assert_eq!((two.draft(B), chips(&two)), (kept, 1));
    assert_eq!(columns(&two), [1, 2]);

    // The edge between two columns is moved whichever has the keyboard.
    two.click(A, "message");
    let wide = |two: &Two| {
        let frames = two.of(B).expect("a server").pane_frames();
        let last = frames.last().expect("a pane").frame;
        last.right - last.left
    };
    let (before, first) = (wide(&two), body(&two, B));
    let all = two.runtime.elements();
    let edges = all
        .iter()
        .filter(|one| one.path.contains("/edge:") && one.path.ends_with("/face"));
    let edges: Vec<[f32; 4]> = edges.map(|one| one.rect).collect();
    let [_, [x, _, w, _]] = edges[..] else {
        panic!("{edges:?}");
    };
    drag(&mut two, [x + w / 2.0, 300.0], [x + w / 2.0 + 30.0, 300.0]);
    assert!((wide(&two) - before).abs() > 5.0, "{before} {}", wide(&two));
    assert_eq!(body(&two, B), first);
    two.end();
}

/// The window's one card is that of the server with the keyboard, and one that is open goes with
/// it.
#[test]
fn the_card_is_of_the_server_with_the_keyboard() {
    let mut runtime = crate::scene("two-servers");
    let shown = |runtime: &Runtime<App>| runtime.find("details").is_some();
    assert!(!shown(&runtime));
    runtime.click("details-toggle");
    settle(&mut runtime);
    assert!(shown(&runtime));
    assert_eq!(runtime.state.main().expect("one").environment, "Desk");
    let tower = runtime.state.machines.parked("env-tower");
    let pane = tower.expect("beside it").keyboard_pane();
    runtime.update(|app, tx| app.keyboard_in(pane, tx));
    settle(&mut runtime);
    assert_eq!(runtime.state.main().expect("one").environment, "Tower");
    assert!(!shown(&runtime));
    // Nor is it there again when the keyboard comes back.
    let desk = runtime.state.machines.parked("env-desk");
    let pane = desk.expect("beside it").keyboard_pane();
    runtime.update(|app, tx| app.keyboard_in(pane, tx));
    settle(&mut runtime);
    assert!(!shown(&runtime));
}

/// The servers of a scene count the ids of their tabs themselves, "Tower" from a hundred on: on the
/// window no two have the same. (A real server's are random.)
#[test]
fn the_tabs_of_two_scripted_servers_have_their_own_ids() {
    let mut runtime = crate::scene("two-servers");
    let main = runtime.state.main_mut().expect("Desk");
    for _ in 0..120 {
        main.new_tab();
    }
    let layout = main.layout().expect("what is open");
    let all: Vec<&str> = layout.tabs().map(|tab| tab.id.as_str()).collect();
    let each: std::collections::HashSet<&str> = all.iter().copied().collect();
    assert!(all.len() > 120, "{}", all.len());
    assert_eq!(all.len(), each.len());
}

/// Gives the first pane of a server of a scene the keyboard.
pub(crate) fn keyboard_to(runtime: &mut Runtime<App>, id: &str) {
    let there = runtime.state.machines.parked(id).expect("beside it");
    let pane = there.keyboard_pane();
    runtime.update(|app, tx| app.keyboard_in(pane, tx));
    settle(runtime);
}

/// A thread of a linked machine is read in the pane of its server, whoever has the keyboard: its
/// rows are built as they are scrolled to, when the other server may be the one in front.
#[test]
fn a_linked_thread_is_read_on_while_the_other_server_has_the_keyboard() {
    let mut runtime = crate::scene("two-servers-linked");
    let read = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let mut words = all.iter().filter_map(|one| one.text.as_deref());
        words.any(|text| text.contains("High water is at"))
    };
    assert!(read(&runtime));
    keyboard_to(&mut runtime, "env-tower");
    assert_eq!(runtime.state.main().expect("one").environment, "Tower");
    assert!(read(&runtime), "its rows are gone");
}

/// What fills the window hides the other server's conversation; shown again, it is where it was.
#[test]
fn a_conversation_beside_one_that_fills_the_window_keeps_its_place() {
    let mut runtime = crate::scene("two-servers-turns");
    keyboard_to(&mut runtime, "env-tower");
    let end = runtime.state.main().expect("one").current_turn();
    // Up over the conversation at the right.
    runtime.wheel(1000.0, 400.0, 6_000.0);
    settle(&mut runtime);
    let left = runtime.state.main().expect("one").current_turn();
    assert!(left.is_some() && left < end, "{left:?} {end:?}");
    keyboard_to(&mut runtime, "env-desk");
    // Not `click`, which first ends every movement and so goes to the end of what streams.
    let press = |runtime: &mut Runtime<App>, key: &str| {
        let (x, y) = runtime.find(key).expect("a button");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(runtime);
    };
    press(&mut runtime, "panel-toggle");
    for _ in 0..2 {
        press(&mut runtime, "panel-fill");
    }
    keyboard_to(&mut runtime, "env-tower");
    assert_eq!(runtime.state.main().expect("one").current_turn(), left);
}

/// A menu that is open when the keyboard goes to the other server is not there again when it
/// comes back.
#[test]
fn a_menu_does_not_come_back_with_the_keyboard() {
    let mut runtime = crate::scene("two-servers");
    let at = rune::PointerPress { x: 440.0, y: 130.0 };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("one");
        assert!(main.open_link_menu("https://example.invalid/manual", at));
    });
    settle(&mut runtime);
    keyboard_to(&mut runtime, "env-tower");
    keyboard_to(&mut runtime, "env-desk");
    let main = runtime.state.main().expect("one");
    assert_eq!(main.environment, "Desk");
    assert!(main.link_menu().is_none());
}

/// A picture that was enlarged is not over the thread again when its server gets the keyboard back.
#[test]
fn an_enlarged_picture_goes_with_the_keyboard() {
    let mut runtime = crate::scene("two-servers");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("one");
        main.open_diagram("graph TD", DIAGRAM, (10, 10));
    });
    settle(&mut runtime);
    assert!(runtime.find("preview").is_some());
    keyboard_to(&mut runtime, "env-tower");
    assert!(runtime.find("preview").is_none());
    keyboard_to(&mut runtime, "env-desk");
    assert_eq!(runtime.state.main().expect("one").environment, "Desk");
    assert!(runtime.find("preview").is_none());
}

/// What was typed in a dialog waits while the other server has the keyboard.
#[test]
fn a_dialog_waits_while_the_other_server_has_the_keyboard() {
    let mut runtime = crate::scene("two-servers");
    let words = |runtime: &Runtime<App>| {
        let dialog = runtime.state.main().expect("one").link_dialog();
        dialog.map(|dialog| dialog.reference.text.to_string())
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("one");
        main.open_link_dialog();
        let dialog = main.link_dialog_mut().expect("the dialog");
        dialog.reference.replace_text("#63".to_owned());
    });
    settle(&mut runtime);
    assert!(runtime.find("link-pull-dialog").is_some());
    keyboard_to(&mut runtime, "env-tower");
    assert!(runtime.find("link-pull-dialog").is_none());
    assert_eq!(words(&runtime), None);
    keyboard_to(&mut runtime, "env-desk");
    assert!(runtime.find("link-pull-dialog").is_some());
    assert_eq!(words(&runtime).as_deref(), Some("#63"));
}

/// "Save again" on the message of a server without the keyboard is heard.
#[test]
fn save_again_is_heard_on_a_server_beside() {
    let mut runtime = crate::scene("two-servers");
    let pane = { runtime.state.machines.parked("env-tower") }
        .expect("beside it")
        .keyboard_pane();
    runtime.update(|app, _| {
        app.main_with_mut(pane).expect("it").save_again = true;
    });
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    let there = runtime.state.main_with(pane).expect("it");
    assert!(!there.save_again);
}

/// A server that was left while its message stood says it from out of sight.
#[test]
fn save_again_is_heard_on_a_server_out_of_sight() {
    let mut runtime = crate::scene("light");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { talia_native::scenes::ALL.iter() }
            .find(|(name, _)| *name == "light")
            .expect("the scene");
        fill(app);
        app.name_scripted("env");
        let far = app.scripted_aside("env-far").expect("Far");
        far.notify(Notice::warning("Not saved").action("Save again", |main| {
            main.save_again = true;
        }));
    });
    settle(&mut runtime);
    runtime.click("action");
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    // The window stays where it is.
    assert_eq!(runtime.state.machines.current.as_deref(), Some("env"));
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    assert!(!far.save_again);
    // Nothing waits there for when it is shown again.
    runtime.update(|app, tx| {
        app.switch_machine("env-far", tx);
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(!runtime.state.main_mut().expect("Far").save_again);
}

/// Presses the secondary button on what stands in this server's pane.
fn secondary(two: &mut Two, at: usize, path: &str) {
    let path = two.find(at, path).unwrap_or_else(|| panic!("no {path}"));
    let (x, y) = two.runtime.find(&path).expect("its place");
    two.runtime.secondary_down(x, y);
    two.runtime.secondary_up(x, y);
    two.runtime.frame(FRAME);
}

fn key(two: &mut Two, key: Key) {
    two.runtime.key(KeyEvent::from(key));
    settle(&mut two.runtime);
}

/// The one on the right is worked in, then the one on the left: whichever a mistake would take,
/// one of the two shows it.
#[test]
fn what_is_typed_next_goes_to_the_server_where_the_list_or_the_menu_was() {
    let mut two = Two::side_by_side();
    for at in [B, A] {
        let other = [B, A][at];
        // A choice of the `@` list.
        two.click(at, "message");
        two.types("@note");
        // The row an older search found stands while the newer one is under way, and Return
        // takes no file of an older search.
        two.until("the file in the list", |two| {
            let list = two.of(at).and_then(|main| main.suggestions());
            list.is_some_and(|list| !list.loading)
                && two.find(at, "suggestion:path:notes.txt").is_some()
        });
        key(&mut two, Key::Enter);
        two.types("too");
        let own = two.draft(at);
        assert!(own.contains("notes.txt") && own.ends_with("too"), "{own}");
        // Escape from the menu of a tab.
        secondary(&mut two, at, "tab");
        assert!(two.of(at).is_some_and(|main| main.title_menu().is_some()));
        key(&mut two, Key::Down);
        key(&mut two, Key::Escape);
        assert!(two.of(at).is_some_and(|main| main.title_menu().is_none()));
        two.types("on");
        assert_eq!(two.draft(at), format!("{own}on"));
        // The next one begins with an empty message.
        for one in [at, other] {
            two.change(one, |main| main.draft = rune::TextEdit::new(""));
        }
        two.runtime.frame(FRAME);
    }

    // An answer in one's own words, while the same question is asked beside it.
    for at in [A, B] {
        two.click(at, "message");
        enter(&mut two.runtime, "wonder Which colour?");
    }
    two.until("both questions", |two| {
        two.find(A, "pill-answer").is_some() && two.find(B, "pill-answer").is_some()
    });
    for (at, words) in [(A, "Neither"), (B, "Both")] {
        two.click(at, "pill-answer");
        two.types(words);
    }
    let answers = [A, B].map(|at| two.of(at).map(|main| main.answer_field.text.to_string()));
    assert_eq!(answers, [Some("Neither".into()), Some("Both".into())]);
    assert_eq!([two.draft(A), two.draft(B)], ["", ""]);
    two.end();
}

#[test]
fn a_shell_gets_the_keyboard_back_from_its_search_and_its_menu_and_a_late_paste() {
    let mut two = Two::side_by_side();
    // The web app's name for the first terminal of a thread, so that both have the same.
    for at in [A, B] {
        two.click(at, "message");
        two.change(at, |main| {
            main.open_surface(Surface::Terminal("term-1".to_owned()));
        });
        two.until("the terminal", |two| {
            let main = two.of(at).expect("a server");
            { main.terminal("term-1") }.is_some_and(|term| term.screen.text().contains('$'))
        });
    }
    let grid = "screen:term-1";
    let does = |two: &mut Two, at: usize, words: &str| {
        enter(&mut two.runtime, &format!("echo {words} >> shell.txt"));
        two.until("the shell has done it", |two| {
            two.disk(at, "shell.txt").contains(words)
        });
        assert!(!two.disk([B, A][at], "shell.txt").contains(words));
    };
    let mac = cfg!(target_os = "macos");
    for at in [B, A] {
        two.click(at, grid);
        two.runtime.key(KeyEvent {
            key: Key::Command('f'),
            mods: Mods {
                cmd: true,
                logo: mac,
                ctrl: !mac,
                shift: !mac,
                ..Mods::default()
            },
        });
        settle(&mut two.runtime);
        assert!(two.find(at, "terminal-find:term-1").is_some());
        two.types("sig");
        key(&mut two, Key::Escape);
        assert!(two.find(at, "terminal-find:term-1").is_none());
        does(&mut two, at, &format!("searched{at}"));

        secondary(&mut two, at, grid);
        key(&mut two, Key::Escape);
        does(&mut two, at, &format!("escaped{at}"));

        // What the clipboard answers after the other server's shell was gone to.
        secondary(&mut two, at, grid);
        two.runtime.click("terminal-menu-Paste");
        two.runtime.frame(FRAME);
        let reads = two.runtime.take_clipboard_read_requests();
        let id = reads.last().expect("the clipboard is read").id;
        two.click([B, A][at], grid);
        let late = ClipboardContent::new(format!("echo late{at} >> shell.txt"));
        two.runtime.complete_clipboard_read(id, late);
        two.runtime.frame(FRAME);
        two.click(at, grid);
        key(&mut two, Key::Enter);
        let words = format!("late{at}");
        two.until("the paste", |two| {
            two.disk(at, "shell.txt").contains(&words)
        });
        assert!(!two.disk([B, A][at], "shell.txt").contains(&words));
    }
    two.end();
}

/// A page that runs has its number in the key that takes the keyboard.
#[test]
fn no_page_of_one_server_has_the_number_of_one_of_another() {
    let mut two = Two::side_by_side();
    let numbers = [A, B, A, B].map(|at| two.change(at, Main::watch_number));
    let all: std::collections::HashSet<u64> = numbers.into_iter().collect();
    assert_eq!(all.len(), 4, "{numbers:?}");
    two.end();
}

/// Runs git in `folder` with the temporary home and returns what it prints.
fn git(home: &Path, folder: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("HOME", home)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// The project is a repository with a change, and has a place to push to.
fn as_repository(home: &Home) {
    let user = home.path().join("home");
    let folder = home.path().join("project");
    let remote = home.path().join("remote.git");
    std::fs::create_dir_all(&user).expect("the home");
    let identity = "[user]\n\tname = Keeper\n\temail = keeper@example.invalid\n";
    std::fs::write(user.join(".gitconfig"), identity).expect("who commits");
    let run = |folder: &Path, args: &[&str]| git(&user, folder, args);
    let bare = remote.to_str().expect("a path");
    run(home.path(), &["init", "--quiet", "--bare", bare]);
    run(&folder, &["init", "--quiet", "--initial-branch=main"]);
    run(&folder, &["add", "-A"]);
    run(&folder, &["commit", "--quiet", "--message=start"]);
    run(&folder, &["remote", "add", "origin", bare]);
    let push = ["push", "--quiet", "--set-upstream", "origin", "main"];
    run(&folder, &push);
    std::fs::write(folder.join("notes.txt"), "changed\n").expect("a change");
}

/// Both servers have the same folder's name, branch and file, and only one is asked.
#[test]
fn a_commit_and_a_push_are_of_the_checkout_of_the_server_with_the_keyboard() {
    let mut two = Two::with(as_repository).put_side_by_side();
    let last = |two: &Two, at: usize, folder: &str| {
        let home = two.homes[at].path();
        let args = ["log", "-1", "--format=%s", "main"];
        git(&home.join("home"), &home.join(folder), &args)
    };
    let changed = |two: &Two, at: usize| {
        let status = two.of(at).and_then(Main::git);
        status.is_some_and(|status| status.has_changes)
    };
    two.until("both changes", |two| changed(two, A) && changed(two, B));
    let send = |two: &mut Two| {
        two.runtime.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ctrl: !cfg!(target_os = "macos"),
                logo: cfg!(target_os = "macos"),
                ..Mods::default()
            },
        });
        settle(&mut two.runtime);
    };

    // The dialog of the one that loses the keyboard, as by a notification, is not over the other
    // and takes no key. It is there again with what was written.
    two.click(A, "message");
    two.change(A, Main::open_commit_dialog);
    settle(&mut two.runtime);
    two.runtime.click("commit-message");
    two.types("of the first");
    let panes = [A, B].map(|at| two.of(at).expect("a server").keyboard_pane());
    let to = |two: &mut Two, at: usize| {
        two.runtime.update(|app, tx| app.keyboard_in(panes[at], tx));
        settle(&mut two.runtime);
        assert_eq!(two.front(), at);
    };
    to(&mut two, B);
    assert!(two.runtime.find("commit-message").is_none());
    send(&mut two);
    two.types("x");
    assert_eq!(
        [last(&two, A, "project"), last(&two, B, "project")],
        ["start", "start"]
    );
    to(&mut two, A);
    two.runtime.click("commit-message");
    send(&mut two);
    two.until("the commit", |two| !changed(two, A));
    assert_eq!(last(&two, A, "project"), "of the first");
    assert_eq!(last(&two, B, "project"), "start");
    assert!(changed(&two, B));

    // The question before a push is of the first, and so is what is answered.
    two.click(B, "message");
    two.change(B, Main::open_commit_dialog);
    settle(&mut two.runtime);
    two.runtime.click("commit-message");
    two.types("of the second");
    send(&mut two);
    two.until("the other commit", |two| !changed(two, B));
    let ahead = |two: &Two, at: usize| two.of(at).and_then(Main::git).map(|git| git.ahead);
    // The files are clean before the server says that the commit is done.
    two.until("both have one to push", |two| {
        [ahead(two, A), ahead(two, B)] == [Some(1), Some(1)]
            && two.of(B).is_some_and(|main| !main.git_busy())
    });
    two.change(B, |main| main.run_git(Stacked::Push));
    settle(&mut two.runtime);
    two.runtime.click("question-continue");
    two.until("the push", |two| ahead(two, B) == Some(0));
    assert_eq!(last(&two, B, "remote.git"), "of the second");
    assert_eq!(last(&two, A, "remote.git"), "start");
    assert_eq!(ahead(&two, A), Some(1));
    two.end();
}

/// A page is a tab of the thread it was opened for: each side has its own server's.
#[test]
fn a_page_of_each_side_is_its_own_servers() {
    let mut two = Two::side_by_side();
    for at in [A, B] {
        two.click(at, "message");
        two.change(at, |main| main.open_page(Page::Pulls));
        settle(&mut two.runtime);
        assert_eq!(two.front(), at);
        assert_eq!(two.of(at).and_then(Main::page), Some(Page::Pulls));
    }
    let layout = two.of(B).and_then(Main::layout).expect("tabs");
    let pages = { layout.tabs() }.filter(|tab| matches!(tab.content, Content::Page { .. }));
    assert_eq!(pages.count(), 2);
    two.click(B, "pull-search");
    two.types("lamp");
    assert_eq!(two.of(B).expect("a server").pulls.search.text, "lamp");
    two.end();
}

/// The row of tabs, its panes and what stands beside a thread are the window's: a thread of
/// another server is opened beside them, and its tab leads back to where it was.
#[test]
fn one_row_has_the_threads_of_both() {
    let mut two = Two::new();
    let titles = |two: &Two, at: usize| -> Vec<Option<String>> {
        let main = two.of(at).expect("a server");
        let tabs = main.layout().into_iter().flat_map(Layout::tabs);
        tabs.map(|tab| main.server_of(tab).map(str::to_owned))
            .collect()
    };
    let ids = two.ids.clone();
    let [one, other] = ids.map(Some);
    let own = two.change(B, |main| {
        let tab = main
            .layout()
            .and_then(Layout::tab)
            .expect("a tab")
            .id
            .clone();
        // A side with nothing in it yet, which has the keyboard.
        main.new_pane(Direction::Right);
        tab
    });
    settle(&mut two.runtime);
    let panes = |two: &Two, at: usize| {
        let layout = two.of(at).and_then(Main::layout).expect("tabs");
        layout.workspace().panes().count()
    };
    let before = (titles(&two, B).len(), panes(&two, B));
    assert_eq!(before.1, 2);
    until(&mut two.runtime, "the row", |runtime| {
        runtime.find("one/card").is_some()
    });
    two.runtime.click("one/card");
    two.until("the thread of the first", |two| {
        two.front() == A && two.find(A, "message").is_some()
    });
    assert_eq!(panes(&two, A), 2);
    assert_eq!(titles(&two, A), titles(&two, B));
    let all = titles(&two, A);
    assert!(all.contains(&one) && all.contains(&other), "{all:?}");
    // The tab of the second is there and gives it the keyboard.
    two.change(A, |main| main.show_tab(&own));
    settle(&mut two.runtime);
    assert_eq!(two.front(), B);
    assert_eq!(two.of(B).and_then(Main::thread_id), Some("two"));
    // So it is after a restart.
    let shown = titles(&two, B);
    two.runtime = started(&two.store);
    two.until("the same tabs", |two| {
        two.shown() == Some(B) && two.of(B).is_some_and(|main| main.thread().is_some())
    });
    assert_eq!(titles(&two, B), shown);
    two.end();
}

/// The tab of the other server's thread is pressed, or comes forward when the one before it is
/// closed: it is gone to, and no tab is made for its thread on the server that was left.
#[test]
fn going_to_a_tab_of_the_other_server_makes_none_on_the_one_that_is_left() {
    let tabs = |two: &Two| -> Vec<(String, Option<String>)> {
        let main = two.of(B).expect("a server");
        let tabs = main.layout().into_iter().flat_map(Layout::tabs);
        tabs.map(|tab| (tab.id.clone(), main.server_of(tab).map(str::to_owned)))
            .collect()
    };
    for closes in [false, true] {
        let mut two = Two::side_by_side();
        let before = tabs(&two);
        let of = |at: usize| {
            let mut of_server = before
                .iter()
                .filter(|(_, of)| of.as_ref() == Some(&two.ids[at]));
            of_server.next().expect("its tab").0.clone()
        };
        let (own, other) = (of(A), of(B));
        let (inside, end) = match closes {
            true => (format!("thread-tab:{own}/"), "/close".to_owned()),
            false => (String::new(), format!("thread-tab:{other}")),
        };
        let pressed = {
            let elements = two.runtime.elements();
            let mut paths = elements.iter().map(|one| &*one.path);
            let found = paths.find(|path| path.contains(&inside) && path.ends_with(&end));
            found.expect("a tab or its cross").to_owned()
        };
        two.runtime.click(&pressed);
        two.until("the other", |two| {
            two.front() == B && two.find(B, "message").is_some()
        });
        settle(&mut two.runtime);
        let mut left = before.clone();
        left.retain(|(tab, _)| !closes || *tab != own);
        assert_eq!(tabs(&two), left);
        assert_eq!(two.of(B).and_then(Main::thread_id), Some("two"));
        two.end();
    }
}

/// The tab with the keyboard is of a server that could not be reached. Who presses in another pane
/// works there from then on: a new tab comes there too.
#[test]
fn a_press_takes_the_keyboard_from_the_tab_of_a_server_that_is_not_there() {
    let mut runtime = crate::scene("two-servers-away");
    let main = |runtime: &Runtime<App>| runtime.state.main().expect("a server").pane_key();
    let own = main(&runtime);
    let away = {
        let main = runtime.state.main().expect("a server");
        let mut tabs = main.layout().into_iter().flat_map(Layout::tabs);
        let away = tabs.find(|tab| main.server_of(tab) == Some("env-cellar"));
        away.expect("the tab of the one that is away").id.clone()
    };
    runtime.update(|app, _| app.main_mut().expect("a server").show_tab(&away));
    settle(&mut runtime);
    let focused = |runtime: &Runtime<App>| {
        let layout = runtime.state.main().and_then(Main::layout).expect("tabs");
        let pane = layout.pane().expect("a pane");
        (format!("pane:{}", pane.id), pane.tabs.len())
    };
    let (elsewhere, _) = focused(&runtime);
    assert_ne!(elsewhere, own);

    let elements = runtime.elements();
    let mut paths = elements.iter().map(|one| one.path.to_string());
    let field = paths.find(|path| path.contains(&own) && path.ends_with("/message"));
    drop(elements);
    runtime.click(&field.expect("its field"));
    runtime.frame(FRAME);
    let (there, tabs) = focused(&runtime);
    assert_eq!(there, own);
    runtime.update(|app, _| app.main_mut().expect("a server").new_tab());
    settle(&mut runtime);
    assert_eq!(focused(&runtime), (own, tabs + 1));
}

/// The server stays away, so nothing on its pane changes: the press has to say why.
#[test]
fn try_again_says_why_a_server_beside_the_others_cannot_be_opened() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let mut runtime = crate::scene_with(
        folder.clone(),
        "two-servers-away",
        talia_native::SIZE,
        || talia_native::scenes::NOW,
    );
    let mut said = || {
        runtime.click("try-again");
        settle(&mut runtime);
        let main = runtime.state.main().expect("a server");
        let (_, title, _) = main.notices_said().into_iter().next().expect("a notice");
        title
    };
    assert_eq!(
        said(),
        "Could not open “Cellar”. It is not saved on this device, or cannot be read there."
    );
    // Another build of the app has put its token where this one cannot look.
    let keychain = Arc::new(crate::keychain::Keychain::default());
    let session = Session {
        origin: "https://env-cellar.example.test".to_owned(),
        environment_id: "env-cellar".to_owned(),
        label: "Cellar".to_owned(),
        token: "made-up".into(),
    };
    let store = Store::new(folder).kept_in(keychain);
    store.save(&session).expect("saved");
    assert_eq!(
        said(),
        "Could not open “Cellar”. Its token is in the Keychain of the signed talia."
    );
}

/// An answer that comes late opens something on a server that is out of sight: beside the thread
/// a person is typing in, not in its place.
#[test]
fn what_opens_out_of_sight_takes_no_place_and_no_keyboard() {
    let mut two = Two::side_by_side();
    two.click(A, "message");
    two.types("on");
    let there = two.ids[B].clone();
    let tabs = |two: &Two| {
        let layout = two.of(A).and_then(Main::layout).expect("tabs");
        layout.tabs().count()
    };
    let before = tabs(&two);
    two.runtime.update(|app, _| {
        let main = app.scripted_aside(&there).expect("its screen");
        let project = main.view.shell.projects[0].id.clone();
        main.new_thread_in(&project);
    });
    settle(&mut two.runtime);
    two.types("e");
    assert_eq!((two.front(), &*two.draft(A)), (A, "one"));
    assert_eq!(two.of(A).and_then(Main::thread_id), Some("one"));
    assert_eq!(tabs(&two), before);
    two.end();
}

/// A thread is deleted on another device while it is typed in: what is typed next is not for the
/// thread of the other server that comes in its place.
#[test]
fn a_thread_that_goes_gives_its_keys_to_no_thread_of_another_server() {
    let mut two = Two::side_by_side();
    two.click(A, "message");
    two.types("for one");
    let server_session = &two.sessions[A];
    let gone = json!({"type": "thread.delete", "commandId": "gone", "threadId": "one"});
    two.tokio
        .block_on(call(server_session, "orchestration.dispatchCommand", &gone));
    two.until("the other", |two| {
        two.front() == B && two.find(B, "message").is_some()
    });
    settle(&mut two.runtime);
    two.types("more");
    assert_eq!(two.draft(B), "");
    // A press says that it is meant now.
    two.click(B, "message");
    two.types("two");
    assert_eq!(two.draft(B), "two");
    two.end();
}

/// Presses the link of the answer in this pane, or the right button on it and then Escape. Neither
/// gives anything there the caret.
fn press_the_link(two: &mut Two, at: usize, secondly: bool) {
    let link = LINKS[at];
    let (x, y) = two.runtime.find(link).expect("its place");
    two.runtime.pointer_move(x, y);
    settle(&mut two.runtime);
    if secondly {
        two.runtime.secondary_down(x, y);
        two.runtime.secondary_up(x, y);
        settle(&mut two.runtime);
        assert!(two.of(at).is_some_and(|main| main.link_menu().is_some()));
        key(two, Key::Escape);
        assert!(two.of(at).is_some_and(|main| main.link_menu().is_none()));
    } else {
        two.runtime.click(link);
        settle(&mut two.runtime);
    }
    assert_eq!(two.front(), at);
}

/// The address in the answer of each: a link is found in the window by it alone.
const LINKS: [&str; 2] = [
    "https://example.invalid/caret-a",
    "https://example.invalid/caret-b",
];

/// Has the server of this pane answer with its link.
fn ask_for_the_link(two: &mut Two, at: usize) {
    two.click(at, "message");
    enter(
        &mut two.runtime,
        &format!("See [the manual]({})", LINKS[at]),
    );
    two.until("the link", |two| {
        two.runtime.find(LINKS[at]).is_some()
            && two.talk(at).len() == 2
            && !two.of(at).is_some_and(Main::is_running)
    });
}

/// ⌘ or Ctrl with a key.
fn held(two: &mut Two, key: Key, shift: bool) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        logo: mac,
        ctrl: !mac,
        shift,
        ..Mods::default()
    };
    two.runtime.key(KeyEvent { key, mods });
    settle(&mut two.runtime);
}

/// The caret is in the pane of one server, and something is pressed in the other's that takes no
/// caret: no key does anything in the one while the person types in the other.
#[test]
fn a_press_beside_the_caret_lets_no_key_reach_the_other_server() {
    let mut two = Two::side_by_side();
    for at in [A, B] {
        ask_for_the_link(&mut two, at);
    }
    let said = [two.talk(A), two.talk(B)];
    for (at, other) in [(A, B), (B, A)] {
        for secondly in [false, true] {
            for one in [other, at] {
                two.change(one, |main| main.draft = rune::TextEdit::new(""));
                two.click(one, "message");
                two.types("half");
            }
            press_the_link(&mut two, other, secondly);
            held(&mut two, Key::Enter, false);
            assert_eq!([two.draft(A), two.draft(B)], ["half", "half"]);
            // The window's key puts away what is written in the pane that was pressed.
            held(&mut two, Key::Command('s'), false);
            assert_eq!(two.draft(at), "half");
            assert_eq!(two.draft(other), "");
            assert_eq!([two.talk(A), two.talk(B)], said);
            two.types("x");
            assert_eq!(two.draft(at), "half");
        }
    }

    // The digit is not for the question of the pane that was pressed.
    for at in [A, B] {
        two.change(at, |main| main.draft = rune::TextEdit::new(""));
    }
    two.click(B, "message");
    enter(&mut two.runtime, "wonder Which colour?");
    two.until("the question", |two| two.find(B, "choice:1").is_some());
    // From here on a digit would answer it.
    two.runtime.frame(1.0);
    for secondly in [false, true] {
        two.click(A, "message");
        press_the_link(&mut two, B, secondly);
        two.runtime.key(KeyEvent {
            key: Key::Text("2".to_owned()),
            mods: Mods {
                alt: true,
                ctrl: cfg!(target_os = "macos"),
                ..Mods::default()
            },
        });
        settle(&mut two.runtime);
        let answer = two.of(B).and_then(Main::answer).expect("the question");
        assert!(answer.selected.is_empty(), "{secondly}");
    }
    two.end();
}

/// The shell of the one has the caret, and a link of the other is pressed: what is typed is for
/// neither shell, and ⌘W closes nothing of the first.
#[test]
fn a_press_beside_a_shell_of_another_server_takes_the_keys_from_it() {
    for secondly in [false, true] {
        let mut two = Two::side_by_side();
        ask_for_the_link(&mut two, B);
        two.click(A, "message");
        two.change(A, |main| {
            main.open_surface(Surface::Terminal("term-1".to_owned()));
        });
        two.until("the terminal", |two| {
            let main = two.of(A).expect("a server");
            { main.terminal("term-1") }.is_some_and(|term| term.screen.text().contains('$'))
        });
        two.click(A, "screen:term-1");
        press_the_link(&mut two, B, secondly);
        two.types("echo stray");
        held(&mut two, Key::Command('w'), false);
        let main = two.of(A).expect("the first stays on the window");
        let shell = main.terminal("term-1").expect("its shell stays");
        assert!(!shell.screen.text().contains("stray"));
        // The keyboard may be in the pane of its thread now.
        assert!(two.runtime.find("screen:term-1").is_some());
        two.end();
    }
}

/// Another server can get the keyboard without a press, such as from a notification.
#[test]
fn a_key_is_for_the_server_with_the_caret_when_another_got_the_keyboard() {
    let mut two = Two::side_by_side();
    two.click(B, "message");
    two.types("of the second");
    two.click(A, "message");
    two.types("of the first");
    // As a notification's press begins, before anything takes the caret.
    let pane = two.of(B).expect("the second").keyboard_pane();
    two.runtime.update(|app, tx| app.keyboard_in(pane, tx));
    assert_eq!(two.front(), B);
    key(&mut two, Key::Enter);
    two.until("the first's answer", |two| {
        two.has_said(A, "You said: of the first")
    });
    assert_eq!(two.front(), A);
    assert_eq!(two.draft(B), "of the second");
    assert_eq!(two.talk(B), Vec::<String>::new());
    two.end();
}

/// Finding 224: what has the focus in the pane of one server goes away, and the other's thread
/// runs with a button to stop it. Nothing goes on in there.
#[test]
fn what_goes_away_in_the_pane_of_a_server_leaves_no_key_to_the_other() {
    let mut two = Two::side_by_side();
    two.click(B, "message");
    enter(&mut two.runtime, "wait for me");
    two.types("half");
    two.until("the second works", |two| {
        two.of(B).is_some_and(Main::is_running)
    });
    let has_caret = |two: &mut Two, at: usize| {
        let pane = { two.of(at) }.and_then(|main| main.pane_ref(main.keyboard_pane()));
        let key = format!("pane:{}", pane.expect("its pane").place());
        let mut there = false;
        two.runtime.update(|_, tx| there = tx.focus_within(&key));
        there
    };
    // The page comes last: it takes the place of the thread.
    for way in ["menu", "dialog", "card", "page"] {
        two.change(A, |main| main.draft = rune::TextEdit::new(""));
        two.click(A, "message");
        if way == "card" {
            enter(&mut two.runtime, "need a permission");
            two.until("the approval", |two| two.asks(A));
            // As a person comes to it without a pointer.
            let mut at = String::new();
            let mut steps = 0;
            while !at.ends_with("approve") {
                steps += 1;
                assert!(steps < 200, "Tab never comes to the approval");
                two.runtime.key(KeyEvent::from(Key::Tab));
                two.runtime.frame(FRAME);
                two.runtime
                    .update(|_, tx| at = tx.focused().unwrap_or_default().to_owned());
            }
            settle(&mut two.runtime);
        }
        assert!(has_caret(&mut two, A), "{way}");
        match way {
            "menu" => two.change(A, |main| main.open_title_menu("one", None, now())),
            "dialog" => two.change(A, |main| main.open_snooze_form("one", now())),
            "card" => {
                two.change(A, |main| {
                    let request = main.approvals().next().map(|one| one.request.to_string());
                    main.decide(&request.expect("it asks"), Decision::Accept);
                });
                two.until("it is allowed", |two| two.has_said(A, "I was allowed to."));
            }
            _ => two.change(A, |main| main.open_page(Page::Pulls)),
        }
        settle(&mut two.runtime);
        if matches!(way, "menu" | "dialog") {
            key(&mut two, Key::Escape);
            assert!(has_caret(&mut two, A), "{way}");
        }
        assert!(!has_caret(&mut two, B), "{way}");
        assert_eq!(two.front(), A, "{way}");
        key(&mut two, Key::Text(" ".to_owned()));
        key(&mut two, Key::Escape);
        // It closes the tab of the first, which is there to be closed only with the page.
        if way == "page" {
            held(&mut two, Key::Command('w'), false);
        }
        let other = two.of(B).expect("the second stays");
        assert_eq!(other.thread_id(), Some("two"), "{way}");
        assert!(other.is_running(), "{way}");
        assert_eq!(two.draft(B), "half", "{way}");
    }
    two.end();
}

/// Each server on the window says its own: a message stays with it, as it was said, and is not
/// said again at every look.
#[test]
fn a_message_stays_with_the_server_that_said_it() {
    let mut two = Two::side_by_side();
    let said = [A, B].map(|at| {
        two.change(at, |main| {
            main.notify(Notice::error(format!("No {}", THREADS[at])).text("Not possible."))
        })
    });
    let front = two.front();
    let other = format!("/notices:{}/", two.ids[1 - front]);
    for _ in 0..5 {
        two.runtime.update(|_, _| ());
        two.runtime.frame(FRAME);
        let elements = two.runtime.elements();
        let cards = elements.iter().filter(|one| one.role == "alert");
        let mut paths: Vec<&str> = cards.map(|one| &*one.path).collect();
        paths.sort_unstable();
        assert_eq!(paths.len(), 2, "{paths:?}");
        for (at, region) in [(front, "/notices/"), (1 - front, other.as_str())] {
            let card = format!("{region}notice-{}", said[at]);
            assert!(paths.iter().any(|one| one.ends_with(&card)), "{paths:?}");
        }
    }
    let shown = two.said();
    for thread in THREADS {
        assert_eq!(shown.matches(&format!("No {thread}")).count(), 1, "{shown}");
    }
    // Neither has the name of a server before its words.
    assert!(!shown.contains(": Not possible."), "{shown}");
    two.end();
}

/// The place of a message of the server beside is free after its moment, also when the one in front
/// has a message that stays for longer.
#[test]
fn a_message_beside_that_left_frees_its_place_in_time() {
    // Whichever server is asked last: the other's message, which stays longer, must not win.
    for leaves in [0, 1] {
        let mut two = Two::side_by_side();
        let id = two.change(leaves, |main| main.notify(Notice::error("Leaves")));
        two.change(1 - leaves, |main| main.notify(Notice::error("Stays")));
        settle(&mut two.runtime);
        two.change(leaves, |main| main.dismiss_notice(id));
        two.runtime.frame(FRAME);
        let stands = |two: &Two| {
            { two.runtime.elements().into_iter() }
                .any(|one| one.key.as_deref() == Some("message-gone"))
        };
        assert!(stands(&two), "its place takes a press: {leaves}");
        std::thread::sleep(std::time::Duration::from_millis(300));
        // Only what the window was asked to wake for.
        two.runtime.frame(0.3);
        two.runtime.frame(FRAME);
        assert!(!stands(&two), "its place is free: {leaves}");
        two.end();
    }
}

impl Two {
    /// A new thread on this server, in which an agent answers without anybody looking.
    fn turn_elsewhere(&self, at: usize, id: &str) {
        let server = self.servers[at].as_ref().expect("it runs");
        let session = &self.sessions[at];
        let message = serde_json::json!({
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": format!("say-{id}"), "threadId": id, "messageId": format!("said-{id}"),
            "text": "hello", "attachments": [], "deliveryIntent": "auto",
            "dispatchMode": {"type": "start_immediately"},
        });
        self.tokio.block_on(async {
            server.create_thread(session, id, id).await;
            talia_native_testing::call(session, "orchestration.dispatchCommand", &message).await;
        });
    }

    /// The button of the message on the window, whichever server says it.
    fn action(&self) -> Option<String> {
        let elements = self.runtime.elements();
        let mut paths = elements
            .iter()
            .filter(|one| !one.exiting)
            .map(|one| &one.path);
        let found = paths.find(|path| path.ends_with("/content/words/actions/action"));
        found.map(ToString::to_string)
    }

    fn press_action(&mut self) {
        wait_out_a_double_click(&mut self.runtime);
        let button = self.action().expect("a message with a button");
        self.runtime.click(&button);
        self.runtime.frame(FRAME);
    }

    fn open(&self, at: usize) -> Option<&str> {
        let thread = self.of(at).and_then(|main| main.thread());
        thread.map(|thread| thread.id.as_str())
    }
}

/// "Open thread" of a message opens it at once, also when the keyboard went to the other server
/// since it was said, and the message goes once its thread is in sight.
#[test]
fn a_message_of_the_other_server_opens_its_thread_and_goes_when_that_is_seen() {
    let mut two = Two::side_by_side();
    two.change(A, |main| {
        main.choose_alerts(talia_native_client::alerts::Preferences {
            mode: talia_native_client::alerts::Mode::Off,
            only_when_needed: false,
            in_app: true,
            join_requests: true,
        });
    });
    two.runtime.update(|_, _| ());
    two.turn_elsewhere(B, "third");
    two.until("the message", |two| two.action().is_some());
    two.click(B, "message");
    assert_eq!(two.front(), B);
    two.press_action();
    two.until("its thread", |two| two.open(B) == Some("third"));
    two.until("no message", |two| two.action().is_none());

    // Said by the first again, and its thread is opened from the list.
    two.click(A, "message");
    two.turn_elsewhere(B, "fourth");
    two.until("the next message", |two| two.action().is_some());
    two.click(B, "message");
    two.until("the thread in the list", |two| {
        two.runtime.find("fourth/card").is_some()
    });
    wait_out_a_double_click(&mut two.runtime);
    two.runtime.click("fourth/card");
    two.until("it is open", |two| two.open(B) == Some("fourth"));
    two.until("the message is gone", |two| two.action().is_none());
    two.end();
}

/// A thread link of the other server asks first; the answer counts wherever the keyboard is by
/// then.
#[test]
fn a_link_asked_about_by_one_server_opens_after_the_keyboard_went_to_the_other() {
    let mut two = Two::side_by_side();
    {
        let server = two.servers[B].as_ref().expect("it runs");
        let made = server.create_thread(&two.sessions[B], "third", "third");
        two.tokio.block_on(made);
    }
    two.until("the thread in the list", |two| {
        two.runtime.find("third/card").is_some()
    });
    let link = format!("talia://threads/{}/third", two.ids[B]);
    two.runtime.update(|app, tx| {
        app.open_link(link, tx).expect("taken");
    });
    two.until("the question", |two| two.action().is_some());
    let asked = std::time::Instant::now();
    two.click(B, "message");
    // A question takes no press in its first half second, which the app counts on the real clock
    // here.
    two.until("the question takes a press", |_| {
        asked.elapsed() > std::time::Duration::from_millis(700)
    });
    two.press_action();
    two.until("the linked thread", |two| two.open(B) == Some("third"));
    two.end();
}

/// A folder from the command line becomes a project of the server that had the keyboard then,
/// and its new thread comes up although the keyboard went on before the server answered.
#[test]
fn a_folder_opened_on_one_server_comes_up_after_the_keyboard_went_to_the_other() {
    let mut two = Two::side_by_side();
    let folder = two.homes[A].path().join("boathouse");
    std::fs::create_dir_all(&folder).expect("the folder");
    let added = |two: &Two| {
        let main = two.of(A)?;
        let mut projects = main.view.shell.projects.iter();
        let project = projects.find(|one| one.title == "boathouse")?;
        let draft = main.new_draft()?;
        (draft.row.project_id == project.id).then_some(())
    };
    two.servers[A].as_ref().expect("it runs").freeze();
    let target = folder.to_string_lossy().into_owned();
    two.runtime.update(|app, tx| {
        app.open_from_outside(target, tx).expect("taken");
    });
    two.until("the folder is on its way", |two| {
        two.runtime.state.outside_waiting() == 0
    });
    two.click(B, "message");
    assert_eq!(two.front(), B);
    two.servers[A].as_ref().expect("it runs").go_on();
    two.until("the new thread of the folder", |two| {
        two.front() == A && added(two).is_some()
    });
    two.end();
}

#[test]
fn retry_on_a_row_sends_again_to_the_server_of_its_pane() {
    let mut two = Two::side_by_side();
    two.click(B, "message");
    two.types("break down");
    two.runtime.key(KeyEvent::from(Key::Enter));
    two.until("the failure's row", |two| two.find(B, "retry").is_some());
    assert!(two.find(B, "failed-run").is_none(), "no strip beside it");
    assert!(two.find(A, "retry").is_none());
    let runs = |two: &Two, at| {
        let thread = two.of(at).and_then(|main| main.thread());
        thread.map_or(0, |thread| thread.runs.len())
    };
    assert_eq!((runs(&two, A), runs(&two, B)), (0, 1));

    // The other pane has the keyboard as Retry is pressed.
    two.click(A, "message");
    assert_eq!(two.front(), A);
    wait_out_a_double_click(&mut two.runtime);
    two.click(B, "retry");
    two.until("the run sent again", |two| runs(two, B) == 2);
    two.until("its failure", |two| two.find(B, "retry").is_some());
    assert_eq!(runs(&two, A), 0);
    two.end();
}

/// The same against real servers: the page's session is asked, and its changes are made, on the
/// machine that is not on the window, and its answers are heard there.
#[test]
fn a_settings_page_of_the_server_that_is_not_shown_saves_on_that_one() {
    let mut two = Two::with(|home| {
        std::fs::write(home.path().join("feature-flags"), "secret_providers").expect("the flag");
    });
    let here = two.front();
    let there = 1 - here;
    let id = two.ids[there].clone();
    two.runtime
        .update(|app, _| app.open_settings_of(&id, talia_native::app::settings::Page::Secrets));
    two.until("leave to change", |two| {
        two.runtime.find("secret-add").is_some()
    });
    two.runtime.click("secret-add");
    two.runtime.frame(FRAME);
    for (field, words) in [
        ("secret-name", "Vault"),
        ("secret-account", "example.1password.com"),
    ] {
        two.runtime.click(field);
        two.runtime.frame(FRAME);
        two.types(words);
    }
    two.runtime.click("secret-save");
    two.until("the new row", |two| {
        two.runtime.find("secret-provider-vault").is_some()
    });
    let saved = |at: usize| {
        let file = two.homes[at].path().join("base/userdata/settings.json");
        std::fs::read_to_string(file).unwrap_or_default()
    };
    assert!(saved(there).contains("example.1password.com"));
    assert!(!saved(here).contains("example.1password.com"));
    assert_eq!(two.front(), here);
    two.end();
}

/// The tabs of the window as server and thread, in order.
fn chats(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let layout = runtime.state.main().and_then(Main::layout).expect("tabs");
    let chat = |tab: &talia_native_client::tabs::Tab| match &tab.content {
        Content::Chat(Target::Thread(of)) => Some((of.environment.clone(), of.thread.clone())),
        _ => None,
    };
    layout.tabs().filter_map(chat).collect()
}

/// A thread of "Desk" moved to "Tower".
fn moved_away(runtime: &mut Runtime<App>) {
    let desk = runtime.state.screen_of_mut("env-desk").expect("Desk");
    let shell = Arc::make_mut(&mut desk.view.shell);
    let row = { shell.threads.iter_mut() }.find(|row| row.id == "t1");
    Arc::make_mut(row.expect("a thread")).handoff = Some(Arc::new(Handoff {
        state: "departed".to_owned(),
        handoff_id: "h1".to_owned(),
        environment_id: "env-tower".to_owned(),
        label: "Tower".to_owned(),
        thread_id: Some("t4".to_owned()),
        last_error: None,
    }));
}

/// Several turns of the window, in which it looks at what is in front.
fn turns(runtime: &mut Runtime<App>) {
    for _ in 0..4 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(runtime);
    }
}

/// Closing the tab of a thread that moved here brings the copy that was left on the other server
/// to the front. That one was followed by itself, so the tab came back each time.
#[test]
fn a_moved_thread_stays_closed_and_the_copy_that_was_left_shows() {
    let there = |thread: &str| ("env-tower".to_owned(), thread.to_owned());
    for by_key in [false, true] {
        for followed in [true, false] {
            let mut runtime = crate::scene("two-servers");
            runtime.update(|app, _| {
                let desk = app.screen_of_mut("env-desk").expect("Desk");
                desk.open_thread("t1");
            });
            settle(&mut runtime);
            if followed {
                moved_away(&mut runtime);
            } else {
                // As after a restart: both are open, and nobody knows that one was followed.
                runtime.update(|app, tx| {
                    let tower = app.screen_of_mut("env-tower").expect("Tower");
                    tower.open_thread("t4");
                    app.open_moved("env-tower", "t4", tx);
                });
                assert_eq!(chats(&runtime).len(), 2);
                settle(&mut runtime);
                moved_away(&mut runtime);
            }
            turns(&mut runtime);
            let what = format!("by key: {by_key}, followed: {followed}");
            let front = |runtime: &Runtime<App>| runtime.state.machines.current.clone();
            assert!(chats(&runtime).contains(&there("t4")), "{what}");
            assert_eq!(front(&runtime).as_deref(), Some("env-tower"), "{what}");

            if by_key {
                let mac = cfg!(target_os = "macos");
                let mods = Mods {
                    cmd: true,
                    ctrl: !mac,
                    logo: mac,
                    ..Mods::default()
                };
                let key = Key::Command('w');
                runtime.key(KeyEvent { key, mods });
            } else {
                let main = runtime.state.main().expect("main");
                let shown = main.tab_pane().and_then(|pane| pane.active.clone());
                let inside = format!("thread-tab:{}/", shown.expect("its tab"));
                let elements = runtime.elements();
                let cross = { elements.iter() }
                    .find(|one| one.path.contains(&inside) && one.path.ends_with("/close"));
                let cross = cross.expect("a cross").path.clone();
                runtime.click(&cross);
            }
            turns(&mut runtime);
            assert!(!chats(&runtime).contains(&there("t4")), "{what}");
            // One that was followed came in the place of the copy, not beside it.
            if !followed {
                assert_eq!(front(&runtime).as_deref(), Some("env-desk"), "{what}");
                let shown = runtime.state.main().and_then(Main::thread_id);
                assert_eq!(shown, Some("t1"), "{what}");
            }

            // Chosen again, it takes the person after it again.
            runtime.update(|app, tx| {
                if followed {
                    app.open_moved("env-desk", "t1", tx);
                } else {
                    let main = app.main_mut().expect("main");
                    main.open_beside("t1", Direction::Right);
                }
            });
            turns(&mut runtime);
            assert!(chats(&runtime).contains(&there("t4")), "{what}");
            assert_eq!(front(&runtime).as_deref(), Some("env-tower"), "{what}");
        }
    }
}
