//! "Local environment": turned off, no server is run here, also after a restart.

use std::path::Path;
use std::time::Duration;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with, settings_scenes};
use talia_native_client::Store;
use talia_native_client::first_run::Local;

use crate::server::now;
use crate::settle;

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

/// The app over `folder`, looking after its computer, with the page of access open.
fn app(folder: &Path) -> Runtime<App> {
    let host = host_with(Store::in_home(folder), now);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let kept = folder.to_owned();
    runtime.update(move |app, _| {
        settings_scenes::page(app, false, Page::Access);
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
    press(&mut runtime, "local-environment-confirm");
    assert!(!runtime.state.runs_here());
    assert!(!runtime.state.local_environment_on());
    drop(runtime);

    let mut runtime = app(&folder);
    assert!(!runtime.state.runs_here(), "kept over a restart");
    press(&mut runtime, "local-environment");
    press(&mut runtime, "local-environment-confirm");
    assert!(runtime.state.runs_here());
    assert!(runtime.state.local_environment_on());
}

/// The order of the web app: this app's own first, then the machine under one heading.
#[test]
fn this_app_is_above_the_machine_and_the_machine_is_named_once() {
    let home = tempfile::tempdir().expect("a home");
    let runtime = app(&home.path().join("home"));
    let elements = runtime.elements();
    let top = |key: &str| {
        let one = elements.iter().find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect[1]
    };
    assert!(top("local-environment-row") < top("this-machine"));
    // Only the page: the composer behind it and the dialog's own head name the machine too.
    let row = top("local-environment-row");
    let page = elements.iter().find(|one| {
        let [_, above, _, height] = one.rect;
        one.key.as_deref() == Some("access") && above <= row && row < above + height
    });
    let [left, above, width, height] = page.expect("the page").rect;
    let named = elements
        .iter()
        .filter(|one| one.text.as_deref() == Some("This machine"))
        .filter(|one| {
            let [x, y, ..] = one.rect;
            x >= left && x < left + width && y >= above && y < above + height
        })
        .count();
    assert_eq!(named, 1);
}
