//! Tabs and split panes: several threads, terminals, diffs and pages at once, kept over a restart.

use std::collections::BTreeSet;
use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::{SIZE, host_with};
use talia_native_client::shell::ThreadRow;
use talia_native_client::tabs::Where;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, scene, settle};

/// ⌘ on macOS, Control elsewhere, with a letter.
fn press(runtime: &mut Runtime<App>, letter: char, shift: bool) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        shift,
        ..Mods::default()
    };
    let key = Key::Command(letter);
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// The tabs' titles, the shown one in brackets.
fn tabs(runtime: &Runtime<App>) -> Vec<String> {
    let main = main_of(runtime);
    let Some(pane) = main.tab_pane() else {
        return Vec::new();
    };
    { pane.tabs.iter() }
        .map(|tab| {
            let title = main.tab_name(tab).title.into_owned();
            if pane.active.as_ref() == Some(&tab.id) {
                format!("[{title}]")
            } else {
                title
            }
        })
        .collect()
}

fn title(runtime: &Runtime<App>, thread: &str) -> String {
    let row = main_of(runtime).view.shell.thread(thread);
    row.expect("a thread").title.clone()
}

/// The path of the tab with this place.
fn tab(runtime: &Runtime<App>, index: usize) -> String {
    let pane = main_of(runtime).tab_pane().expect("tabs");
    format!("thread-tab:{}", pane.tabs[index].id)
}

fn focused(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements();
    let focused = elements.iter().find(|element| element.focused);
    focused.map(|one| one.path.clone()).unwrap_or_default()
}

pub(crate) fn answer_last(runtime: &mut Runtime<App>) {
    let number = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Call { number, .. } => Some(*number),
        _ => None,
    });
    let number = number.expect("a call");
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .heard(Event::Answered {
                number,
                answer: Ok(serde_json::json!({})),
            });
    });
    settle(runtime);
}

#[test]
fn another_thread_comes_in_the_place_of_the_open_one_whose_tabs_come_back_with_it() {
    let mut runtime = scene("tabs");
    let four = title(&runtime, "t4");
    let last = tab(&runtime, 2);
    click(&mut runtime, &last);
    let before = tabs(&runtime);
    assert!(before[2].starts_with('['), "{before:?}");
    click(&mut runtime, "t4/card");
    assert_eq!(tabs(&runtime), [format!("[{four}]")]);
    // A second click changes nothing.
    click(&mut runtime, "t4/card");
    assert_eq!(tabs(&runtime), [format!("[{four}]")]);
    click(&mut runtime, "t1/card");
    assert_eq!(tabs(&runtime), before);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
}

#[test]
fn what_is_written_stays_with_its_thread() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("for the first".to_owned())));
    click(&mut runtime, "t4/card");
    assert_eq!(&*main_of(&runtime).draft.text, "");
    // The message field has the keyboard at once.
    assert!(
        focused(&runtime).contains("/message/"),
        "{}",
        focused(&runtime)
    );
    runtime.key(KeyEvent::from(Key::Text("for the second".to_owned())));
    click(&mut runtime, "t1/card");
    assert_eq!(&*main_of(&runtime).draft.text, "for the first");
    // Also past another tab of the thread, and with the conversation closed.
    let file = tab(&runtime, 2);
    click(&mut runtime, &file);
    let talk = tab(&runtime, 0);
    click(&mut runtime, &talk);
    assert_eq!(&*main_of(&runtime).draft.text, "for the first");
    press(&mut runtime, 'w', false);
    click(&mut runtime, "t4/card");
    assert_eq!(&*main_of(&runtime).draft.text, "for the second");
    click(&mut runtime, "t1/card");
    assert_eq!(&*main_of(&runtime).draft.text, "for the first");
}

