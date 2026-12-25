//! The pages: usage in the place of the panes, and issues, pull requests and workflows as tabs, one of each.

use std::cell::RefCell;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::pulls::{asked, press};
use crate::server::{now, until};
use crate::split::inside;
use crate::window::main_of;
use crate::{FRAME, scene, settle};

/// Every pane's tabs, the shown one in brackets, the pane with the keyboard last.
fn tabs(runtime: &Runtime<App>) -> Vec<Vec<String>> {
    let main = main_of(runtime);
    let front = main.pane();
    let mut panes = main.panes();
    panes.sort_by_key(|pane| *pane == front);
    let of = |main: &talia_native::app::Main| {
        let Some(pane) = main.tab_pane() else {
            return Vec::new();
        };
        let tabs = pane.tabs.iter().map(|tab| {
            let title = main.tab_name(tab).title.into_owned();
            if pane.active.as_ref() == Some(&tab.id) {
                format!("[{title}]")
            } else {
                title
            }
        });
        tabs.collect()
    };
    let panes = panes.into_iter();
    panes.filter_map(|pane| main.with_pane(pane, of)).collect()
}

fn has(runtime: &Runtime<App>, title: &str) -> usize {
    let tabs = tabs(runtime);
    let all = tabs.iter().flatten();
    all.filter(|one| one.trim_matches(['[', ']']) == title)
        .count()
}

fn command(runtime: &mut Runtime<App>, letter: char, shift: bool) {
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

fn change(runtime: &mut Runtime<App>, run: impl FnOnce(&mut talia_native::app::Main)) {
    let run = RefCell::new(Some(run));
    runtime.update(|app, _| {
        let run = run.borrow_mut().take().expect("once");
        run(app.main_mut().expect("the main screen"));
    });
    settle(runtime);
}

#[test]
fn choosing_a_thread_closes_the_page() {
    let mut runtime = scene("tools");
    assert!(runtime.find("open-usage").is_some());
    assert!(runtime.find("page-back").is_none());
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_page(Page::Usage);
    main.open_thread("t1");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), None);
}

#[test]
fn a_page_has_one_tab_and_the_way_back_leaves_it_there() {
    let mut runtime = scene("tools");
    let before = tabs(&runtime);
    press(&mut runtime, "open-issues");
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    assert_eq!(main_of(&runtime).thread_id(), None);
    assert_eq!(has(&runtime, "Issues"), 1);
    // The foot of the list is only the way back.
    assert!(runtime.find("open-issues").is_none());
    press(&mut runtime, "page-back");
    assert_eq!(main_of(&runtime).page(), None);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert_eq!(has(&runtime, "Issues"), 1);
    // The message field has the keyboard again.
    let elements = runtime.elements();
    let focused = { elements.iter() }.find(|one| one.focused);
    assert!(focused.is_some_and(|one| one.path.contains("/message")));
    // It is gone to, not opened twice.
    press(&mut runtime, "open-issues");
    assert_eq!(has(&runtime, "Issues"), 1);
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    // Closed, the thread stands alone again.
    command(&mut runtime, 'w', false);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    let plain = |tabs: Vec<Vec<String>>| tabs.concat().join(" ").replace('*', "");
    assert_eq!(plain(tabs(&runtime)), plain(before));
}

#[test]
fn a_new_tab_becomes_the_page_or_goes_to_it() {
    let mut runtime = scene("tools");
    command(&mut runtime, 't', false);
    let count = tabs(&runtime).concat().len();
    press(&mut runtime, "start-page:Pull requests");
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
    assert_eq!(tabs(&runtime).concat().len(), count);
    assert_eq!(has(&runtime, "New tab"), 0);
    // No workflows are switched on here.
    command(&mut runtime, 't', false);
    assert!(runtime.find("start-page:Workflows").is_none());
    press(&mut runtime, "start-page:Pull requests");
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
    assert_eq!(tabs(&runtime).concat().len(), count);
}

