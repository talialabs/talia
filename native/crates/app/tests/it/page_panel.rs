//! The tabs of the panel beside a page.

use rune::Runtime;
use talia_native::app::App;
use talia_native::pulls_scenes;

use crate::pulls::{heard, press, row};
use crate::{scene, settle};

/// What the tabs say, from the left; the shown one with a star.
fn tabs(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let shown = elements.iter().find(|one| one.key.as_deref() == Some("panel-shown"));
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
