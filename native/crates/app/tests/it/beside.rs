//! What stands beside a conversation, for the tests of all that has a tab there.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::{App, Main};
use talia_native_client::tabs::Where;

use crate::settle;
use crate::window::main_of;

/// Of every pane, what `look` says.
pub fn of_panes<T>(runtime: &Runtime<App>, look: impl Fn(&Main) -> T) -> Vec<T> {
    let main = main_of(runtime);
    let panes = main.panes().into_iter();
    panes
        .filter_map(|pane| main.with_pane(pane, &look))
        .collect()
}

/// The same of the pane with the conversation of what has the keyboard.
pub fn talk<T>(runtime: &Runtime<App>, look: impl Fn(&Main) -> T) -> T {
    let main = main_of(runtime);
    main.with_pane(main.talk_pane(), look).expect("a pane")
}

/// What is said at that conversation's field.
pub fn notice(runtime: &Runtime<App>) -> Option<String> {
    talk(runtime, |main| main.notice.clone())
}

/// The surfaces that are on the screen, by their ids. A terminal is not beside its thread.
pub fn shown(runtime: &Runtime<App>) -> Vec<String> {
    let shown = of_panes(runtime, |main| Some(main.held()?.surface.id()));
    let shown = shown.into_iter().flatten();
    shown.filter(|id| !id.starts_with("terminal:")).collect()
}

/// Drags the tab of a surface from beside the conversation onto the conversation's tab, so that it
/// lies over the conversation in one pane.
pub fn lay_over_conversation(runtime: &mut Runtime<App>, surface: &str) {
    let surface = tab(runtime, surface).expect("the surface's tab");
    let talk = of_panes(runtime, |main| {
        let mut tabs = main.tab_pane().into_iter().flat_map(|pane| &pane.tabs);
        let tab = tabs.find(|tab| main.held_of(tab).is_none())?;
        Some(format!("thread-tab:{}", tab.id))
    });
    let talk = talk.into_iter().flatten().next();
    let talk = talk.expect("the conversation's tab");
    let middle = |runtime: &Runtime<App>, key: &str| {
        let mut elements = runtime.elements().into_iter();
        let found = elements.find(|one| one.path.ends_with(key));
        let [x, y, width, height] = found.unwrap_or_else(|| panic!("no {key}")).rect;
        (x + width / 2.0, y + height / 2.0)
    };
    let (from, to) = (middle(runtime, &surface), middle(runtime, &talk));
    runtime.pointer_down(from.0, from.1);
    settle(runtime);
    runtime.pointer_move(to.0, to.1);
    settle(runtime);
    runtime.pointer_up(to.0, to.1);
    settle(runtime);
}

/// Brings the conversation to the front of its pane, where another tab lies over it.
pub fn open_conversation(runtime: &mut Runtime<App>) {
    let main = main_of(runtime);
    let mut tabs = main.tab_pane().into_iter().flat_map(|pane| &pane.tabs);
    let tab = tabs.find(|tab| main.held_of(tab).is_none());
    let key = format!("thread-tab:{}", tab.expect("the conversation's tab").id);
    runtime.click(&key);
    settle(runtime);
}

/// All tabs with a surface, pane after pane: the surface's id, and the key of the tab.
fn all(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let tabs = of_panes(runtime, |main| {
        let tabs = main.tab_pane().into_iter().flat_map(|pane| &pane.tabs);
        let tabs = tabs.filter_map(|tab| {
            let held = main.held_of(tab)?;
            Some((held.surface.id(), format!("thread-tab:{}", tab.id)))
        });
        tabs.collect::<Vec<_>>()
    });
    tabs.into_iter().flatten().collect()
}

pub fn tabs(runtime: &Runtime<App>) -> Vec<String> {
    all(runtime).into_iter().map(|(id, _)| id).collect()
}

/// The key of the tab of a surface.
pub fn tab(runtime: &Runtime<App>, surface: &str) -> Option<String> {
    let mut all = all(runtime).into_iter();
    all.find_map(|(id, key)| (id == surface).then_some(key))
}

/// The path of its cross.
pub fn cross(runtime: &Runtime<App>, surface: &str) -> String {
    let tab = tab(runtime, surface).unwrap_or_else(|| panic!("no tab of {surface}"));
    let tab = format!("{tab}/");
    let elements = runtime.elements();
    let mut paths = elements.iter().map(|one| one.path.to_string());
    let found = paths.find(|path| path.contains(&tab) && path.ends_with("/close"));
    found.expect("a cross")
}

pub fn command(runtime: &mut Runtime<App>, key: Key, alt: bool) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        alt,
        ..Mods::default()
    };
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// A new tab in the pane with the keyboard, by its key.
pub fn new_tab(runtime: &mut Runtime<App>) {
    command(runtime, Key::Command('t'), false);
    assert!(runtime.find("new-tab-list").is_some(), "a new tab");
}

/// A new tab in the side panel that has the keyboard, by its "+".
pub fn new_tab_in_panel(runtime: &mut Runtime<App>) {
    let plus = crate::split::inside(runtime, main_of(runtime).pane(), "new-tab");
    runtime.click(&plus);
    settle(runtime);
    assert!(runtime.find("new-tab-list").is_some(), "a new tab");
}

/// What is in the side panel, which is of one thread alone, stands among the tabs instead.
pub fn panel_to_tabs(main: &mut Main) {
    let panel = main.layout().and_then(|layout| layout.panel());
    let tabs = panel.into_iter().flat_map(|panel| &panel.tabs);
    let tabs: Vec<String> = tabs.map(|tab| tab.id.clone()).collect();
    if !tabs.is_empty() {
        main.move_windows(&tabs, Where::Tabs);
    }
}

/// The key that hides and shows what is beside the conversation.
pub fn toggle(runtime: &mut Runtime<App>) {
    command(runtime, Key::Command('b'), true);
}