/// From a thread's new tab the lists begin with its project, each thread has its own, and from the
/// list of threads they are of all projects.
#[test]
fn a_page_of_a_thread_begins_with_its_project() {
    let mut runtime = scene("tools");
    let project = |runtime: &Runtime<App>, thread: &str| {
        let row = main_of(runtime).view.shell.thread(thread);
        row.expect("a thread").project_id.clone()
    };
    let (first, second) = (project(&runtime, "t1"), project(&runtime, "t2"));
    assert_ne!(first, second);
    let pulls = |runtime: &Runtime<App>| main_of(runtime).pulls.filter().project_id.clone();
    let hidden = |runtime: &Runtime<App>, project: &str| {
        let main = main_of(runtime);
        main.issues.filter().hidden.contains(project)
    };
    command(&mut runtime, 't', false);
    press(&mut runtime, "start-page:Pull requests");
    assert_eq!(pulls(&runtime).as_ref(), Some(&first));
    command(&mut runtime, 't', false);
    press(&mut runtime, "start-page:Issues");
    assert!(!hidden(&runtime, &first) && hidden(&runtime, &second));
    change(&mut runtime, |main| main.open_row("t2"));
    command(&mut runtime, 't', false);
    press(&mut runtime, "start-page:Pull requests");
    assert_eq!(pulls(&runtime).as_ref(), Some(&second));
    // All are chosen in the one thread, and the other one's stays as it was.
    change(&mut runtime, |main| main.set_pull_project(None));
    change(&mut runtime, |main| main.open_row("t1"));
    change(&mut runtime, |main| {
        let pane = main.tab_pane().expect("tabs");
        let tab = { pane.tabs.iter() }.find(|tab| main.tab_name(tab).title == "Pull requests");
        let tab = tab.expect("its page").id.clone();
        main.show_tab(&tab);
    });
    assert_eq!(pulls(&runtime).as_ref(), Some(&first));
    change(&mut runtime, |main| main.open_row("t2"));
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
    assert_eq!(pulls(&runtime), None);
    // The entry of the list shows all, also of a thread that has the page already.
    change(&mut runtime, |main| main.open_thread("t1"));
    press(&mut runtime, "open-pulls");
    assert_eq!(pulls(&runtime), None);
}

/// Closes the tab that is shown, as its cross does.
fn close_page_tab(runtime: &mut Runtime<App>) {
    change(runtime, |main| {
        let shown = main.tab_pane().and_then(|pane| pane.active.clone());
        main.close_tab(&shown.expect("a tab"));
    });
}

#[test]
fn a_closed_page_comes_back_with_what_was_chosen_on_it() {
    let mut runtime = scene("issue");
    let chosen = |runtime: &Runtime<App>| main_of(runtime).issues.selected().map(str::to_owned);
    let issue = chosen(&runtime);
    assert!(issue.is_some());
    let read = asked(&runtime, "issues.detail").len();
    // The key closes what is beside the list first, so the page's tab is closed itself.
    close_page_tab(&mut runtime);
    assert_eq!(has(&runtime, "Issues"), 0);
    assert!(runtime.find("issues-page").is_none());
    command(&mut runtime, 't', true);
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    assert_eq!(chosen(&runtime), issue);
    assert!(runtime.find("issues-beside").is_some());
    // Its text is read anew.
    assert!(asked(&runtime, "issues.detail").len() > read);
    // The button opens the list alone, as a page that nothing was asked of.
    close_page_tab(&mut runtime);
    press(&mut runtime, "open-issues");
    assert_eq!(chosen(&runtime), None);
}

#[test]
fn back_and_forward_go_through_the_pages() {
    let mut runtime = scene("tools");
    press(&mut runtime, "open-issues");
    change(&mut runtime, |main| main.open_page(Page::Pulls));
    change(&mut runtime, |main| main.open_thread("t4"));
    let mut seen = Vec::new();
    for back in [true, true, true, false, false, false] {
        assert!(main_of(&runtime).can_go(back));
        change(&mut runtime, |main| main.go(back));
        let main = main_of(&runtime);
        seen.push((main.page(), main.thread_id().map(str::to_owned)));
    }
    let (issues, pulls) = ((Some(Page::Issues), None), (Some(Page::Pulls), None));
    let thread = |id: &str| (None, Some(id.to_owned()));
    let wanted = [
        pulls.clone(),
        issues.clone(),
        thread("t1"),
        issues,
        pulls,
        thread("t4"),
    ];
    assert_eq!(seen, wanted);
    assert!(!main_of(&runtime).can_go(false));
    // A page that was closed since is opened again.
    change(&mut runtime, |main| main.go(true));
    command(&mut runtime, 'w', false);
    assert_eq!(has(&runtime, "Pull requests"), 0);
    while main_of(&runtime).page() != Some(Page::Pulls) {
        assert!(main_of(&runtime).can_go(true));
        change(&mut runtime, |main| main.go(true));
    }
    assert_eq!(has(&runtime, "Pull requests"), 1);
}

