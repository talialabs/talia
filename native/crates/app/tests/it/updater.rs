//! The update of the app: its sign, its question, and that nothing but a yes to that and a real
//! quit installs anything. The apps are scripts in a folder of the test.

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native_client::updater::states::Update;

use crate::{scene, settle};

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    { runtime.elements().into_iter() }.any(|element| {
        [element.text, element.label, element.accessible_name]
            .into_iter()
            .flatten()
            .any(|said| said.contains(words))
    })
}

fn shown(update: Update) -> Runtime<App> {
    let mut runtime = scene("light");
    runtime.update(|app, _| {
        app.releases.this = Some("0.1.0".to_owned());
        app.releases.download = Some("app.zip");
        app.releases.list = String::new();
        app.updater.show(update, None);
    });
    settle(&mut runtime);
    runtime
}

#[test]
fn the_sign_and_the_about_page_say_what_the_update_is_at() {
    type Step = fn(&mut Update);
    let steps: [(Step, Option<&str>, &str); 6] = [
        (|_| {}, None, "Check for Updates"),
        (
            |update| update.found("0.2.0"),
            Some("Update 0.2.0 ready to download"),
            "Download",
        ),
        (
            |update| update.received(41.6),
            Some("Downloading update (41%)"),
            "Downloading…",
        ),
        (
            |update| {
                update.found("0.2.0");
                update.download_failed("no net");
            },
            Some("Download failed for 0.2.0. Click to retry."),
            "Download",
        ),
        (
            |update| update.download_done("0.2.0"),
            Some("Update 0.2.0 downloaded. Click to restart and install."),
            "Install",
        ),
        (
            |update| {
                update.not_applied = Some("0.2.0".to_owned());
                update.found("0.2.0");
            },
            Some("Update 0.2.0 did not apply. Click to retry."),
            "Download",
        ),
    ];
    for (step, sign, button) in steps {
        let mut update = Update::new("0.1.0", true, true);
        step(&mut update);
        let mut runtime = shown(update);
        assert_eq!(runtime.find("release").is_some(), sign.is_some());
        if let Some(sign) = sign {
            assert!(says(&runtime, sign), "{sign}");
        }
        // The notice that only tells is for copies the app cannot replace.
        assert!(runtime.find("release-notice").is_none());
        runtime.update(|app, _| {
            app.main_mut().expect("a window").open_settings(Page::About);
        });
        settle(&mut runtime);
        assert!(says(&runtime, button), "{button}");
        assert!(runtime.find("release-downloads").is_none());
        let looks = runtime.find("release-check").is_some();
        assert_eq!(looks, sign.is_none(), "{button}");
    }
}

#[test]
fn a_copy_that_cannot_be_replaced_keeps_the_notice() {
    let runtime = scene("release");
    assert!(runtime.find("release-notice").is_some());
    assert!(says(&runtime, "talia does not update itself."));
}

#[test]
fn turned_off_nothing_is_looked_for_and_the_about_page_says_why() {
    let mut runtime = scene("light");
    runtime.update(|app, _| {
        app.releases.this = Some("0.1.0".to_owned());
        app.releases.download = Some("app.zip");
        app.turn_updates_off();
        assert_eq!(app.releases_tick(0), (None, false));
        app.main_mut().expect("a window").open_settings(Page::About);
    });
    settle(&mut runtime);
    let words = "Automatic updates are disabled by the TALIA_DISABLE_AUTO_UPDATE setting.";
    assert!(says(&runtime, words));
    assert!(runtime.find("release-check").is_none() && runtime.find("release").is_none());
}

#[cfg(target_os = "linux")]
mod restart {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use rune::{Env, Key, Shell};
    use talia_native::app::updater::Installed;
    use talia_native::{SIZE, host_with, scenes};
    use talia_native_client::Store;
    use talia_native_client::first_run::Local;
    use talia_native_client::updater::place::Folder;
    use talia_native_client::updater::{LINUX, Ready, unpack};

    use super::*;
    use crate::enter;
    use crate::workflows::{editing, write_more};

    /// An app whose watcher writes down what it was told, and "gone" when the app let go of it.
    const WATCHES: &str = "home=$(dirname \"$0\")\nread -r order\n\
                           printf '%s' \"${order:-gone}\" >\"$home/told.new\"\n\
                           mv \"$home/told.new\" \"$home/told\"\n";

    struct Copy {
        home: tempfile::TempDir,
        app: PathBuf,
    }

    fn program(path: &Path, version: &str, then: &str) {
        let said = format!("[ \"$1\" = --release-version ] && echo 'talia {version}' && exit");
        std::fs::write(path, format!("#!/bin/sh\n{said}\n{then}")).expect("a program");
        let runs = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(path, runs).expect("its mode");
    }

    /// The scene of a thread, in an app with a checked version beside it.
    fn ready() -> (Runtime<App>, Copy) {
        ready_in(scene("light"))
    }

