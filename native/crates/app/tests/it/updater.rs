//! The update of the app: its sign, its question, and that nothing but a yes to that and a real
//! quit installs anything. The apps are scripts in a folder of the test.

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native_client::releases::Newer;
use talia_native_client::updater::states::Update;

use crate::{scene, settle};

pub(crate) fn says(runtime: &Runtime<App>, words: &str) -> bool {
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

/// The sign or "Install", the question, and "Restart to update" of the scenes, whose copy lies in a
/// folder that is not there.
#[test]
fn what_cannot_be_installed_says_why_and_leads_to_its_page() {
    let mut runtime = scene("release-fetched");
    runtime.click("release-update");
    settle(&mut runtime);
    assert!(says(&runtime, "Install update 0.2.0 and restart talia?"));
    crate::threads::wait_out_a_double_click(&mut runtime);
    runtime.click("update-restart");
    let start = std::time::Instant::now();
    while runtime.state.updater.preparing() {
        assert!(start.elapsed().as_secs() < 20, "nothing was said");
        runtime.update(|_, _| ());
        settle(&mut runtime);
    }
    settle(&mut runtime);
    assert!(runtime.find("update-question").is_none());
    assert_eq!(runtime.take_shell_request(), None);
    assert!(says(&runtime, "Could not install update"));
    assert!(says(&runtime, "The folder of the app cannot be used"));
    assert!(says(&runtime, "Open downloads"));
    assert!(says(&runtime, "Update 0.2.0 did not apply"));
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

/// Such as where the network does not let the download through, however often it is tried.
#[test]
fn after_a_download_or_an_install_that_failed_there_is_the_releases_page() {
    let page = "https://github.com/talialabs/talia/releases/tag/v0.2.0";
    type Step = fn(&mut Update);
    let steps: [(Step, bool); 5] = [
        (|_| {}, false),
        (|update| update.download_done("0.2.0"), false),
        (|update| update.download_failed("no net"), true),
        (
            |update| {
                update.download_done("0.2.0");
                update.install_failed("busy");
            },
            true,
        ),
        (|update| update.not_applied = Some("0.2.0".to_owned()), true),
    ];
    for (step, is_offered) in steps {
        let mut update = Update::new("0.1.0", true, true);
        update.found("0.2.0");
        step(&mut update);
        let words = update.words();
        let mut runtime = shown(update);
        runtime.update(|app, _| {
            app.releases.found(Newer {
                version: "0.2.0".to_owned(),
                page: page.to_owned(),
                notes: String::new(),
                folder: None,
            });
            app.main_mut().expect("a window").open_settings(Page::About);
        });
        settle(&mut runtime);
        let found = runtime.find("release-downloads").is_some();
        assert_eq!(found, is_offered, "{words}");
        if is_offered {
            runtime.click("release-downloads");
            assert_eq!(runtime.take_url_requests(), [page]);
        }
    }
}

#[test]
fn a_build_from_source_is_no_app_that_updates() {
    assert!(talia_native::app::updater::installed().is_none());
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
pub(crate) mod restart {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use rune::{Env, Key, Shell};
    use talia_native::app::everything::Own;
    use talia_native::app::outside::{Claimed, Turn, claim_in};
    use talia_native::app::updater::{Found, Installed, wait_apart};
    use talia_native::{SIZE, host_with, scenes};
    use talia_native_client::first_run::{Local, Marker};
    use talia_native_client::outside::Request;
    use talia_native_client::outside::socket::{Claim, claim};
    use talia_native_client::updater::place::Folder;
    use talia_native_client::updater::{LINUX, Ready, swap, unpack};
    use talia_native_client::updates::Handed;
    use talia_native_client::updates::kept::{self, Kept, KeptApp, KeptRun};
    use talia_native_client::{Session, Store};

    use super::*;
    use crate::enter;
    use crate::server::{now, until};
    use crate::workflows::{editing, write_more};

    /// An app whose watcher writes down what it was told, and "gone" when the app let go of it.
    pub(crate) const WATCHES: &str = "home=$(dirname \"$0\")\nread -r order\n\
                           printf '%s' \"${order:-gone}\" >\"$home/told.new\"\n\
                           mv \"$home/told.new\" \"$home/told\"\n";

    /// The digest of "a server".
    const SERVER: &str = "4e7835a26e2b213d509314c72c423f425083f51ded2b7f0f3fb79a0bd1af4bce";

    pub(crate) struct Copy {
        pub(crate) home: tempfile::TempDir,
        pub(crate) app: PathBuf,
    }

    pub(crate) fn program(path: &Path, version: &str, then: &str) {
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
        /// This app, as `this` version of it.
        pub(crate) fn installed(&self, this: &str) -> Installed {
            Installed {
                package: LINUX,
                app: self.app.clone(),
                this: this.to_owned(),
            }
        }

        /// The files are swapped, and the new version has not shown itself yet.
        fn is_tried(&self) -> PathBuf {
            let folder = Folder::of(&self.app).expect("a name");
            let trying = r#"{"from":"0.1.0","to":"0.2.0"}"#;
            std::fs::write(folder.join("trying.json"), trying).expect("a file");
            std::fs::write(folder.join("first-start"), "").expect("a file");
            folder.join("left")
        }

        pub(crate) fn told(&self) -> String {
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

        pub(crate) fn was_told(&self) -> bool {
            self.home.path().join("told").exists()
        }
    }

    /// The press on the About page.
    pub(crate) fn ask(runtime: &mut Runtime<App>) {
        runtime.update(|app, _| app.press_update());
    }

    pub(crate) fn prepared(runtime: &mut Runtime<App>) {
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
        ask(&mut runtime);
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
            ask(&mut runtime);
            settle(&mut runtime);
        }
        assert_eq!(runtime.take_shell_request(), None);
        crate::threads::wait_out_a_double_click(&mut runtime);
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
        let installed = copy.installed("0.1.0");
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
        // It runs, and cannot write that down: then it may go back too.
        app.stays_unproven();
        app.resume();
        assert!(!app.here.looked_after());
        app.proven();
        assert!(app.here.looked_after());
    }

    /// The start as the app has it: what lies on the disk is found before the window is there, and
    /// the machines are read after its first frame.
    #[test]
    fn a_run_is_taken_up_once_the_machines_are_known() {
        let (_, copy) = ready();
        let store = Store::new(copy.home.path().join("own"));
        let session = Session {
            // Nothing answers there.
            origin: "http://127.0.0.1:1".to_owned(),
            environment_id: "env".to_owned(),
            label: "Harbour".to_owned(),
            token: "token".into(),
        };
        store.save(&session).expect("a session");
        let step = Kept {
            server: "env".to_owned(),
            label: "Harbour".to_owned(),
            programs: None,
            failed: None,
            handed: Some(Handed {
                target: "0.1.17".to_owned(),
                update_id: Some("this".to_owned()),
                to: "0.1.0".to_owned(),
                talia: true,
                until: i64::MAX,
                ssh: false,
            }),
        };
        let run = KeptRun {
            goal: Some("0.1.0".to_owned()),
            app: Some(KeptApp {
                to: "0.1.0".to_owned(),
                failed: None,
                replaced: true,
            }),
            steps: vec![step],
            told: false,
        };
        kept::keep(&store, Some(&run)).expect("kept");
        let host = host_with(store.clone(), now);
        let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
        let found = Found::at_start(Some(copy.installed("0.1.0")), true, &store);
        runtime.update(|app, _| {
            app.releases.this = Some("0.1.0".to_owned());
            app.found(found);
        });
        settle(&mut runtime);
        runtime.update(|app, tx| {
            app.resume();
            talia_native::app::poll(app, 0.0, tx);
        });
        let run = runtime.state.everything.run().expect("the run");
        assert!(run.is_open() && !run.has_failed(), "{run:?}");
        assert_eq!(run.own(), Some(&Own::Done));
        // And is kept for the next start, in case this one does not get far.
        assert!(kept::take(&store).is_some());
    }

    /// An update that could be neither finished nor undone left it there. The person has the server
    /// of this computer on the screen.
    #[test]
    fn the_server_of_another_version_beside_the_app_is_not_started() {
        for is_apart in [true, false] {
            let (_, copy) = ready();
            let server = copy.home.path().join("talia");
            std::fs::write(&server, "a server").expect("a file");
            let sum = "a1c5b7f0";
            let trying = format!(
                r#"{{"from":"0.1.0","to":"0.2.0","server":{{"from":"{}","to":"{}"}}}}"#,
                if is_apart { sum } else { SERVER },
                if is_apart { SERVER } else { sum },
            );
            let folder = Folder::of(&copy.app).expect("a name");
            std::fs::write(folder.join("trying.json"), trying).expect("a file");
            let store = Store::new(copy.home.path().join("own"));
            let session = Session {
                // Nothing answers there.
                origin: "http://127.0.0.1:1".to_owned(),
                environment_id: "env".to_owned(),
                label: "This computer".to_owned(),
                token: "token".into(),
            };
            store.save(&session).expect("a session");
            let marker = Marker {
                environment_id: Some("env".to_owned()),
                ..Marker::default()
            };
            marker.write(&store).expect("a marker");
            let host = host_with(store.clone(), now);
            let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
            let app = &mut runtime.state;
            // What is given to it is not started yet.
            app.is_installed(copy.installed("0.1.0"), true);
            app.look_after(Local {
                program: None,
                base_dir: copy.home.path().join("base"),
                config_home: None,
                env: Some(Vec::new()),
                home: copy.home.path().to_owned(),
                first_port: None,
                first_delay: Duration::from_millis(1),
            });
            let installed = Some(copy.installed("0.1.0"));
            app.found(Found::at_start(installed, true, &store));
            until(&mut runtime, "the banner", |runtime| {
                says(runtime, "is reconnecting")
            });
            assert_eq!(runtime.state.here.looked_after(), !is_apart);
            // The line says that it is away, and the opened pill why. A connection that comes back
            // within two seconds is not spoken of, so the line can go once more before it stays.
            let start = Instant::now();
            while runtime.find("pill-more").is_none() {
                assert!(start.elapsed() < Duration::from_secs(20), "it opens");
                crate::stands(&mut runtime);
                if runtime.find("pill-line").is_some() {
                    runtime.click("pill-line");
                    settle(&mut runtime);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let why = "the server beside the app is of another version";
            assert_eq!(says(&runtime, why), is_apart);
            if is_apart {
                // The same for a version that runs and cannot write that down.
                runtime.update(|app, _| app.stays_unproven());
                until(&mut runtime, "the other words", |runtime| {
                    says(runtime, ".talia-desktop.update cannot be written to")
                });
            }
        }
    }

    /// The person clicks the icon while the app quits, or just after the files were swapped. That
    /// start would be the running app that the new version hands over to, and ends.
    #[test]
    fn a_start_while_the_update_decides_waits_for_it() {
        let (mut runtime, copy) = ready();
        let decides = format!("{WATCHES}while [ ! -e \"$home/decided\" ]; do sleep 0.05; done\n");
        program(&copy.app, "0.1.0", &decides);
        let store = Store::new(copy.home.path().join("own"));
        let starts = |this: &str, by_update| {
            let installed = copy.installed(this);
            claim_in(&store, Request::default(), Some(&installed), by_update)
        };
        assert!(matches!(starts("0.1.0", false), Claimed::Runs(_)));
        ask(&mut runtime);
        settle(&mut runtime);
        crate::threads::wait_out_a_double_click(&mut runtime);
        runtime.click("update-restart");
        prepared(&mut runtime);
        // From before the app is gone: nobody holds the place of the app that runs here.
        assert!(matches!(starts("0.1.0", false), Claimed::Waits));
        runtime.update(talia_native::app::quit);
        copy.told();
        assert!(matches!(starts("0.1.0", false), Claimed::Waits));
        let new = copy.home.path().join("new");
        program(&new, "0.2.0", "");
        std::fs::rename(new, &copy.app).expect("swapped");
        assert!(matches!(starts("0.2.0", false), Claimed::Waits));
        // It does not keep the one that the watcher starts from being the app.
        assert!(matches!(starts("0.2.0", true), Claimed::Runs(_)));
        std::fs::write(copy.home.path().join("decided"), "").expect("a file");
        assert!(swap::wait_for_watcher(&copy.app, Duration::from_secs(20)));
        assert!(matches!(starts("0.2.0", false), Claimed::Runs(_)));
    }

    /// On a Mac the start has one other process wait, and that one has none and never becomes the app.
    #[test]
    fn who_waits_for_an_update_and_who_becomes_the_app() {
        let home = tempfile::tempdir().expect("a folder");
        let store = Store::new(home.path().join("own"));
        let runs = || claim_in(&store, Request::default(), None, false);
        assert!(matches!(runs().then(true, false), Turn::Runs(_)));
        assert!(matches!(runs().then(true, true), Turn::Opens(_)));
        assert!(matches!(runs().then(false, true), Turn::Runs(_)));
        let waits = |is_mac, is_apart| Claimed::Waits.then(is_mac, is_apart);
        assert!(matches!(waits(true, false), Turn::HasAnotherWait));
        assert!(matches!(waits(true, true), Turn::Waits { is_apart: true }));
        assert!(matches!(
            waits(false, false),
            Turn::Waits { is_apart: false }
        ));
        assert!(matches!(
            waits(false, true),
            Turn::Waits { is_apart: false }
        ));
        let ends = Claimed::Ends(ExitCode::SUCCESS);
        assert!(matches!(ends.then(true, true), Turn::Ends(_)));
    }

    /// A Mac's Dock gave the new version a second icon while the start that waited was still there.
    #[test]
    fn a_start_that_the_dock_shows_does_not_stay_while_the_update_decides() {
        let (mut runtime, copy) = ready();
        let decides = format!("{WATCHES}while [ ! -e \"$home/decided\" ]; do sleep 0.05; done\n");
        program(&copy.app, "0.1.0", &decides);
        ask(&mut runtime);
        settle(&mut runtime);
        crate::threads::wait_out_a_double_click(&mut runtime);
        runtime.click("update-restart");
        prepared(&mut runtime);
        runtime.update(talia_native::app::quit);
        copy.told();
        let new = copy.home.path().join("new");
        let waits = format!(
            "home=$(dirname \"$0\")\necho \"${}:$*\" >\"$home/waits.new\"\n\
             mv \"$home/waits.new\" \"$home/waits\"\n",
            swap::APART
        );
        program(&new, "0.2.0", &waits);
        std::fs::rename(new, &copy.app).expect("swapped");
        let given = vec!["a folder".into()];
        let ended = wait_apart(&copy.installed("0.2.0"), given);
        assert_eq!(format!("{ended:?}"), format!("{:?}", ExitCode::SUCCESS));
        // It has ended, and the watcher has not. Another process has what it was given.
        assert!(swap::is_watched(&copy.app));
        let waits = copy.home.path().join("waits");
        let start = Instant::now();
        while !waits.exists() {
            assert!(start.elapsed() < Duration::from_secs(20), "nobody waits");
            std::thread::yield_now();
        }
        let waits = std::fs::read_to_string(waits).expect("what it was given");
        assert_eq!(waits, "1:a folder\n");
        std::fs::write(copy.home.path().join("decided"), "").expect("a file");
        assert!(swap::wait_for_watcher(&copy.app, Duration::from_secs(20)));
    }

    #[test]
    fn a_new_version_that_hands_over_says_that_it_ended_well() {
        let (_, copy) = ready();
        let store = Store::new(copy.home.path().join("own"));
        // An app from another place runs.
        let Ok(Claim::Run(other)) = claim(&store, &Request::default()) else {
            panic!("another app runs");
        };
        std::thread::spawn(move || other.serve(|_, asked| asked.open(|| Ok(()))));
        let left = copy.is_tried();
        let starts = |by_update| {
            let installed = copy.installed("0.2.0");
            claim_in(&store, Request::default(), Some(&installed), by_update)
        };
        assert!(matches!(starts(false), Claimed::Ends(_)));
        assert!(!left.exists());
        assert!(matches!(starts(true), Claimed::Ends(_)));
        assert!(left.exists());
    }

    #[test]
    fn a_new_version_that_is_quit_at_once_says_that_it_ended_well() {
        for proving in [false, true] {
            let (mut runtime, copy) = ready();
            let left = copy.is_tried();
            let installed = copy.installed("0.2.0");
            runtime.update(|app, _| app.is_installed(installed, proving));
            runtime.update(talia_native::app::quit);
            assert_eq!(left.exists(), proving);
        }
    }

    #[test]
    fn a_quit_that_does_not_happen_installs_nothing() {
        let (mut runtime, _) = editing();
        write_more(&mut runtime, "x");
        let (mut runtime, copy) = ready_in(runtime);
        let restart = |runtime: &mut Runtime<App>| {
            runtime.update(|app, _| app.press_update());
            settle(runtime);
            crate::threads::wait_out_a_double_click(runtime);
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
        runtime.frame(1.0);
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
        ask(&mut runtime);
        settle(&mut runtime);
        crate::threads::wait_out_a_double_click(&mut runtime);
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
