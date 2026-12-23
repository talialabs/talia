//! The tabs of the panel beside a page.

use rune::{Key, KeyEvent, PointerButton, Runtime};
use talia_native::app::App;
use talia_native::app::pulls::Chosen;
use talia_native::pulls_scenes;

use crate::pulls::{heard, press, row};
use crate::{scene, settle};

/// What the tabs say, from the left; the shown one with a star.
fn tabs(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let shown = elements
        .iter()
        .find(|one| one.key.as_deref() == Some("panel-shown"));
    let tabs = elements.iter().filter(|one| one.role == "tab");
    let tabs = tabs.filter(|one| one.path.contains("panel-tabs"));
    tabs.filter_map(|one| {
        let name = one.accessible_name.clone()?;
        let under = shown.is_some_and(|shown| shown.path.starts_with(&format!("{}/", one.path)));
        Some(format!("{name}{}", if under { "*" } else { "" }))
    })
    .collect()
}

/// The page of all pull requests with three of them opened, the last one shown.
fn three() -> Runtime<App> {
    let mut runtime = scene("light");
    press(&mut runtime, "open-pulls");
    pulls_scenes::answer(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    for number in [44, 42, 40] {
        press(&mut runtime, &row(number));
    }
    runtime
}

#[test]
fn pull_requests_that_are_opened_stand_as_tabs_and_are_chosen() {
    let mut runtime = three();
    assert_eq!(tabs(&runtime), ["#44", "#42", "#40*"]);
    press(&mut runtime, "panel-tab:github.com:Harbour/Lighthouse#44");
    assert_eq!(tabs(&runtime), ["#44*", "#42", "#40"]);
    heard(&mut runtime, "pullRequests.detail", pulls_scenes::detail());
    // One that is open already is chosen, and gets no second tab.
    press(&mut runtime, &row(42));
    assert_eq!(tabs(&runtime), ["#44", "#42*", "#40"]);
}

#[test]
fn a_closed_tab_leaves_its_place_to_the_one_after_it() {
    let mut runtime = three();
    press(&mut runtime, "panel-tab:github.com:Harbour/Lighthouse#42");
    press(&mut runtime, "pulls-close");
    assert_eq!(tabs(&runtime), ["#44", "#40*"]);
    // One that is not shown goes without another being chosen.
    press(&mut runtime, "panel-close:github.com:Harbour/Lighthouse#44");
    assert_eq!(tabs(&runtime), ["#40*"]);
    press(&mut runtime, "pulls-close");
    assert!(runtime.find("pulls-beside").is_none());
    assert_eq!(tabs(&runtime), Vec::<String>::new());
}

/// Picks an entry of the menu of the tab of this number.
fn pick(runtime: &mut Runtime<App>, number: u64, entry: &str) {
    let (x, y) = runtime.find(&tab(number)).expect("the tab");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(runtime);
    press(runtime, &format!("panel-tab-menu-{entry}"));
}

fn tab(number: u64) -> String {
    format!("panel-tab:github.com:Harbour/Lighthouse#{number}")
}

#[test]
fn the_menu_of_a_tab_closes_the_others_those_to_the_right_or_all() {
    let mut runtime = three();
    pick(&mut runtime, 42, "right");
    // The shown one was among them: the one that was pressed is shown.
    assert_eq!(tabs(&runtime), ["#44", "#42*"]);
    press(&mut runtime, &row(40));
    pick(&mut runtime, 42, "others");
    assert_eq!(tabs(&runtime), ["#42*"]);
    press(&mut runtime, &row(40));
    pick(&mut runtime, 42, "close");
    assert_eq!(tabs(&runtime), ["#40*"]);
    press(&mut runtime, &row(44));
    pick(&mut runtime, 40, "all");
    assert!(runtime.find("pulls-beside").is_none());
    assert_eq!(tabs(&runtime), Vec::<String>::new());
}

#[test]
fn a_tab_is_dragged_to_another_place() {
    let mut runtime = three();
    let from = runtime.find(&tab(40)).expect("the tab");
    let to = runtime.find(&tab(44)).expect("the tab");
    runtime.pointer_down(from.0, from.1);
    runtime.pointer_move((from.0 + to.0) / 2.0, to.1);
    runtime.pointer_move(to.0, to.1);
    runtime.pointer_up(to.0, to.1);
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), ["#40*", "#44", "#42"]);
}

#[test]
fn the_middle_button_closes_a_tab() {
    let mut runtime = three();
    let (x, y) = runtime.find(&tab(42)).expect("the tab");
    runtime.button_down(x, y, PointerButton::Middle);
    runtime.button_up(x, y, PointerButton::Middle);
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), ["#44", "#40*"]);
}

#[test]
fn the_key_that_closes_a_tab_closes_the_shown_one_of_the_panel_first() {
    let mut runtime = three();
    let mut key = KeyEvent::from(Key::Text("w".to_owned()));
    key.mods.cmd = true;
    runtime.key(key.clone());
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), ["#44", "#42*"]);
    runtime.key(key.clone());
    runtime.key(key);
    settle(&mut runtime);
    assert!(runtime.find("pulls-beside").is_none());
    assert!(runtime.find("pull-list").is_some());
}

#[test]
fn the_panel_of_the_issues_page_holds_issues_and_pull_requests() {
    let issue = |number: u64| format!("github github.com harbour/lighthouse {number}");
    let mut runtime = scene("issue");
    assert_eq!(tabs(&runtime), ["#41*"]);
    press(&mut runtime, &format!("issue:{}", issue(38)));
    assert_eq!(tabs(&runtime), ["#41", "#38*"]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_pull_in_panel(Chosen {
        project: "p1".to_owned(),
        host: "github.com".to_owned(),
        repository: "Harbour/Lighthouse".to_owned(),
        number: 44,
    });
    settle(&mut runtime);
    assert_eq!(tabs(&runtime), ["#41", "#38", "#44*"]);
    heard(&mut runtime, "pullRequests.detail", pulls_scenes::detail());
    assert!(runtime.find("pull-page").is_some());
    assert!(runtime.find("issue-detail").is_none());
    press(&mut runtime, &format!("panel-tab:{}", issue(41)));
    assert_eq!(tabs(&runtime), ["#41*", "#38", "#44"]);
    assert!(runtime.find("issue-detail").is_some());
    assert!(runtime.find("pull-page").is_none());
    press(&mut runtime, "panel-tab:github.com:Harbour/Lighthouse#44");
    press(&mut runtime, "issue-close");
    assert_eq!(tabs(&runtime), ["#41", "#38*"]);
}