#[test]
fn beside_a_thread_a_page_stays_live_and_only_its_own_pane_has_its_keys() {
    let mut runtime = scene("beside-streaming");
    let thread = main_of(&runtime).pane();
    let panes = main_of(&runtime).panes();
    let other = { panes.into_iter() }.find(|pane| *pane != thread);
    let other = other.expect("another pane");
    change(&mut runtime, |main| {
        main.focus_pane(other);
        main.open_page(Page::Pulls);
    });
    assert_eq!(asked(&runtime, "pullRequests.list").len(), 1);
    assert!(runtime.find("pulls-page").is_some());
    // The thread has the keyboard: the page is still there, and is still told of its answers.
    change(&mut runtime, |main| main.focus_pane(thread));
    let main = main_of(&runtime);
    assert_eq!(main.page(), None);
    assert!(main.thread().is_some());
    assert!(main.shows_page(Page::Pulls));
    assert!(runtime.find("pulls-page").is_some());
    let field = inside(&runtime, thread, "message");
    runtime.click(&field);
    settle(&mut runtime);
    change(&mut runtime, talia_native::pulls_scenes::answer);
    assert!(!main_of(&runtime).pulls.groups().is_empty());
    // Escape and the arrows are the message field's.
    for key in [Key::Escape, Key::Down] {
        runtime.key(KeyEvent::from(key));
        settle(&mut runtime);
    }
    assert!(main_of(&runtime).shows_page(Page::Pulls));
    assert_eq!(main_of(&runtime).pane(), thread);
    // In the page Escape does not close its tab either. By its button, as a person goes there: that takes the caret along.
    press(&mut runtime, "open-pulls");
    assert_eq!(main_of(&runtime).pane(), other);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
    assert_eq!(has(&runtime, "Pull requests"), 1);
}

#[test]
fn a_page_is_dragged_from_the_foot_of_the_list_beside_the_thread() {
    let mut runtime = scene("tools");
    let main = main_of(&runtime);
    let frame = main.pane_frames()[0].frame;
    let from = <[f32; 2]>::from(runtime.find("open-issues").expect("the button"));
    let to = [
        frame.right as f32 - 20.0,
        f32::midpoint(frame.top as f32, frame.bottom as f32),
    ];
    runtime.pointer_move(from[0], from[1]);
    runtime.pointer_down(from[0], from[1]);
    settle(&mut runtime);
    for share in [0.5, 1.0] {
        let along = |from: f32, to: f32| from + (to - from) * share;
        runtime.pointer_move(along(from[0], to[0]), along(from[1], to[1]));
        settle(&mut runtime);
    }
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.panes().len(), 2);
    assert_eq!(main.page(), Some(Page::Issues));
    let threads = main.panes().into_iter();
    let mut threads = threads
        .filter_map(|pane| main.with_pane(pane, |main| main.thread_id().map(str::to_owned))?);
    assert_eq!(threads.next().as_deref(), Some("t1"));
    assert_eq!(asked(&runtime, "issues.list").len(), 1);
}

#[test]
fn the_pages_are_there_after_a_restart() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First").await;
        (server, session)
    });
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("a session");
    let start = || {
        let host = host_with(store.clone(), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        until(&mut runtime, "the tabs", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.view.shell.loaded && main.tab_pane().is_some())
        });
        runtime
    };
    let mut runtime = start();
    until(&mut runtime, "a thread", |runtime| {
        main_of(runtime).thread().is_some()
    });
    runtime.update(|app, _| app.main_mut().expect("main").open_page(Page::Issues));
    runtime.frame(FRAME);
    let before = tabs(&runtime);
    assert_eq!(before.concat().last().expect("a tab"), "[Issues]");
    drop(runtime);
    let runtime = start();
    assert_eq!(tabs(&runtime), before);
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    drop(runtime);
    tokio.block_on(server.kill());
}

fn focused(runtime: &Runtime<App>, at: &str) -> bool {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.focused);
    found.is_some_and(|one| one.path.contains(at))
}

