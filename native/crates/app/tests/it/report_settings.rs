//! Settings, Reports: the button can go, and no report goes with it.

use talia_native::app::settings::Page;

use crate::report_box::{press, said, there};
use crate::window::main_of;
use crate::{scene, settle};

#[test]
fn without_the_button_a_report_is_written_and_found_in_the_settings() {
    let mut runtime = scene("settings-reports");
    assert!(said(&runtime).contains("Nothing is published until you press “File issue”."));
    press(&mut runtime, "report-button-shown");
    assert!(!main_of(&runtime).has_report_button());
    press(&mut runtime, "report-write");
    assert!(there(&runtime, "report-box") && there(&runtime, "report-words"));

    let mut runtime = scene("settings-reports-waiting");
    assert!(said(&runtime).contains("One is being written or waits for you."));
    press(&mut runtime, "report-write");
    assert!(there(&runtime, "report-file"), "{}", said(&runtime));
    // Over a conversation it is gone, until one wants it back.
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_report_box();
    main.close_settings();
    settle(&mut runtime);
    assert!(!there(&runtime, "report-button"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Reports);
    settle(&mut runtime);
    press(&mut runtime, "report-button-shown");
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    settle(&mut runtime);
    assert!(there(&runtime, "report-button"));
}
