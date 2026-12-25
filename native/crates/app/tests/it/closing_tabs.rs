//! The tab of a thread that is only looked at closes, whatever stands beside it.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native_client::tabs::{Content, Direction, Target};

use crate::drag::{order, tab};
use crate::window::main_of;
use crate::{scene, settle};

const THREAD: &str = "t1";

type Prepare = fn(&mut Main);

/// What can stand beside the thread, with the keyboard where opening it leaves it.
const BESIDE: &[(&str, Prepare)] = &[
    ("nothing", |_| ()),
    ("a terminal", Main::new_terminal),
    ("the changes", |main| main.open_surface(Surface::Diff)),
    ("the files", |main| main.open_surface(Surface::Files)),
    ("a file", |main| {
        main.open_project_file("src/wick.rs", None, false);
    }),
    ("subagents", |main| main.open_surface(Surface::Subagents)),
    ("a terminal and the changes", |main| {
        main.new_terminal();
        main.open_thread(THREAD);
        main.open_surface(Surface::Diff);
    }),
    ("the changes filling the window", |main| {
        main.open_surface(Surface::Diff);
        main.open_thread(THREAD);
        main.fill(true);
    }),
    ("a new tab", |main| main.new_pane(Direction::Right)),
    ("a thread", |main| main.open_beside("t3", Direction::Right)),
    ("a thread below", |main| {
        main.open_beside("t3", Direction::Down)
    }),
    ("issues", |main| {
        main.new_pane(Direction::Right);
        main.open_page_from_launcher(Page::Issues);
    }),
];

fn has_tab(runtime: &Runtime<App>) -> bool {
    let layout = main_of(runtime).layout().expect("tabs");
    let is_its = |content: &Content| match content {
        Content::Chat(Target::Thread(thread)) => thread.thread == THREAD,
        _ => false,
    };
    layout.tabs().any(|tab| is_its(&tab.content))
}

/// The cross of the thread's tab, pressed as a hand does it.
fn cross(runtime: &mut Runtime<App>) {
    let (_, id, _) = tab(runtime, THREAD);
    let inside = format!("thread-tab:{id}/");
    let elements = runtime.elements();
    let found =
        { elements.iter() }.find(|one| one.path.contains(&inside) && one.path.ends_with("/close"));
    let path = found.expect("a cross").path.clone();
    runtime.click(&path);
}

fn key(runtime: &mut Runtime<App>) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    let key = Key::Command('w');
    runtime.key(KeyEvent { key, mods });
}

#[test]
fn a_thread_that_is_looked_at_closes_whatever_is_beside_it() {
    let mut stayed = Vec::new();
    for (what, prepare) in BESIDE {
        for (from, back) in [("there", false), ("the thread", true)] {
            for (how, close) in [("cross", cross as fn(&mut _)), ("key", key)] {
                // The key is for the tab with the keyboard.
                if how == "key" && !back {
                    continue;
                }
                let mut runtime = scene("tools");
                runtime.update(|app, _| prepare(app.main_mut().expect("main")));
                settle(&mut runtime);
                if back {
                    runtime.update(|app, _| app.main_mut().expect("main").open_thread(THREAD));
                    settle(&mut runtime);
                }
                let before = order(&runtime);
                close(&mut runtime);
                settle(&mut runtime);
                let after = order(&runtime);
                let at_once = has_tab(&runtime);
                // The server says something, as it does all the time.
                runtime.update(|app, tx| {
                    let main = app.main_mut().expect("main");
                    let view = main.view.clone();
                    main.show(view, tx);
                });
                settle(&mut runtime);
                if at_once || has_tab(&runtime) {
                    let later = order(&runtime);
                    stayed.push(format!(
                        "{what}, {how} from {from}: {before} -> {after} -> {later}"
                    ));
                }
            }
        }
    }
    assert!(stayed.is_empty(), "{}", stayed.join("\n"));
}