/// Usage is open, beside the list, and has the keyboard.
fn with_usage() -> Runtime<App> {
    let mut runtime = scene("tools");
    press(&mut runtime, "open-usage");
    assert_eq!(main_of(&runtime).page(), Some(Page::Usage));
    let mut elements = runtime.elements().into_iter();
    let pane = elements.find(|one| one.key.as_deref() == Some("usage"));
    let pane = pane.expect("the page").rect;
    assert!(pane[0] > 0.0 && pane[1] == 0.0, "{pane:?}");
    assert_eq!((pane[0] + pane[2], pane[3]), SIZE);
    assert!(focused(&runtime, "usage"));
    runtime
}

#[test]
fn escape_back_the_cross_and_its_own_key_leave_the_usage_for_the_thread() {
    type Leave = fn(&mut Runtime<App>);
    let ways: [(&str, Leave); 4] = [
        ("Escape", |runtime| {
            runtime.key(KeyEvent::from(Key::Escape));
        }),
        ("Back", |runtime| runtime.click("back")),
        ("the cross", |runtime| runtime.click("close-usage")),
        ("its key", |runtime| {
            runtime.update(|app, tx| {
                let main = app.main_mut().expect("the main screen");
                assert!(main.run_command("usage.open", 0, tx));
            });
        }),
    ];
    for (name, leave) in ways {
        let mut runtime = with_usage();
        leave(&mut runtime);
        settle(&mut runtime);
        assert_eq!(main_of(&runtime).page(), None, "{name}");
        assert!(runtime.find("usage").is_none(), "{name}");
        assert_eq!(main_of(&runtime).thread_id(), Some("t1"), "{name}");
        assert!(focused(&runtime, "/message"), "{name}");
    }
}

#[test]
fn a_press_in_the_list_leaves_the_usage_for_that_thread() {
    // The open one and another.
    let other = {
        let elements = with_usage().elements();
        let cards = elements.iter().filter_map(|one| {
            let (_, id) = one.path.strip_suffix("/card")?.rsplit_once('/')?;
            one.path.contains("sidebar").then(|| id.to_owned())
        });
        { cards }.find(|id| id != "t1").expect("another thread")
    };
    for thread in ["t1", &other] {
        let mut runtime = with_usage();
        press(&mut runtime, &format!("{thread}/card"));
        assert_eq!(main_of(&runtime).page(), None, "{thread}");
        assert_eq!(main_of(&runtime).thread_id(), Some(thread));
    }
    let mut runtime = with_usage();
    press(&mut runtime, "open-pulls");
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
    assert!(runtime.find("usage").is_none());
}

#[test]
fn usage_and_the_settings_take_each_others_place() {
    let mut runtime = with_usage();
    press(&mut runtime, "open-settings");
    assert!(main_of(&runtime).settings_page().is_some());
    assert!(runtime.find("usage").is_none());
    assert!(focused(&runtime, "settings"));
    press(&mut runtime, "open-usage");
    assert!(main_of(&runtime).settings_page().is_none());
    assert!(runtime.find("settings").is_none());
    assert!(focused(&runtime, "usage"));
    // One step leads to the thread, not to the settings.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("settings").is_none());
    assert!(focused(&runtime, "/message"));
}

#[test]
fn the_sheet_of_shortcuts_opens_over_the_usage() {
    let mut runtime = with_usage();
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        assert!(main.run_command("layout.shortcutSheet", 0, tx));
    });
    settle(&mut runtime);
    let place = |key: &str| {
        let mut elements = runtime.elements().into_iter();
        elements.position(|one| one.key.as_deref() == Some(key))
    };
    let (page, sheet) = (place("usage"), place("shortcut-sheet"));
    // What is drawn later lies over what was drawn before.
    assert!(page.is_some() && page < sheet, "{page:?} {sheet:?}");
}

#[test]
fn in_a_narrow_window_the_usage_covers_the_list() {
    let mut runtime = crate::scene_in("tools", (700.0, 860.0), || talia_native::scenes::NOW);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_usage(talia_native::scenes::NOW);
    settle(&mut runtime);
    let mut elements = runtime.elements().into_iter();
    let pane = elements.find(|one| one.key.as_deref() == Some("usage"));
    assert_eq!(pane.expect("the page").rect, [0.0, 0.0, 700.0, 860.0]);
}
