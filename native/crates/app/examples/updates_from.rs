//! The app as `src/main.rs` starts it, but with its releases on this machine and somebody who says
//! yes to the restart. For `scripts/update-end-to-end`: the app itself cannot be told where
//! releases are.

use std::io::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use talia_native::app::{App, outside, updater};
use talia_native_client::Trust;
use talia_native_client::updater::fetch::Source;
use talia_native_client::updater::states::Action;

const LARGEST: u64 = 1 << 30;

fn given(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn local(app: &mut App) {
    let root = std::fs::read(given("TEST_RELEASES_ROOT")).expect("the certificate");
    let base = given("TEST_RELEASES").parse().expect("an address");
    app.updater.source = Arc::new(Source::of_a_test(base, Trust::also(root), LARGEST));
    app.releases.list = given("TEST_RELEASES_LIST");
}

/// Presses, and writes down what the update is at.
fn follow(app: &mut App, said: &mut String) {
    let words = match app.updater.update() {
        None => "none".to_owned(),
        Some(update) => {
            let words = format!("{:?}: {}", update.status, update.words());
            if update.action() == Action::Install && !app.updater.asking() {
                app.press_update();
                app.restart_to_update();
            }
            words
        }
    };
    if words != *said {
        let this = app.releases.this.as_deref().unwrap_or_default();
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(given("TEST_LOG"));
        writeln!(log.expect("the log"), "{this} {words}").expect("written");
        *said = words;
    }
}

fn main() -> std::process::ExitCode {
    let installed = updater::installed();
    if let Some(code) = updater::no_app(installed.as_ref()) {
        return code;
    }
    let start = match outside::claim(installed.as_ref()) {
        Ok(start) => start,
        Err(code) => return code,
    };
    start.run_with(installed, |window| {
        window.update(|app, _| local(app));
        let said = Arc::new(Mutex::new(String::new()));
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(100));
                let said = Arc::clone(&said);
                window.update(move |app, _| follow(app, &mut said.lock().expect("words")));
            }
        });
    });
    std::process::ExitCode::SUCCESS
}
