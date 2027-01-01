//! `native/scripts/mac-run` presses the buttons of a page on GitHub's Mac, which runs only after a merge. It knows
//! them by their distance from the page's right upper corner; here they are where it presses.

use talia_native_client::browser::marks::Script;

use super::{Trial, on, place};
use crate::settle;

const SCRIPT: &str = include_str!("../../../../../scripts/mac-run");

/// What stands after this name in the script.
fn of_script(name: &str) -> f32 {
    let said = SCRIPT
        .split_once(&format!(" {name}="))
        .map(|(_, rest)| rest);
    let word = said.and_then(|rest| rest.split_whitespace().next());
    { word.and_then(|word| word.parse().ok()) }.unwrap_or_else(|| panic!("no {name} in mac-run"))
}

impl Trial {
    fn presses_as_the_script(&mut self, button: &str) {
        let main = self.runtime.state.main().expect("main");
        let room = main.page.area.expect("the page has its place");
        // The page ends 8 points before the window's side and 36 above its lower edge.
        let (wide, high) = self.runtime.viewport();
        let (right, top) = (wide - 8.0, high - 36.0 - room.height.trunc());
        let (x, y) = (right + of_script(button), top + of_script("buttons_y"));
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        settle(&mut self.runtime);
        self.tick();
    }
}

#[test]
fn the_trial_on_a_mac_presses_the_buttons_that_record_and_mark() {
    const AT: &str = "https://a.example/";
    let mut trial = on();
    let movies = trial.folder.path().join("movies");
    trial
        .runtime
        .update(move |app, _| app.downloads = Some(movies));
    // The window on GitHub's Mac.
    trial.runtime.set_viewport((1024.0, 681.0), 1.0);
    settle(&mut trial.runtime);
    trial.opens(Some(AT), "tab_5");
    trial.says(0, vec![place(1, AT, "A")]);
    let room = trial.runtime.state.main().and_then(|main| main.page.area);
    let room = room.expect("the page has its place");
    assert_eq!(
        (room.width.trunc(), room.height.trunc()),
        (338.0, 517.0),
        "as on the Mac"
    );

    trial.presses_as_the_script("record_x");
    assert!(trial.named("Stop recording"), "not the button that records");
    trial.says(0, vec![super::frame(10)]);
    // With the time in it.
    trial.presses_as_the_script("record_x");
    assert!(
        !trial.named("Stop recording"),
        "not the button that ends it"
    );

    trial.did(0);
    trial.presses_as_the_script("mark_x");
    let asked: Vec<Script> = trial.looks();
    assert!(!asked.is_empty(), "not the button that marks");
}
