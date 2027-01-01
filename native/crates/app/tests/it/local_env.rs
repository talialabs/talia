//! "Local environment": turned off, no server is run here, also after a restart.

use std::path::Path;
use std::time::Duration;

use rune::{Env, Key, KeyEvent, PhysicalKeyCode, Runtime};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with, settings_scenes};
use talia_native_client::Store;
use talia_native_client::first_run::Local;

use crate::held_keys::{has_the_keyboard, stroke, tab_to};
use crate::server::now;
use crate::threads::say_to;
use crate::{FRAME, settle};

/// A computer whose program of a server is not there: it is looked after and fails to start.
fn local(folder: &Path) -> Local {
    Local {
        program: Some(folder.join("no-talia")),
        base_dir: folder.join("talia-home"),
        home: folder.to_owned(),
        config_home: None,
        env: None,
        first_port: None,
        first_delay: Duration::from_millis(1),
    }
}

/// The app over `folder`, looking after its computer, with the page of the environments open.
fn app(folder: &Path) -> Runtime<App> {
    let host = host_with(Store::in_home(folder), now);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let kept = folder.to_owned();
    runtime.update(move |app, _| {
        settings_scenes::page(app, false, Page::Environments);
        app.look_after(local(&kept));
    });
    settle(&mut runtime);
    runtime
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

#[test]
fn turned_off_it_runs_no_server_also_after_a_restart_and_turned_on_again_it_does() {
    let home = tempfile::tempdir().expect("a home");
    let folder = home.path().join("home");
    let mut runtime = app(&folder);
    assert!(runtime.state.runs_here());
    press(&mut runtime, "local-environment");
    assert!(runtime.state.runs_here(), "only asked so far");
    press(&mut runtime, "local-environment-cancel");
    assert!(runtime.state.runs_here());
    press(&mut runtime, "local-environment");
    say_to(&mut runtime, "local-environment-confirm");
    assert!(!runtime.state.runs_here());
    assert!(!runtime.state.local_environment_on());
    drop(runtime);

    let mut runtime = app(&folder);
    assert!(!runtime.state.runs_here(), "kept over a restart");
    press(&mut runtime, "local-environment");
    say_to(&mut runtime, "local-environment-confirm");
    assert!(runtime.state.runs_here());
    assert!(runtime.state.local_environment_on());
}

fn asks(runtime: &Runtime<App>) -> bool {
    let all = runtime.elements();
    let mut all = all.iter().filter(|one| !one.exiting);
    all.any(|one| one.key.as_deref() == Some("local-environment-question"))
}

/// It stops agents that work: neither a press that was on its way nor Return agrees to it.
#[test]
fn the_question_takes_no_quick_press_and_return_and_escape_say_no() {
    let home = tempfile::tempdir().expect("a home");
    let mut runtime = app(&home.path().join("home"));
    runtime.click("local-environment");
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    runtime.click("local-environment-confirm");
    settle(&mut runtime);
    let open = asks(&runtime) && runtime.state.local_environment_on();
    assert!(open, "the press was for the switch");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!asks(&runtime) && runtime.state.runs_here());
    let page = runtime.state.main().and_then(Main::settings_page);
    assert_eq!(page, Some(Page::Environments), "Escape closed the page too");

    tab_to(&mut runtime, "local-environment");
    stroke(&mut runtime, PhysicalKeyCode::Enter, false);
    settle(&mut runtime);
    assert!(asks(&runtime));
    assert!(has_the_keyboard(&runtime, "local-environment-cancel"));
    stroke(&mut runtime, PhysicalKeyCode::Enter, false);
    settle(&mut runtime);
    assert!(!asks(&runtime) && runtime.state.runs_here());
    assert!(has_the_keyboard(&runtime, "local-environment"));
}

#[test]
fn the_question_goes_with_its_page() {
    let home = tempfile::tempdir().expect("a home");
    let mut runtime = app(&home.path().join("home"));
    press(&mut runtime, "local-environment");
    assert!(asks(&runtime));
    for page in [Page::General, Page::Environments] {
        runtime.update(move |app, _| {
            app.main_mut().expect("the main screen").open_settings(page);
        });
        settle(&mut runtime);
        assert!(!asks(&runtime), "{page:?}");
    }
    assert!(runtime.state.runs_here());
}

/// Where the web app has it: at the top of the page of the environments, and not with what is
/// about the one machine that is shown.
#[test]
fn this_app_is_above_the_saved_environments_and_not_with_sharing() {
    let home = tempfile::tempdir().expect("a home");
    let mut runtime = app(&home.path().join("home"));
    let top = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let one = elements.iter().find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect[1]
    };
    assert!(top(&runtime, "local-environment-row") < top(&runtime, "environments-head"));
    // Its heading stands there once: every element with these words is at one place.
    let named = runtime.elements().into_iter();
    let named = named.filter(|one| one.accessible_name.as_deref() == Some("This app"));
    let mut places: Vec<f32> = named.map(|one| one.rect[1]).collect();
    places.dedup();
    assert_eq!(places.len(), 1, "{places:?}");
    runtime.update(|app, _| settings_scenes::page(app, false, Page::Access));
    settle(&mut runtime);
    assert!(runtime.find("this-machine").is_some());
    assert!(runtime.find("local-environment-row").is_none());
}