#[test]
fn the_keys_open_close_and_bring_back() {
    let mut runtime = scene("tabs");
    let before = tabs(&runtime);
    press(&mut runtime, 't', false);
    assert_eq!(main_of(&runtime).page(), Some(Page::NewTab));
    assert_eq!(tabs(&runtime)[1], "[New tab]");
    assert!(runtime.find("message").is_none());
    // Closing it goes to the tab that takes its place; that is the web app's rule.
    press(&mut runtime, 'w', false);
    assert_eq!(main_of(&runtime).page(), None);
    assert_eq!(tabs(&runtime).len(), 3);
    let last = tab(&runtime, 2);
    click(&mut runtime, &last);
    let with_file = tabs(&runtime);
    press(&mut runtime, 'w', false);
    assert_eq!(tabs(&runtime).len(), 2);
    press(&mut runtime, 't', true);
    assert_eq!(tabs(&runtime), with_file);
    // With the conversation all goes, and comes back.
    let first = tab(&runtime, 0);
    click(&mut runtime, &first);
    assert_eq!(tabs(&runtime), before);
    press(&mut runtime, 'w', false);
    assert_eq!(tabs(&runtime), ["[New tab]"]);
    press(&mut runtime, 't', true);
    assert_eq!(tabs(&runtime), before);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
}

#[test]
fn the_last_tab_leaves_a_new_one_which_stays() {
    let mut runtime = scene("tools");
    press(&mut runtime, 'w', false);
    assert_eq!(tabs(&runtime), ["[New tab]"]);
    assert_eq!(main_of(&runtime).thread_id(), None);
    assert!(matches!(actions(&runtime).last(), Some(Action::Open(None))));
    press(&mut runtime, 'w', false);
    assert_eq!(tabs(&runtime), ["[New tab]"]);
    // A project starts a thread in its place.
    runtime.click("start:p2");
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), ["[New thread]"]);
    assert!(main_of(&runtime).new_draft().is_some());
    let first = title(&runtime, "t1");
    click(&mut runtime, "t1/card");
    assert_eq!(tabs(&runtime), [format!("[{first}]")]);
}

#[test]
fn escape_closes_a_new_tab() {
    let mut runtime = scene("tabs");
    runtime.click("new-tab");
    settle(&mut runtime);
    assert_eq!(tabs(&runtime).len(), 4);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(tabs(&runtime).len(), 3);
}

#[test]
fn the_thread_beside_a_settled_one_stays_alone() {
    let mut runtime = scene("beside-approval");
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    runtime.update(|app, _| {
        app.main_mut().unwrap().thread_key("s");
    });
    answer_last(&mut runtime);
    assert_eq!(main_of(&runtime).panes().len(), 1);
    assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
}

#[test]
fn a_new_thread_takes_the_place_of_the_only_tab_when_its_thread_is_settled() {
    let mut runtime = scene("tools");
    let project = main_of(&runtime).thread_row().unwrap().project_id.clone();
    runtime.update(|app, _| {
        // Nothing else is there to go to.
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row| row.id == "t1");
        view.shell = shell.into();
        main.show_at_once(view);
        main.row_action("t1", RowAction::Settle);
    });
    answer_last(&mut runtime);
    assert_eq!(tabs(&runtime), ["[New thread]"]);
    let main = main_of(&runtime);
    assert!(main.new_draft().is_some());
    assert_eq!(main.thread_row().unwrap().project_id, project);
}

#[test]
fn a_thread_that_is_gone_from_the_list_takes_its_side_along() {
    let mut runtime = scene("beside-two");
    let sides = |runtime: &Runtime<App>| main_of(runtime).panes().len();
    let without = |runtime: &mut Runtime<App>, gone: &str| {
        runtime.update(|app, _| {
            let main = app.main_mut().unwrap();
            let mut view = main.view.clone();
            let mut shell = (*view.shell).clone();
            shell.threads.retain(|row: &Arc<ThreadRow>| row.id != gone);
            view.shell = shell.into();
            main.show_at_once(view);
        });
        settle(runtime);
    };
    without(&mut runtime, "t4");
    assert_eq!(sides(&runtime), 2);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    without(&mut runtime, "t1");
    assert_eq!(sides(&runtime), 1);
    assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
    // The last one leaves a new thread, not a tab whose thread cannot be read.
    without(&mut runtime, "t3");
    assert_eq!(tabs(&runtime), ["[New thread]"]);
    assert!(main_of(&runtime).new_draft().is_some());
}