    fn ready_in(mut runtime: Runtime<App>) -> (Runtime<App>, Copy) {
        let home = tempfile::tempdir().expect("a folder");
        let app = home.path().join(LINUX.app);
        program(&app, "0.1.0", WATCHES);
        let folder = Folder::take(&app).expect("the update's folder");
        let top = folder.next().join(LINUX.top);
        std::fs::create_dir_all(&top).expect("a folder");
        program(&folder.staged(LINUX), "0.2.0", "exit 1\n");
        std::fs::write(top.join("VERSION"), "talia x\nrelease 0.2.0\n").expect("a file");
        let ready = Ready {
            version: "0.2.0".to_owned(),
            seal: unpack::seal(&folder.next()).expect("a seal"),
        };
        drop(folder);
        let installed = Installed {
            package: LINUX,
            app: app.clone(),
            this: "0.1.0".to_owned(),
        };
        runtime.update(|state, _| state.updater.show_ready(installed, ready));
        settle(&mut runtime);
        runtime.take_shell_request();
        (runtime, Copy { home, app })
    }

    impl Copy {
        fn told(&self) -> String {
            let start = Instant::now();
            loop {
                if let Ok(told) = std::fs::read_to_string(self.home.path().join("told")) {
                    return told;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "nothing was told"
                );
                std::thread::yield_now();
            }
        }

        fn was_told(&self) -> bool {
            self.home.path().join("told").exists()
        }
    }

    fn prepared(runtime: &mut Runtime<App>) {
        let start = Instant::now();
        while runtime.state.updater.preparing() {
            assert!(start.elapsed() < Duration::from_secs(20), "not prepared");
            runtime.update(|_, _| ());
            settle(runtime);
        }
    }

    #[test]
    fn only_a_yes_and_the_quit_after_it_hand_over_to_the_watcher() {
        let (mut runtime, copy) = ready();
        runtime.click("release");
        settle(&mut runtime);
        assert!(says(&runtime, "Install update 0.2.0 and restart talia?"));
        // The threads of a server that the app did not start go on.
        let (here, elsewhere) = runtime.state.threads_running();
        assert_eq!(here, 0);
        assert!(elsewhere > 0 && says(&runtime, "not restarted"));
        for leave in ["update-later", "escape"] {
            if leave == "escape" {
                runtime.key(Key::Escape.into());
            } else {
                runtime.click(leave);
            }
            settle(&mut runtime);
            assert!(runtime.find("update-question").is_none(), "{leave}");
            runtime.click("release");
            settle(&mut runtime);
        }
        assert_eq!(runtime.take_shell_request(), None);
        runtime.click("update-restart");
        prepared(&mut runtime);
        assert_eq!(runtime.take_shell_request(), Some(Shell::Quit));
        assert!(!copy.was_told());
        // What was typed is kept as at any quit, and then the watcher has its order.
        enter(&mut runtime, "unsent");
        runtime.update(talia_native::app::quit);
        assert!(copy.told().contains("\"version\":\"0.2.0\""));
    }

    /// The version before may come back until then, and has to find its data as they were.
    #[test]
    fn a_new_version_starts_its_server_only_after_it_has_shown_that_it_runs() {
        let (_, copy) = ready();
        // An app of nobody yet, which looks after a server here.
        let host = host_with(Store::new(copy.home.path().join("own")), || scenes::NOW);
        let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
        let installed = Installed {
            package: LINUX,
            app: copy.app.clone(),
            this: "0.1.0".to_owned(),
        };
        let home = copy.home.path().to_owned();
        let app = &mut runtime.state;
        app.is_installed(installed, true);
        app.look_after(Local {
            program: None,
            base_dir: home.join("base"),
            config_home: None,
            env: Some(Vec::new()),
            home,
            first_port: None,
            first_delay: Duration::from_millis(1),
        });
        assert!(!app.here.looked_after());
        app.proven();
        assert!(app.here.looked_after());
    }

    #[test]
    fn a_quit_that_does_not_happen_installs_nothing() {
        let (mut runtime, _) = editing();
        write_more(&mut runtime, "x");
        let (mut runtime, copy) = ready_in(runtime);
        let restart = |runtime: &mut Runtime<App>| {
            runtime.update(|app, _| app.press_update());
            settle(runtime);
            runtime.click("update-restart");
            prepared(runtime);
            assert!(says(runtime, "Quit without saving?"));
            assert_eq!(runtime.take_shell_request(), None);
        };
        restart(&mut runtime);
        runtime.click("parting-no");
        settle(&mut runtime);
        assert_eq!(copy.told(), "gone");
        // It can be pressed again.
        std::fs::remove_file(copy.home.path().join("told")).expect("removed");
        restart(&mut runtime);
        runtime.click("parting-yes");
        assert_eq!(runtime.take_shell_request(), Some(Shell::Quit));
        assert!(!copy.was_told());
    }

    #[test]
    fn what_was_changed_since_is_refused_and_fetched_again_only_by_a_press() {
        let (mut runtime, copy) = ready();
        let folder = Folder::take(&copy.app).expect("the update's folder");
        program(&folder.staged(LINUX), "0.2.0", "exit 0\n");
        drop(folder);
        runtime.click("release");
        settle(&mut runtime);
        runtime.click("update-restart");
        prepared(&mut runtime);
        settle(&mut runtime);
        assert_eq!(runtime.take_shell_request(), None);
        assert!(says(&runtime, "Could not install update"));
        assert!(says(
            &runtime,
            "Update 0.2.0 did not apply. Click to retry."
        ));
        assert!(!copy.was_told());
    }
}