/// The server comes back with a whole list that lacks one thread, whose stream it refuses.
fn older_list(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row: &Arc<ThreadRow>| row.id != "t1");
        shell.lists += 1;
        view.shell = shell.into();
        if let Some(thread) = view.thread.as_mut().filter(|thread| thread.id == "t1") {
            Arc::make_mut(thread).problem = Some("This thread is no longer available.".to_owned());
        }
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn an_open_thread_that_an_older_list_lacks_stays_readable_with_what_was_typed() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    crate::enter_text(&mut runtime, "Light the lamp");
    let before = tabs(&runtime);
    let title = main_of(&runtime).thread_row().unwrap().title.clone();
    older_list(&mut runtime);
    assert_eq!(tabs(&runtime), before);
    let main = main_of(&runtime);
    assert_eq!(main.thread_id(), Some("t1"));
    assert_eq!(main.draft.text, "Light the lamp");
    assert_eq!(main.thread_row().unwrap().title, title);
    assert!(!main.rows.is_empty());
    assert!(runtime.find("sync-failed").is_some());

    // Also through what comes next, until the server says what became of it.
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        view.shell = Arc::new((*view.shell).clone());
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), before);
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().unwrap()).clone();
        thread.put_away = true;
        view.thread = Some(thread.into());
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(tabs(&runtime).len(), 1);
    assert_ne!(main_of(&runtime).thread_id(), Some("t1"));
}

#[test]
fn words_for_a_thread_that_an_older_list_lacks_can_be_gone_back_to() {
    let mut runtime = scene("tabs");
    runtime.click("message");
    crate::enter_text(&mut runtime, "Light the lamp");
    runtime.update(|app, _| app.main_mut().unwrap().open_row("t3"));
    settle(&mut runtime);
    older_list(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
    runtime.update(|app, _| app.main_mut().unwrap().open_row("t1"));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert_eq!(main_of(&runtime).draft.text, "Light the lamp");
    assert!(runtime.find("message").is_some());
}

#[test]
fn an_open_thread_that_comes_back_to_the_list_is_the_lists_again() {
    let mut runtime = scene("tabs");
    let listed = main_of(&runtime).view.shell.clone();
    older_list(&mut runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        let mut shell = (*listed).clone();
        shell.lists += 2;
        view.shell = shell.into();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    // It leaves by an event now: that is said of it.
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row: &Arc<ThreadRow>| row.id != "t1");
        view.shell = shell.into();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_ne!(main_of(&runtime).thread_id(), Some("t1"));
}

#[test]
fn a_side_chat_opens_beside_its_thread_and_never_as_a_thread_of_its_own() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        // It was a thread of its own before the list said whose it is.
        main.open_row("t4");
        main.open_row("t3");
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        for row in &mut shell.threads {
            if row.id == "t4" {
                let row = Arc::make_mut(row);
                (row.kin.parent, row.kin.side_chat) = (Some("t1".to_owned()), true);
            }
        }
        view.shell = shell.into();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let titles = ["t1", "t3"].map(|id| title(&runtime, id));
    assert_eq!(tabs(&runtime), [format!("[{}]", titles[1])]);
    runtime.update(|app, _| app.main_mut().unwrap().open_row("t4"));
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), [format!("[{}]", title(&runtime, "t4"))]);
    let side = Surface::Side("t4".to_owned());
    assert_eq!(main_of(&runtime).surface(), Some(&side));
    // It closes first, then the thread's tab.
    press(&mut runtime, 'w', false);
    assert_eq!(main_of(&runtime).surface(), None);
    assert_eq!(tabs(&runtime), [format!("[{}]", titles[0])]);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
}

#[test]
fn a_new_tab_does_not_answer_the_thread_behind_it() {
    let mut runtime = scene("approval");
    press(&mut runtime, 't', false);
    let asked = actions(&runtime).len();
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), asked);
}

/// A server with three threads, and where the app keeps things.
fn three_threads(tokio: &tokio::runtime::Runtime, home: &Home) -> (Server, Store) {
    let (server, session) = tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        for (id, title) in [("one", "First"), ("two", "Second"), ("three", "Third")] {
            server.create_thread(&session, id, title).await;
        }
        (server, session)
    });
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("a session");
    (server, store)
}

fn start(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    until(&mut runtime, "a thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime
}

#[test]
fn the_tabs_are_there_after_a_restart() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, store) = three_threads(&tokio, &home);
    let mut runtime = start(&store);
    let act = |runtime: &mut Runtime<App>, act: &dyn Fn(&mut talia_native::app::Main)| {
        runtime.update(|app, _| act(app.main_mut().unwrap()));
        runtime.frame(FRAME);
    };
    act(&mut runtime, &|main| {
        main.open_row("two");
        for path in ["a.rs", "b.rs"] {
            main.open_surface(Surface::File(path.to_owned()));
        }
        // One becomes a tab, the other stays in the panel.
        let tab = main.tab_pane().and_then(|pane| pane.active.clone());
        main.move_windows(&[tab.unwrap()], Where::Tabs);
    });
    let two = crate::drag::order(&runtime);
    assert_eq!(two, "two file:b.rs*! | file:a.rs*");
    act(&mut runtime, &|main| main.open_row("one"));
    assert_eq!(crate::drag::order(&runtime), "one*!");
    drop(runtime);

    let mut runtime = start(&store);
    assert_eq!(crate::drag::order(&runtime), "one*!");
    act(&mut runtime, &|main| main.open_row("two"));
    assert_eq!(crate::drag::order(&runtime), two);
    // Also one that was closed.
    act(&mut runtime, &|main| {
        main.close_shown_tab();
    });
    assert_eq!(crate::drag::order(&runtime), "two*! | file:a.rs*");
    drop(runtime);
    let mut runtime = start(&store);
    press(&mut runtime, 't', true);
    let back = crate::drag::order(&runtime);
    assert!(back.contains("file:b.rs*!"), "{back}");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn terminals_are_there_after_a_restart_also_those_put_away() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, store) = three_threads(&tokio, &home);
    let open = |runtime: &mut Runtime<App>, thread: &str| {
        runtime.update(|app, _| app.main_mut().unwrap().open_thread(thread));
        until(runtime, "the thread", |runtime| {
            main_of(runtime).thread().is_some()
        });
    };
    let mut runtime = start(&store);
    let mut terminals = Vec::new();
    for thread in ["one", "two"] {
        open(&mut runtime, thread);
        runtime.update(|app, _| app.main_mut().unwrap().new_terminal());
        runtime.frame(FRAME);
        terminals.push(main_of(&runtime).held_terminal().unwrap().to_owned());
    }
    drop(runtime);

    let mut runtime = start(&store);
    let below = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let panes = main.panes().into_iter();
        let held = |main: &talia_native::app::Main| {
            let thread = main.thread_id()?.to_owned();
            Some((thread, main.held_terminal()?.to_owned()))
        };
        let held = panes.filter_map(|pane| main.with_pane(pane, held).flatten());
        held.collect::<Vec<_>>()
    };
    let [first, second] = &terminals[..] else {
        panic!("two terminals");
    };
    assert_eq!(below(&runtime), [("two".to_owned(), second.clone())]);
    open(&mut runtime, "one");
    assert_eq!(below(&runtime), [("one".to_owned(), first.clone())]);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A thread that goes elsewhere takes its side along, and the page in front goes on as it was.
#[test]
fn a_page_is_still_followed_after_the_side_of_a_thread_that_went() {
    let mut runtime = scene("workflows");
    let page = main_of(&runtime).pane();
    let own = main_of(&runtime).tab_pane().and_then(|pane| pane.talk());
    let own = own.expect("its thread").thread.clone();
    let other = if own == "t3" { "t4" } else { "t3" };
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        main.open_to_side(other);
        main.focus_pane(page);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    let follows = |runtime: &Runtime<App>| {
        let mut open = BTreeSet::new();
        for action in actions(runtime) {
            match action {
                Action::Follow { number, follow } if follow.method == "workflows.subscribe" => {
                    open.insert(*number);
                }
                Action::Unfollow { number } => {
                    open.remove(number);
                }
                _ => {}
            }
        }
        open.len()
    };
    assert_eq!(follows(&runtime), 1);
    let main = main_of(&runtime);
    let mut shell = (*main.view.shell).clone();
    // The page has none itself.
    assert_eq!(main.thread_id(), None);
    shell.threads.retain(|row| row.id != other);
    let mut view = main.view.clone();
    view.shell = Arc::new(shell);
    runtime.update(|app, tx| app.main_mut().expect("main").show(view, tx));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), Some(Page::Workflows));
    assert_eq!(follows(&runtime), 1);
}

/// A right press on the tab with this place, which opens its menu.
fn menu_of_tab(runtime: &mut Runtime<App>, index: usize) {
    let path = tab(runtime, index);
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(&path));
    let [x, y, w, h] = found.expect("the tab").rect;
    runtime.secondary_down(x + w * 0.7, y + h / 2.0);
    runtime.secondary_up(x + w * 0.7, y + h / 2.0);
    settle(runtime);
}

/// The open menu's entries, from the top.
fn entries(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let items = elements.iter().filter(|one| one.role == "menuitem");
    items.filter_map(|one| one.label.clone()).collect()
}

#[test]
fn the_menu_of_a_files_tab_copies_its_path() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        main.open_project_file("src/wick.rs", None, false);
        main.open_project_file("src/lamp.rs", None, true);
    });
    settle(&mut runtime);
    let at = main_of(&runtime).tab_pane().expect("tabs").tabs.len() - 1;
    menu_of_tab(&mut runtime, at);
    // A file that is only looked at can be kept, and its own come before the tab's.
    let order = [
        "Keep open",
        "Copy path",
        "Move to tab",
        "Move below the chat",
        "Fill the window",
        "Close",
        "Close others",
    ];
    assert_eq!(entries(&runtime), order);
    crate::appearance::click(&mut runtime, "tab-keep");
    menu_of_tab(&mut runtime, at);
    assert_eq!(entries(&runtime), order[1..]);
    crate::appearance::click(&mut runtime, "tab-copy-path");
    let copied = runtime.take_copy_request().expect("a copy").to_string();
    assert!(copied.ends_with("/src/lamp.rs"), "{copied}");
}

#[test]
fn a_side_chats_tab_opens_it_in_the_main_view() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        for row in shell.threads.iter_mut().filter(|row| row.id == "t4") {
            let row = Arc::make_mut(row);
            (row.kin.parent, row.kin.side_chat) = (Some("t1".to_owned()), true);
        }
        view.shell = shell.into();
        main.show_at_once(view);
    });
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        main.open_surface(Surface::Side("t4".to_owned()));
    });
    settle(&mut runtime);
    let at = main_of(&runtime).tab_pane().expect("tabs").tabs.len() - 1;
    let count = tabs(&runtime).len();
    menu_of_tab(&mut runtime, at);
    assert_eq!(
        entries(&runtime).first().map(String::as_str),
        Some("Open in main view")
    );
    crate::appearance::click(&mut runtime, "tab-main-view");
    assert_eq!(main_of(&runtime).surface(), None);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert_eq!(tabs(&runtime).len(), count);
    // The next list of threads leaves it there.
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        view.shell = (*view.shell).clone().into();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));

    // With a window of its own, which is there after the next list too, and gone back to.
    let again = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().unwrap();
            let mut view = main.view.clone();
            view.shell = (*view.shell).clone().into();
            main.show_at_once(view);
        });
        settle(runtime);
    };
    let has = |runtime: &Runtime<App>, key: &str| {
        let layout = main_of(runtime).layout().unwrap();
        let there = layout.tabs().find(|tab| tab.content.key().contains(key));
        there.map(|tab| tab.id.clone())
    };
    runtime.update(|app, _| app.main_mut().unwrap().new_terminal());
    settle(&mut runtime);
    again(&mut runtime);
    assert!(has(&runtime, "terminal:").is_some());
    let chat = |runtime: &Runtime<App>| {
        let layout = main_of(runtime).layout().unwrap();
        let mut tabs = layout.tabs();
        let chat = tabs.find(|tab| {
            matches!(tab.content, talia_native_client::tabs::Content::Chat(_))
                && tab.content.thread().is_some_and(|one| one.thread == "t4")
        });
        chat.map(|tab| tab.id.clone())
    };
    let own = chat(&runtime).expect("its conversation");
    runtime.update({
        let own = own.clone();
        move |app, _| app.main_mut().unwrap().show_tab(&own)
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    // The person works on the other side.
    runtime.update(|app, _| app.main_mut().unwrap().open_to_side("t2"));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
    again(&mut runtime);
    assert_eq!(chat(&runtime), Some(own));
}

#[test]
fn after_the_last_row_is_settled_the_one_at_the_top_is_open() {
    let mut runtime = scene("tools");
    let order = main_of(&runtime).listed_order();
    let (top, last) = (order[0].clone(), order[order.len() - 1].clone());
    assert_ne!(top, last);
    runtime.update({
        let last = last.clone();
        move |app, _| app.main_mut().unwrap().open_row(&last)
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut().unwrap().thread_key("s");
    });
    settle(&mut runtime);
    answer_last(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(top.as_str()));
}
