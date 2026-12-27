//! Updates out of a folder on this computer: a version that is put there while the app runs is
//! found, said, and installed with one press. The apps are scripts in a folder of the test.

use std::cell::Cell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rune::{Key, KeyEvent, PowerEvent, Runtime, Shell, TextEdit};
use talia_native::app::alerts::{Told, clicked};
use talia_native::app::everything::Own;
use talia_native::app::settings::Page;
use talia_native::app::updater::versions::Stands;
use talia_native::app::{App, closing};
use talia_native::scenes;
use talia_native_client::dictation::{Failure, Heard};
use talia_native_client::shell::ThreadState;
use talia_native_client::updater::states::Status;
use talia_native_client::updater::{LINUX, STAND_IN};
use talia_native_client::updates::{LIFECYCLE, UPDATE_SERVER_PROGRESS};
use talia_native_client::{Event, News, Refusal};

use crate::everything::program_ends;
use crate::report_box::type_in;
use crate::updater::restart::{Copy, WATCHES, ask, prepared, program};
use crate::updater::says;
use crate::updates::{followed, hear, says_to};
use crate::window::{main_of, toast, toasted};
use crate::workflows::{editing, write_more};
use crate::{scene, scene_timed, settle};

/// A program that talks to servers as this one does.
const FITS: &str = "talia-needs protocol 2";

/// The app of a scene as version 0.1.0, which looks into a folder.
struct Folder {
    runtime: Runtime<App>,
    copy: Copy,
    versions: PathBuf,
}

fn sum(path: &Path) -> String {
    let said = Command::new("sha256sum").arg(path).output();
    let said = String::from_utf8(said.expect("sha256sum").stdout).expect("text");
    said.split(' ').next().expect("a sum").to_owned()
}

impl Folder {
    fn new(runtime: Runtime<App>) -> Self {
        let home = tempfile::tempdir().expect("a folder");
        let app = home.path().join(LINUX.app);
        program(&app, "0.1.0", WATCHES);
        let versions = home.path().join("versions");
        std::fs::create_dir(&versions).expect("a folder");
        close(&versions);
        let mut one = Self {
            runtime,
            copy: Copy { home, app },
            versions: versions.clone(),
        };
        let installed = one.copy.installed("0.1.0");
        one.runtime.update(|app, _| {
            // Nothing is asked of a network.
            app.releases.list = "http://127.0.0.1:1/".to_owned();
            app.releases.this = Some("0.1.0".to_owned());
            app.releases.download = Some(LINUX.archive);
            app.updater.versions.folder = Some(versions);
            app.is_installed(installed, false);
        });
        one
    }

    /// As `put-version` does. `needs`: what its program says beside its version.
    fn put(&self, version: &str, new: &str, needs: &str) {
        self.put_with(version, new, needs, None);
    }

    /// `data`: the state of the data with the server beside its app. None: it has none.
    fn put_with(&self, version: &str, new: &str, needs: &str, data: Option<&str>) {
        let made = self.versions.join(".putting");
        let top = made.join(LINUX.top);
        std::fs::create_dir_all(&top).expect("a folder");
        program(&top.join(LINUX.app), version, "exit 1\n");
        let mut script = std::fs::read_to_string(top.join(LINUX.app)).expect("a script");
        script = script.replace(" && exit", &format!(" && echo '{needs}' >&2 && exit"));
        std::fs::write(top.join(LINUX.app), script).expect("a script");
        std::fs::write(top.join("VERSION"), format!("talia x\nrelease {version}\n")).expect("it");
        if let Some(data) = data {
            server(&top.join("talia"), data);
        }
        let archive = made.join(LINUX.archive);
        let packed = Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .args([&made, Path::new(LINUX.top)])
            .status();
        assert!(packed.expect("tar").success());
        std::fs::remove_dir_all(&top).expect("removed");
        let mut sums = String::new();
        writeln!(sums, "{}  {}", sum(&archive), LINUX.archive).expect("a line");
        std::fs::write(made.join("SHA256SUMS"), sums).expect("a file");
        std::fs::write(made.join("new.txt"), format!("{new}\n")).expect("a file");
        for file in [LINUX.archive, "SHA256SUMS", "new.txt"] {
            close(&made.join(file));
        }
        close(&made);
        std::fs::rename(made, self.versions.join(version)).expect("its name");
    }

    /// Time passes in the app until `done`.
    fn until(&mut self, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
        let start = Instant::now();
        let mut later = 0;
        while !done(&self.runtime) {
            assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
            later += 1_000;
            self.pass(later);
        }
    }

    /// The app looks what is due at `later` milliseconds from now.
    fn pass(&mut self, later: i64) {
        self.runtime.update(|app, _| {
            let now = app.time() + later;
            app.versions_tick(now);
        });
        settle(&mut self.runtime);
        std::thread::sleep(Duration::from_millis(5));
    }

    fn is_ready(&mut self, version: &str) {
        self.until(version, |runtime| {
            let update = runtime.state.updater.update();
            update.is_some_and(|update| update.downloaded.as_deref() == Some(version))
        });
        self.pass(0);
    }

    fn stands(&self) -> Option<Stands> {
        self.runtime.state.updater.versions.stands().cloned()
    }

    fn counts(&self) -> bool {
        self.stands().is_some_and(|stands| stands.counts())
    }

    /// So many seconds go by on [`LATE`].
    fn seconds(&mut self, seconds: usize) {
        for _ in 0..seconds {
            LATE.set(LATE.get() + 1_000);
            settle(&mut self.runtime);
        }
    }

    fn click(&mut self, key: &str) {
        assert!(self.runtime.find(key).is_some(), "no {key}");
        self.runtime.click(key);
        settle(&mut self.runtime);
    }

    fn press_update(&mut self) {
        ask(&mut self.runtime);
        settle(&mut self.runtime);
    }

    fn is_restarting(&mut self, how: &str) {
        let start = Instant::now();
        loop {
            prepared(&mut self.runtime);
            match self.runtime.take_shell_request() {
                Some(asked) => break assert_eq!(asked, Shell::Quit),
                None => {
                    let said = main_of(&self.runtime).notices_said();
                    let open: Vec<_> = { self.runtime.elements().into_iter() }
                        .filter(|one| one.focused || one.role.contains("dialog"))
                        .map(|one| (one.role, one.key.clone(), one.path.clone(), one.exiting))
                        .collect();
                    let late = start.elapsed() >= Duration::from_secs(5);
                    assert!(!late, "{how}: {said:?}, {open:?}");
                    self.pass(0);
                }
            }
        }
        self.runtime.update(talia_native::app::quit);
        assert!(self.copy.told().contains("\"version\":\"0.2.0\""));
    }
}

/// A program that stands for a server whose data are at `data`.
fn server(path: &Path, data: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let head = String::from_utf8_lossy(STAND_IN);
    let text = format!("{head}[ \"$1 $2\" = 'service last-migration' ] && echo {data}\n");
    std::fs::write(path, text).expect("a program");
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(path, runs).expect("its mode");
}

/// Nobody else may write to it.
fn close(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if path.is_dir() { 0o755 } else { 0o644 };
    let mode = std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(path, mode).expect("its mode");
}

#[test]
fn a_version_put_there_while_the_app_runs_is_said_and_one_press_restarts_into_it() {
    let mut folder = Folder::new(scene("light"));
    for _ in 0..3 {
        folder.pass(20_000);
    }
    assert!(folder.runtime.find("release").is_none());
    folder.put("0.2.0", "Lists scroll again", FITS);
    folder.is_ready("0.2.0");
    assert_eq!(
        toasted(&folder.runtime),
        toast("Update 0.2.0 is ready", "Lists scroll again")
    );
    // Once.
    let said = |folder: &Folder| main_of(&folder.runtime).notices_said().len();
    let before = said(&folder);
    folder.pass(60_000);
    assert_eq!(said(&folder), before);
    // Threads run in the scene, but on a server that stays.
    assert!(folder.runtime.state.threads_running().1 > 0);
    folder.press_update();
    folder.is_restarting("press");
}

/// The server that was told is left for another, and the button of its message is pressed.
fn press_out_of_sight(folder: &mut Folder) {
    folder.runtime.update(|app, _| {
        app.put_aside_scripted("env-told");
        let (_, fill) = { talia_native::scenes::ALL.iter() }
            .find(|(name, _)| *name == "light")
            .expect("the scene");
        fill(app);
        app.name_scripted("env");
    });
    settle(&mut folder.runtime);
    let all = folder.runtime.elements();
    let button = { all.iter() }
        .find(|one| one.path.ends_with("/content/words/actions/action"))
        .map(|one| one.path.clone());
    drop(all);
    folder.runtime.click(&button.expect("Restart to update"));
    settle(&mut folder.runtime);
}

#[test]
fn the_message_of_a_server_out_of_sight_restarts_at_once() {
    let mut folder = Folder::new(scene("light"));
    folder.put("0.2.0", "Lists scroll again", FITS);
    folder.is_ready("0.2.0");
    press_out_of_sight(&mut folder);
    folder.is_restarting("out of sight");
}

#[test]
fn a_restart_pressed_out_of_sight_asks_at_once_and_after_later_nothing_is_left() {
    let mut folder = Folder::new(scene("light"));
    folder.runtime.update(|app, _| {
        app.name_scripted("env-told");
        app.show_as_own();
    });
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    press_out_of_sight(&mut folder);
    assert!(says(&folder.runtime, "will be interrupted"));
    folder.click("update-later");
    folder.runtime.update(|app, tx| {
        app.switch_machine("env-told", tx);
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut folder.runtime);
    folder.pass(60_000);
    assert!(folder.runtime.find("update-question").is_none());
    assert!(!folder.runtime.state.updater.preparing());
    assert_eq!(folder.runtime.take_shell_request(), None);
}

#[test]
fn the_message_the_about_page_and_the_palette_restart_too() {
    for from in ["message", "about", "palette"] {
        let mut folder = Folder::new(scene("light"));
        folder.put("0.2.0", "Lists scroll again", FITS);
        folder.is_ready("0.2.0");
        match from {
            "message" => {
                let all = folder.runtime.elements();
                let button = { all.iter() }
                    .find(|one| one.path.ends_with("/content/words/actions/action"))
                    .map(|one| one.path.clone());
                drop(all);
                folder.runtime.click(&button.expect("Restart to update"));
                settle(&mut folder.runtime);
            }
            "about" => {
                folder.runtime.update(|app, _| {
                    app.main_mut().expect("a window").open_settings(Page::About);
                });
                settle(&mut folder.runtime);
                assert!(says(&folder.runtime, "Update 0.2.0 downloaded."));
                // There is no page of it.
                assert!(folder.runtime.find("release-downloads").is_none());
                folder.click("release-update");
            }
            _ => {
                crate::palette::chord(&mut folder.runtime);
                crate::enter(&mut folder.runtime, "update talia");
            }
        }
        folder.is_restarting(from);
    }
}

#[test]
fn a_folder_that_is_not_there_or_holds_nothing_newer_changes_nothing() {
    let mut folder = Folder::new(scene("light"));
    folder.put("0.0.9", "Older", FITS);
    folder.put("0.1.0", "This one", FITS);
    // As `sign-mac` names what it keeps.
    std::fs::create_dir(folder.versions.join("p2")).expect("a folder");
    let gone = |folder: &mut Folder| {
        for _ in 0..20 {
            folder.pass(20_000);
        }
        assert!(folder.runtime.find("release").is_none());
        assert_eq!(toasted(&folder.runtime), None);
    };
    gone(&mut folder);
    std::fs::remove_dir_all(&folder.versions).expect("removed");
    gone(&mut folder);
}

#[test]
fn what_others_can_write_to_or_what_is_not_its_sum_is_refused_aloud() {
    use std::os::unix::fs::PermissionsExt as _;
    type Spoil = fn(&Path);
    let spoils: [(Spoil, &str); 4] = [
        (
            |of| {
                let mode = std::fs::Permissions::from_mode(0o775);
                std::fs::set_permissions(of.parent().expect("it"), mode).expect("its mode");
            },
            "can be changed by others",
        ),
        (
            |of| {
                let sums = format!("{}  {}\n", "ab".repeat(32), LINUX.archive);
                std::fs::write(of.join("SHA256SUMS"), sums).expect("a file");
            },
            "its SHA-256 is another one",
        ),
        (
            |of| {
                let (real, name) = (of.join("elsewhere"), of.join(LINUX.archive));
                std::fs::rename(&name, &real).expect("moved");
                std::os::unix::fs::symlink(real, name).expect("a link");
            },
            "cannot be read",
        ),
        (
            |of| {
                std::fs::rename(of, of.with_file_name("0.3.0")).expect("renamed");
            },
            "is not of version 0.3.0",
        ),
    ];
    for (spoil, words) in spoils {
        let mut folder = Folder::new(scene("light"));
        folder.put("0.2.0", "Lists", FITS);
        spoil(&folder.versions.join("0.2.0"));
        folder.until(words, |runtime| says(runtime, "Could not download update"));
        assert!(says(&folder.runtime, words), "{words}");
        assert!(
            folder
                .runtime
                .state
                .updater
                .update()
                .expect("it")
                .downloaded
                .is_none()
        );
    }
}

/// The window of a run in which this app failed: its "Retry" is the only thing that downloads again.
#[test]
fn a_retry_of_a_run_downloads_again_what_this_app_could_not_download() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut folder = Folder::new(scene("light"));
    folder.put("0.2.0", "Lists", FITS);
    let version = folder.versions.join("0.2.0");
    let mode = std::fs::Permissions::from_mode(0o775);
    std::fs::set_permissions(&version, mode).expect("its mode");
    folder.until("failure", |runtime| {
        says(runtime, "Could not download update")
    });
    folder.runtime.update(|app, _| {
        app.update_everything();
        app.open_updates();
    });
    let own = |runtime: &Runtime<App>| {
        let run = runtime.state.everything.run();
        run.and_then(|run| run.own().cloned())
    };
    let failed = |runtime: &Runtime<App>| matches!(own(runtime), Some(Own::Failed(_)));
    folder.until("end of the run", failed);
    close(&version);
    for _ in 0..5 {
        folder.pass(60_000);
    }
    assert!(failed(&folder.runtime), "nothing tries again by itself");
    folder.click("updates-go");
    folder.is_ready("0.2.0");
    assert!(!failed(&folder.runtime), "{:?}", own(&folder.runtime));
}

/// The scene's server is the one the app started: its threads would be interrupted.
fn with_agents() -> Folder {
    let mut folder = Folder::new(scene("light"));
    folder.runtime.update(|app, _| app.show_as_own());
    assert!(folder.runtime.state.threads_running().0 > 0);
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    folder
}

/// Of the scene's threads only so many run, each with a run that was asked for at that time.
fn works(folder: &mut Folder, runs: &[i64]) {
    use std::sync::Arc;
    let runs = runs.to_vec();
    folder.runtime.update(move |app, _| {
        set_to_work(app, false);
        let main = app.main_mut().expect("a window");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        assert!(shell.threads.len() >= runs.len());
        for (thread, asked) in shell.threads.iter_mut().zip(runs) {
            let thread = Arc::make_mut(thread);
            thread.turn_over = false;
            thread.state = ThreadState::Working;
            thread.run.requested = Some(asked);
        }
        main.show_at_once(view);
    });
    settle(&mut folder.runtime);
}

/// Every thread of the scene is done, or one runs again.
fn agents_work(folder: &mut Folder, work: bool) {
    folder.runtime.update(|app, _| set_to_work(app, work));
    settle(&mut folder.runtime);
}

pub(crate) fn set_to_work(app: &mut App, work: bool) {
    use std::sync::Arc;
    let main = app.main_mut().expect("a window");
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    for (at, thread) in shell.threads.iter_mut().enumerate() {
        let works = work && at == 0;
        let thread = Arc::make_mut(thread);
        thread.turn_over = !works;
        thread.state = if works {
            ThreadState::Working
        } else {
            ThreadState::Idle
        };
    }
    main.show_at_once(view);
}

#[test]
fn agents_are_waited_for_also_while_a_server_is_added() {
    let mut folder = with_agents();
    folder.runtime.update(|app, _| {
        app.name_scripted("env-desk");
        app.show_as_own();
    });
    settle(&mut folder.runtime);
    folder.press_update();
    folder.click("update-when-done");
    folder.runtime.update(|app, _| app.add_machine());
    settle(&mut folder.runtime);
    assert!(folder.runtime.state.main().is_none());
    folder.pass(0);
    folder.pass(60_000);
    assert!(!folder.runtime.state.updater.preparing());
    assert!(folder.runtime.state.updater.versions.waits());
}

#[test]
fn an_agent_that_begins_after_the_press_is_asked_about() {
    let mut folder = with_agents();
    agents_work(&mut folder, false);
    folder.runtime.update(|app, _| {
        app.press_update();
        assert!(app.updater.preparing());
        set_to_work(app, true);
    });
    prepared(&mut folder.runtime);
    settle(&mut folder.runtime);
    assert_eq!(folder.runtime.take_shell_request(), None);
    assert!(says(&folder.runtime, "will be interrupted"));
    // The one that was ready has been let go of.
    assert_eq!(folder.copy.told(), "gone");
    std::fs::remove_file(folder.copy.home.path().join("told")).expect("its words");
    folder.click("update-restart");
    folder.is_restarting("the question");
}

#[test]
fn a_version_that_comes_before_the_last_update_is_done_is_taken_a_little_later() {
    let mut folder = Folder::new(scene("light"));
    // The app tries at its start whether its place can be written to, and holds the folder for that.
    folder.until("answer about the place", |runtime| {
        runtime.state.updater.update().is_some()
    });
    let busy = talia_native_client::updater::place::Folder::take_idle(&folder.copy.app);
    let busy = busy.expect("the folder of the updater");
    folder.put("0.2.0", "Lists", FITS);
    // It finds the version, for a moment says that it fetches it, and forgets it: the folder is held.
    // `release` is what was last fetched, and stays: without it nothing was tried yet.
    assert!(folder.runtime.state.updater.release().is_none());
    folder.until("try that is given up", |runtime| {
        let updater = &runtime.state.updater;
        let tried = { updater.release() }.is_some_and(|release| release.version == "0.2.0");
        let update = updater.update();
        tried && update.is_some_and(|update| update.status == Status::UpToDate)
    });
    assert_eq!(toasted(&folder.runtime), None);
    assert!(folder.runtime.find("release").is_none());
    drop(busy);
    folder.is_ready("0.2.0");
    folder.press_update();
    folder.is_restarting("press");
}

#[test]
fn agents_at_work_are_asked_about_and_can_be_waited_for() {
    let mut folder = with_agents();
    works(&mut folder, &[1]);
    folder.press_update();
    assert!(says(&folder.runtime, "will be interrupted"));
    folder.click("update-when-done");
    assert!(folder.runtime.find("update-question").is_none());
    assert!(says(&folder.runtime, "Restarts when 1 agent is done"));
    folder.pass(600_000);
    assert_eq!(folder.runtime.take_shell_request(), None);
    // One stops, and goes on with a message that waited.
    agents_work(&mut folder, false);
    folder.pass(0);
    agents_work(&mut folder, true);
    folder.pass(6_000);
    assert!(!folder.runtime.state.updater.preparing());
    agents_work(&mut folder, false);
    folder.pass(4_000);
    assert!(!folder.runtime.state.updater.preparing());
    folder.pass(5_000);
    folder.is_restarting("press");
}

/// One that waits for agents that are done by now.
fn waiting() -> Folder {
    let mut folder = with_agents();
    folder.press_update();
    folder.click("update-when-done");
    agents_work(&mut folder, false);
    folder.pass(0);
    folder
}

fn begins_not(folder: &mut Folder, what: &str) {
    folder.pass(60_000);
    let versions = &folder.runtime.state.updater;
    assert!(!versions.preparing() && versions.versions.waits(), "{what}");
}

#[test]
fn a_restart_that_waited_begins_only_when_somebody_is_there() {
    let mut folder = waiting();
    let heard = |folder: &mut Folder, event| {
        let app = |app: &mut App, _: &mut rune::Tx| app.presence.heard(event);
        folder.runtime.update(app);
    };
    heard(&mut folder, PowerEvent::ScreenLocked);
    begins_not(&mut folder, "locked");
    heard(&mut folder, PowerEvent::ScreenUnlocked);
    heard(&mut folder, PowerEvent::SessionInactive);
    begins_not(&mut folder, "another person's session");
    heard(&mut folder, PowerEvent::SessionActive);
    folder.runtime.state.presence.idle = || Some(Duration::from_secs(60));
    begins_not(&mut folder, "the screen may sleep");
    assert_eq!(folder.stands(), Some(Stands::Away));
    // The mouse moves all the time.
    folder.runtime.state.presence.idle = || Some(Duration::ZERO);
    folder.pass(0);
    folder.pass(60_000);
    folder.is_restarting("somebody is back");
}

#[test]
fn a_restart_that_waited_opens_no_closed_window() {
    let mut folder = waiting();
    folder.runtime.update(|app, tx| {
        app.outlives_window(|| ());
        closing::closed(app, tx);
    });
    begins_not(&mut folder, "closed");
    let told = Told {
        server: "gone".to_owned(),
        thread: "gone".to_owned(),
    };
    folder
        .runtime
        .update(move |app, tx| clicked(app, &told, tx));
    folder.pass(0);
    folder.pass(60_000);
    folder.is_restarting("the window is back");
}

/// Whoever agreed to it and then closed the window did not mean the agents that began since, but
/// those that worked at the press.
#[test]
fn a_leave_to_interrupt_agents_is_for_those_of_the_press_also_after_the_window_was_closed() {
    let mut folder = with_agents();
    works(&mut folder, &[1]);
    folder.runtime.update(|app, tx| {
        app.restart_when_free(app.works_here());
        app.outlives_window(|| ());
        closing::closed(app, tx);
    });
    folder.pass(0);
    let told = Told {
        server: "gone".to_owned(),
        thread: "gone".to_owned(),
    };
    folder
        .runtime
        .update(move |app, tx| clicked(app, &told, tx));
    works(&mut folder, &[1, 2]);
    begins_not(&mut folder, "an agent that began since");
    assert_eq!(folder.stands(), Some(Stands::Agents(1)));
    works(&mut folder, &[1]);
    folder.pass(0);
    folder.pass(60_000);
    folder.is_restarting("only what was agreed to works");
}

#[test]
fn a_restart_that_waited_does_not_close_what_is_open() {
    let mut folder = waiting();
    folder.runtime.update(|app, _| {
        let now = app.time();
        app.main_mut().expect("main").open_palette(now);
    });
    settle(&mut folder.runtime);
    begins_not(&mut folder, "a dialog");
    assert!(says(&folder.runtime, "you have closed what is open"));
    folder.runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut folder.runtime);
    // The window is looked at again a second later.
    folder.pass(1_000);
    folder.pass(60_000);
    folder.is_restarting("the closed dialog");
}

#[test]
fn a_restart_that_waited_leaves_a_field_alone_but_not_a_messages_or_a_search() {
    let mut folder = waiting();
    folder.runtime.update(|app, tx| {
        let now = app.time();
        let main = app.main_mut().expect("main");
        let mut config = main.server_config().value().clone();
        config["threadFind"] = serde_json::json!(true);
        main.set_config(&config);
        assert!(main.open_find(now));
        tx.focus_when_shown("thread-find-field", false);
    });
    settle(&mut folder.runtime);
    let kept = |folder: &Folder, field: &str| {
        let shown = folder.runtime.elements();
        let held = shown.iter().find(|one| one.focused && !one.exiting);
        let held = held.map(|one| (one.role, one.path.clone()));
        let is_it = { held.as_ref() }.is_some_and(|(role, path)| {
            matches!(*role, "textbox" | "searchbox") && path.split('/').any(|part| part == field)
        });
        assert!(is_it, "{field}: {held:?}");
    };
    kept(&folder, "thread-find-field");
    folder.pass(1_000);
    assert!(folder.counts(), "a search: {:?}", folder.stands());
    // As "Rename" of its menu does: the keyboard goes into the field.
    folder.runtime.update(|app, tx| {
        let main = app.main_mut().expect("main");
        main.close_find();
        let thread = main.thread_id().expect("a thread").to_owned();
        main.start_title_rename(&thread);
        tx.focus_when_shown("title-rename", false);
    });
    settle(&mut folder.runtime);
    kept(&folder, "title-rename");
    type_in(&mut folder.runtime, "Winter lamps");
    begins_not(&mut folder, "a title being written");
    assert_eq!(folder.stands(), Some(Stands::Field));
    let written = main_of(&folder.runtime).title_rename().expect("the field");
    assert!(written.text.text.contains("Winter lamps"));
    folder.runtime.update(|app, tx| {
        app.main_mut().expect("main").cancel_title_rename();
        tx.focus("message", true);
    });
    settle(&mut folder.runtime);
    kept(&folder, "message");
    folder.pass(1_000);
    folder.pass(60_000);
    folder.is_restarting("the message, whose words are kept");
}

/// Only this app is behind, and no agent works when the person presses `press` in its window, nor
/// in the `then` milliseconds after it.
fn pressed_while_quiet(press: fn(&mut App), then: i64) {
    thread_local!(static PASSED: Cell<i64> = const { Cell::new(0) });
    PASSED.set(0);
    let mut folder = Folder::new(scene_timed("light", || scenes::NOW + PASSED.get()));
    folder.runtime.update(|app, _| app.show_as_own());
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    agents_work(&mut folder, false);
    folder.runtime.update(move |app, _| press(app));
    settle(&mut folder.runtime);
    PASSED.set(then);
    settle(&mut folder.runtime);
    assert!(folder.runtime.state.updater.versions.waits());
    // Nobody agreed to this one.
    agents_work(&mut folder, true);
    begins_not(&mut folder, "an agent that began since");
    assert!(says(&folder.runtime, "Restarts when 1 agent is done"));
    agents_work(&mut folder, false);
    folder.pass(0);
    folder.pass(60_000);
    folder.is_restarting("quiet again");
}

#[test]
fn everything_when_they_are_done_interrupts_no_agent_that_began_since() {
    pressed_while_quiet(App::update_everything_when_done, 6_000);
}

#[test]
fn everything_now_agrees_only_to_what_the_window_said() {
    pressed_while_quiet(App::update_everything, 1_000);
}

/// Everything is updated, and this app counts down.
fn about_to_restart() -> Folder {
    let mut folder = Folder::new(scene("light"));
    folder.runtime.update(|app, _| app.show_as_own());
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    agents_work(&mut folder, false);
    folder.runtime.update(|app, _| app.update_everything());
    settle(&mut folder.runtime);
    assert!(folder.runtime.state.updater.versions.waits());
    folder
}

fn hide_the_sidebar(folder: &mut Folder, hidden: bool) {
    let app = move |app: &mut App, _: &mut rune::Tx| {
        app.main_mut().expect("main").sidebar_hidden = hidden;
    };
    folder.runtime.update(app);
    settle(&mut folder.runtime);
}

#[test]
fn later_keeps_the_app_from_its_restart_wherever_it_is_pressed() {
    for from in ["foot", "list", "message"] {
        let mut folder = about_to_restart();
        if from == "foot" {
            assert!(folder.runtime.find("updates-list").is_none());
            folder.click("update-capsule:Later");
        } else if from == "list" {
            folder.click("release");
            folder.click("updates-later");
        } else {
            hide_the_sidebar(&mut folder, true);
            let shown = folder.runtime.elements();
            let later = { shown.iter() }.find(|one| {
                let said = [&one.text, &one.label, &one.accessible_name];
                one.role == "button" && said.into_iter().flatten().any(|said| said == "Later")
            });
            let path = later.expect("Later").path.clone();
            drop(shown);
            folder.runtime.click(&path);
            settle(&mut folder.runtime);
            assert!(!says(&folder.runtime, "Restarts in"));
            hide_the_sidebar(&mut folder, false);
        }
        assert!(folder.runtime.state.everything.run().is_none());
        assert!(folder.runtime.find("updates-list").is_none(), "{from}");
        assert!(!says(&folder.runtime, "Restart in"), "{from}");
        folder.pass(0);
        folder.pass(60_000);
        assert!(!folder.runtime.state.updater.preparing(), "{from}");
        assert!(!folder.runtime.state.updater.versions.waits(), "{from}");
        // The arrow still offers it.
        assert!(folder.runtime.find("release").is_some());
        folder.press_update();
        folder.is_restarting(from);
    }
}

/// A run in which one machine has begun, and this app has a version ready.
fn with_a_machine() -> Folder {
    let mut folder = Folder::new(scene("update-server"));
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    agents_work(&mut folder, false);
    folder.runtime.update(|app, _| app.update_everything());
    settle(&mut folder.runtime);
    let run = folder.runtime.state.everything.run().expect("a run");
    assert!(run.is_open());
    folder
}

/// The programs of that machine are not updated, and neither is its server.
fn it_fails(folder: &mut Folder) {
    let failed = serde_json::json!({"status": "failed", "message": "npm failed."});
    program_ends(&mut folder.runtime, &failed);
    let (number, _) = followed(&folder.runtime, UPDATE_SERVER_PROGRESS).expect("the server's");
    let refusal = Refusal {
        tag: "ServerSelfUpdateError".to_owned(),
        text: serde_json::json!({"reason": "There is no room."}).to_string(),
    };
    let news = News::Ended(Some(refusal));
    hear(&mut folder.runtime, Event::Streamed { number, news });
}

#[test]
fn after_a_failure_the_app_restarts_only_when_the_person_says_so() {
    let mut folder = with_a_machine();
    it_fails(&mut folder);
    let own = |folder: &Folder| {
        let run = folder.runtime.state.everything.run().expect("a run");
        run.own().cloned()
    };
    assert_eq!(own(&folder), Some(Own::Asks));
    folder.pass(0);
    folder.pass(60_000);
    assert!(!folder.runtime.state.updater.preparing());
    folder.runtime.update(|app, _| app.open_updates());
    settle(&mut folder.runtime);
    folder.click("updates-restart");
    folder.is_restarting("the person's word");
}

/// The restart was chosen outside of the run, and a machine that failed keeps the run at the foot.
#[test]
fn a_restart_counts_down_at_the_foot_whatever_else_stands_there() {
    for before in ["asks", "later", "waits"] {
        let mut folder = with_a_machine();
        if before == "waits" {
            folder.runtime.update(|app, _| {
                app.everything.show(Default::default());
                app.dismiss_updates();
                app.update_everything_when_done();
            });
            agents_work(&mut folder, true);
        } else {
            it_fails(&mut folder);
        }
        if before == "later" {
            folder.runtime.update(|app, _| app.restart_later());
        }
        settle(&mut folder.runtime);
        let foot = |folder: &Folder| folder.runtime.state.capsule().expect("the foot");
        assert!(!foot(&folder).counts, "{before}");
        folder
            .runtime
            .update(|app, _| app.restart_when_free(app.works_here()));
        settle(&mut folder.runtime);
        assert!(folder.counts(), "{before}: {:?}", folder.stands());
        assert!(foot(&folder).counts, "{before}: {:?}", foot(&folder));
        folder.click("release");
        assert!(says(&folder.runtime, "restarts in 5s"), "{before}");
        // "Later" ends that restart and leaves the rest as it was.
        folder.click("updates-later");
        assert!(!folder.counts() && !foot(&folder).counts, "{before}");
    }
}

/// "Later", while a machine of the run is not done yet or failed, is no last word.
#[test]
fn after_later_the_list_of_a_run_still_offers_the_restart() {
    let mut folder = with_a_machine();
    it_fails(&mut folder);
    folder.runtime.update(|app, _| app.restart_later());
    settle(&mut folder.runtime);
    folder.click("release");
    folder.click("updates-restart");
    folder.is_restarting("after Later");
}

/// The same while an agent works: the person is asked before it is stopped.
#[test]
fn after_later_the_restart_of_the_list_asks_about_agents() {
    let mut folder = Folder::new(scene("update-server"));
    folder.runtime.update(|app, _| app.show_as_own());
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    agents_work(&mut folder, false);
    let failed = talia_native::updates_scenes::failed_machine();
    folder.runtime.update(|app, _| {
        app.everything.show(failed);
        app.restart_when_free(app.works_here());
        app.restart_later();
    });
    agents_work(&mut folder, true);
    let run = folder.runtime.state.everything.run().expect("a run");
    // It was none of the run's, and "Retry" leaves it out all the same.
    assert_eq!(run.behind.as_deref(), Some("0.2.0"));
    // In a narrow sidebar "Dismiss" lies on the middle of the foot.
    folder.runtime.update(|app, _| app.open_updates());
    settle(&mut folder.runtime);
    folder.click("updates-restart");
    assert!(folder.runtime.find("update-question").is_some());
    assert!(!folder.runtime.state.updater.preparing());
}

/// A restart that was chosen outside of the run is not put away with it.
#[test]
fn dismiss_of_a_failed_machine_keeps_a_restart_that_waits() {
    let mut folder = with_agents();
    works(&mut folder, &[1]);
    let failed = talia_native::updates_scenes::failed_machine();
    folder.runtime.update(|app, _| {
        app.everything.show(failed);
        app.restart_when_free(Default::default());
    });
    settle(&mut folder.runtime);
    // In a narrow sidebar "Dismiss" lies on the middle of the foot.
    folder.runtime.update(|app, _| app.open_updates());
    settle(&mut folder.runtime);
    folder.click("updates-dismiss");
    assert!(folder.runtime.state.everything.run().is_none());
    assert_eq!(folder.stands(), Some(Stands::Agents(1)));
}

/// "Retry" is about the machine that failed.
#[test]
fn retry_does_not_take_later_back() {
    let mut folder = with_a_machine();
    it_fails(&mut folder);
    folder.runtime.update(|app, _| app.restart_later());
    settle(&mut folder.runtime);
    folder.click("update-capsule:Retry");
    let run = folder.runtime.state.everything.run().expect("a run");
    assert!(run.is_open() && run.app.is_none() && run.behind.is_some());
}

/// The server had taken its update on, and says only then that it failed.
#[test]
fn a_late_failure_keeps_the_app_from_its_restart_until_the_person_says_so() {
    let mut folder = with_a_machine();
    let done = serde_json::json!({"status": "succeeded", "message": null});
    program_ends(&mut folder.runtime, &done);
    let complete = serde_json::json!({"type": "complete", "result": {"targetVersion": "0.1.17",
        "method": "boot-service", "updateId": "this"}});
    says_to(&mut folder.runtime, UPDATE_SERVER_PROGRESS, complete);
    let own = |folder: &Folder| {
        let run = folder.runtime.state.everything.run().expect("a run");
        run.own().cloned()
    };
    assert_eq!(own(&folder), Some(Own::Restarts));
    assert!(folder.runtime.state.updater.versions.waits());
    let ready = serde_json::json!({"type": "ready", "payload": {"at": "later",
        "environment": {"serverVersion": "0.1.16"}, "updateOutcome": {"id": "this",
        "status": "rolled-back", "fromVersion": "0.1.16", "targetVersion": "0.1.17",
        "reason": "It did not start."}}});
    says_to(&mut folder.runtime, LIFECYCLE, ready);
    assert_eq!(own(&folder), Some(Own::Asks));
    folder.pass(0);
    folder.pass(60_000);
    assert!(!folder.runtime.state.updater.versions.waits());
    assert!(!folder.runtime.state.updater.preparing());
    folder.runtime.update(|app, _| app.open_updates());
    settle(&mut folder.runtime);
    folder.click("updates-restart");
    folder.is_restarting("the person's word");
}

#[test]
fn a_run_goes_to_the_version_that_it_began_with() {
    let mut folder = with_a_machine();
    folder.put("0.3.0", "More", FITS);
    let available = |runtime: &Runtime<App>| {
        let update = runtime.state.updater.update().expect("an update");
        update.available.clone()
    };
    for _ in 0..10 {
        folder.pass(20_000);
        assert_eq!(available(&folder.runtime).as_deref(), Some("0.2.0"));
    }
    let run = folder.runtime.state.everything.run().expect("a run");
    assert_eq!(run.goal.as_deref(), Some("0.2.0"));
    // After it the newer one is taken up.
    it_fails(&mut folder);
    folder.until("the newer version", |runtime| {
        available(runtime).as_deref() == Some("0.3.0")
    });
}

#[test]
fn a_restart_agreed_to_interrupts_agents_but_not_those_of_later() {
    let mut folder = with_agents();
    works(&mut folder, &[1]);
    folder
        .runtime
        .update(|app, _| app.restart_when_free(app.works_here()));
    settle(&mut folder.runtime);
    assert!(folder.counts(), "{:?}", folder.stands());
    // The same thread goes on with another message, which nobody agreed to.
    works(&mut folder, &[2]);
    begins_not(&mut folder, "an agent that began meanwhile");
    assert_eq!(folder.stands(), Some(Stands::Agents(1)));
    works(&mut folder, &[1]);
    folder.pass(0);
    folder.pass(60_000);
    folder.is_restarting("agreed to");
}

thread_local!(static LATE: Cell<i64> = const { Cell::new(0) });

/// "Update" was pressed in the window of the arrow, with the clock of the test. Somebody moves the mouse all
/// the time. The threads of `at_press` work when it is pressed.
fn pressed_in_the_window(at_press: &[i64]) -> Folder {
    LATE.set(0);
    let mut folder = Folder::new(scene_timed("light", || scenes::NOW + LATE.get()));
    folder.runtime.update(|app, _| {
        app.show_as_own();
        app.presence.idle = || Some(Duration::ZERO);
    });
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    works(&mut folder, at_press);
    folder.click("release");
    folder.click("updates-go");
    folder
}

#[test]
fn the_foot_counts_down_and_moving_the_mouse_does_not_stop_it() {
    let mut folder = pressed_in_the_window(&[]);
    assert!(folder.runtime.find("updates-card").is_none());
    assert!(says(&folder.runtime, "Restart in 5s"));
    assert!(main_of(&folder.runtime).notices_said().is_empty());
    folder.seconds(2);
    assert!(says(&folder.runtime, "Restart in 3s"));
    // Without the sidebar a message says it, and only then.
    hide_the_sidebar(&mut folder, true);
    assert!(says(&folder.runtime, "Restarts in a few seconds."));
    folder.seconds(1);
    hide_the_sidebar(&mut folder, false);
    assert!(!says(&folder.runtime, "Restarts in a few seconds."));
    folder.click("release");
    assert!(says(&folder.runtime, "restarts in 2s"));
    folder.seconds(1);
    assert!(says(&folder.runtime, "restarts in 1s"));
    assert!(!folder.runtime.state.updater.preparing());
    folder.seconds(1);
    folder.is_restarting("the countdown");
}

/// One message at a time says that there is a new version.
#[test]
fn the_message_that_a_version_is_ready_goes_when_the_restart_is_said() {
    let mut folder = about_to_restart();
    assert!(main_of(&folder.runtime).notices_said().is_empty());
    hide_the_sidebar(&mut folder, true);
    let said = main_of(&folder.runtime).notices_said();
    let titles: Vec<&str> = said.iter().map(|(_, title, _)| title.as_str()).collect();
    assert_eq!(titles, ["talia 0.2.0 is ready"]);
}

/// The page that adds a server has neither a sidebar nor messages.
#[test]
fn nothing_counts_down_where_it_is_not_seen() {
    let mut folder = pressed_in_the_window(&[]);
    folder.runtime.update(|app, _| {
        app.name_scripted("env-desk");
        app.show_as_own();
        app.add_machine();
    });
    settle(&mut folder.runtime);
    assert!(folder.runtime.state.main().is_none());
    folder.seconds(60);
    assert!(!folder.runtime.state.updater.preparing());
    assert_eq!(folder.stands(), Some(Stands::Open));
}

/// The quit asks about words that were not saved, and an agent begins while the question stands.
#[test]
fn an_agent_that_begins_while_the_quit_asks_is_not_interrupted() {
    let (runtime, _) = editing();
    let mut folder = Folder::new(runtime);
    folder.runtime.update(|app, _| app.show_as_own());
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    works(&mut folder, &[]);
    write_more(&mut folder.runtime, "x");
    folder.runtime.update(|app, _| {
        app.update_everything();
        app.restart_now();
    });
    prepared(&mut folder.runtime);
    assert!(says(&folder.runtime, "Quit without saving?"));
    works(&mut folder, &[1]);
    folder.runtime.click("parting-yes");
    assert_eq!(folder.runtime.take_shell_request(), None);
    assert_eq!(folder.stands(), Some(Stands::Agents(1)));
}

/// A field that is neither in a dialog nor written down, and does not have the keyboard.
#[test]
fn a_name_half_written_and_left_is_waited_for() {
    let mut folder = pressed_in_the_window(&[]);
    let names = |folder: &mut Folder, words: &'static str| {
        let name = move |app: &mut App, _: &mut rune::Tx| {
            let main = app.main_mut().expect("main");
            main.name_definition(true);
            *main.naming_mut() = TextEdit::new(words);
        };
        folder.runtime.update(name);
        settle(&mut folder.runtime);
    };
    names(&mut folder, "ship");
    folder.seconds(60);
    assert!(!folder.runtime.state.updater.preparing());
    assert!(says(&folder.runtime, "the name of a new workflow"));
    // The field stays open when its page is left. Empty, it holds nothing.
    names(&mut folder, "");
    folder.seconds(6);
    folder.is_restarting("nothing is written");
}

/// The window can be used while "Restarting…" stands at its foot.
#[test]
fn what_is_begun_after_the_countdown_is_waited_for() {
    type Begun = (fn(&mut App), fn(&Stands) -> bool);
    let begin: [Begun; 2] = [
        (
            |app| {
                let main = app.main_mut().expect("main");
                main.name_definition(true);
                *main.naming_mut() = TextEdit::new("ship");
            },
            |stands| matches!(stands, Stands::Unsent(_)),
        ),
        (
            |app| set_to_work(app, true),
            |stands| *stands == Stands::Agents(1),
        ),
    ];
    for (begin, waits) in begin {
        let mut folder = pressed_in_the_window(&[]);
        folder.runtime.update(move |app, _| {
            app.restart_now();
            assert!(app.updater.preparing());
            begin(app);
        });
        prepared(&mut folder.runtime);
        settle(&mut folder.runtime);
        assert_eq!(folder.runtime.take_shell_request(), None);
        let stands = folder.stands().expect("it waits");
        assert!(waits(&stands), "{stands:?}");
    }
}

/// What was there at "Restart now" does not hold it back.
#[test]
fn restart_now_goes_on_over_what_was_written_before_it() {
    let mut folder = pressed_in_the_window(&[]);
    folder.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.name_definition(true);
        *main.naming_mut() = TextEdit::new("ship");
        app.restart_now();
    });
    folder.is_restarting("the press");
}

#[test]
fn restart_now_does_not_wait_for_the_end_of_the_countdown() {
    let mut folder = pressed_in_the_window(&[]);
    folder.click("release");
    folder.click("updates-restart");
    folder.is_restarting("Restart now");
}

#[test]
fn the_foot_says_how_many_agents_are_waited_for_and_asks_before_it_stops_them() {
    let mut folder = pressed_in_the_window(&[]);
    folder.seconds(2);
    works(&mut folder, &[1, 2]);
    assert!(says(&folder.runtime, "Restarts when 2 agents are done"));
    folder.seconds(60);
    assert!(!folder.runtime.state.updater.preparing());
    folder.click("release");
    folder.click("updates-restart");
    assert!(folder.runtime.find("update-question").is_some());
    assert!(says(&folder.runtime, "will be interrupted"));
    folder.click("update-when-done");
    folder.seconds(60);
    assert!(!folder.runtime.state.updater.preparing());
    assert_eq!(folder.stands(), Some(Stands::Agents(2)));
    works(&mut folder, &[]);
    assert_eq!(folder.stands(), Some(Stands::In(5)));
    folder.seconds(5);
    folder.is_restarting("the agents are done");
}

/// The window named one agent, and "Update" agreed to that one for as long as the run lasts.
#[test]
fn an_agent_of_the_press_is_interrupted_and_one_of_later_is_not() {
    let mut folder = pressed_in_the_window(&[1]);
    assert!(folder.counts(), "{:?}", folder.stands());
    // The person locks the screen, and somebody else's message starts an agent.
    let heard = |folder: &mut Folder, event| {
        let app = |app: &mut App, _: &mut rune::Tx| app.presence.heard(event);
        folder.runtime.update(app);
        settle(&mut folder.runtime);
    };
    heard(&mut folder, PowerEvent::ScreenLocked);
    assert_eq!(folder.stands(), Some(Stands::Away));
    works(&mut folder, &[1, 2]);
    folder.seconds(60);
    heard(&mut folder, PowerEvent::ScreenUnlocked);
    assert!(says(&folder.runtime, "Restarts when 1 agent is done"));
    works(&mut folder, &[1]);
    folder.seconds(5);
    folder.is_restarting("the agent of later is done");
}

#[test]
fn after_later_in_the_countdown_the_arrow_leads_back() {
    let mut folder = pressed_in_the_window(&[]);
    folder.seconds(2);
    folder.click("update-capsule:Later");
    assert!(folder.runtime.find("update-capsule").is_none());
    folder.seconds(60);
    assert!(!folder.runtime.state.updater.preparing());
    assert_eq!(folder.stands(), None);
    folder.click("release");
    folder.click("updates-go");
    assert_eq!(folder.stands(), Some(Stands::In(5)));
    folder.seconds(5);
    folder.is_restarting("the second time");
}

#[test]
fn what_is_written_and_kept_nowhere_is_named_and_waited_for() {
    let mut folder = pressed_in_the_window(&[]);
    folder.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_settings(Page::Scheduled);
        main.new_task();
    });
    settle(&mut folder.runtime);
    let words = "sent or discarded what is typed into Settings";
    assert!(says(&folder.runtime, words), "{:?}", folder.stands());
    folder.seconds(60);
    assert!(!folder.runtime.state.updater.preparing());
    folder
        .runtime
        .update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut folder.runtime);
    folder.seconds(6);
    folder.is_restarting("nothing is lost");
}

#[test]
fn what_is_dictated_is_waited_for() {
    let (runtime, _mic) = crate::dictation::ready();
    let mut folder = Folder::new(runtime);
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    crate::dictation::click(&mut folder.runtime, "dictate");
    folder.runtime.update(|app, _| app.update_everything());
    settle(&mut folder.runtime);
    assert!(says(&folder.runtime, "when you have finished dictating"));
    begins_not(&mut folder, "somebody speaks");
    crate::dictation::click(&mut folder.runtime, "dictate");
    crate::dictation::written(&mut folder.runtime, "and the horn");
    assert!(folder.counts(), "{:?}", folder.stands());
    folder.pass(60_000);
    folder.is_restarting("the words are there");
    let words = main_of(&folder.runtime).draft_words();
    assert!(words.contains("and the horn"));
}

#[test]
fn later_ends_the_wait_and_now_does_not_wait() {
    let mut folder = with_agents();
    folder.press_update();
    folder.click("update-when-done");
    folder.press_update();
    folder.click("update-later");
    assert!(!folder.runtime.state.updater.versions.waits());
    agents_work(&mut folder, false);
    folder.pass(0);
    folder.pass(60_000);
    assert!(!folder.runtime.state.updater.preparing());
    agents_work(&mut folder, true);
    folder.press_update();
    folder.click("update-restart");
    folder.is_restarting("press");
}

#[test]
fn a_version_for_other_servers_is_not_installed_and_says_why() {
    for (needs, words) in [
        ("talia-needs protocol 3", "It needs a newer server than"),
        ("", "It does not say which servers"),
    ] {
        let mut folder = Folder::new(scene("light"));
        folder.put("0.2.0", "Lists", needs);
        folder.is_ready("0.2.0");
        let (title, why) = toasted(&folder.runtime).expect("said");
        assert_eq!(title, "Update 0.2.0 cannot be installed");
        assert!(why.starts_with(words), "{why}");
        assert!(folder.runtime.find("release").is_none());
        folder.runtime.update(|app, _| {
            app.press_update();
            app.main_mut().expect("a window").open_settings(Page::About);
        });
        settle(&mut folder.runtime);
        assert!(!folder.runtime.state.updater.asking());
        assert!(says(&folder.runtime, words));
        // The next one fits.
        folder.put("0.2.1", "Lists", FITS);
        folder.is_ready("0.2.1");
        assert!(
            folder
                .runtime
                .state
                .updater
                .update()
                .expect("it")
                .refused
                .is_none()
        );
    }
}

/// The server beside the app counts as the one in a Mac's app does.
#[test]
fn a_version_whose_server_would_change_the_data_is_not_installed_and_says_why() {
    for (then, why) in [
        (Some("67"), "Its server would change your data (66 to 67)"),
        (Some("65"), "Its server is older than your data"),
        (None, "It cannot be told what its server would do"),
        (Some("66"), ""),
    ] {
        let mut folder = Folder::new(scene("light"));
        let beside = |app: &Path| app.with_file_name("talia");
        server(&beside(&folder.copy.app), "66");
        // As long as the app starts a server of its own.
        folder.runtime.update(|app, _| app.show_as_own());
        folder.put_with("0.2.0", "Lists", FITS, then);
        folder.is_ready("0.2.0");
        let needs = folder.runtime.state.updater.versions.needs();
        let data = needs.expect("asked").data.expect("a server");
        let state = |of: &str| of.parse::<i64>().ok();
        assert_eq!(data, (Some(66), then.and_then(state)));
        let refusal = needs.expect("asked").refusal(&[], true);
        assert!(refusal.unwrap_or_default().starts_with(why));
    }
    // Without one there is nothing to say of data.
    let mut folder = Folder::new(scene("light"));
    folder.put_with("0.2.0", "Lists", FITS, Some("67"));
    folder.is_ready("0.2.0");
    let needs = folder.runtime.state.updater.versions.needs();
    assert_eq!(needs.expect("asked").data, None);
}

#[test]
fn words_that_are_still_dictated_are_written_down_before_the_restart() {
    let (runtime, _mic) = crate::dictation::ready();
    let mut folder = Folder::new(runtime);
    folder.put("0.2.0", "Lists", FITS);
    folder.is_ready("0.2.0");
    crate::dictation::click(&mut folder.runtime, "dictate");
    folder.press_update();
    folder.pass(1_000);
    assert_eq!(folder.runtime.take_shell_request(), None);
    crate::dictation::written(&mut folder.runtime, "and the horn");
    folder.pass(1_000);
    folder.is_restarting("press");
    assert!(
        main_of(&folder.runtime)
            .draft_words()
            .contains("and the horn")
    );
}

#[test]
fn words_that_could_not_be_written_down_hold_the_restart_back() {
    for silent in [false, true] {
        let (runtime, _mic) = crate::dictation::ready();
        let mut folder = Folder::new(runtime);
        folder.put("0.2.0", "Lists", FITS);
        folder.is_ready("0.2.0");
        crate::dictation::click(&mut folder.runtime, "dictate");
        folder.press_update();
        if !silent {
            let failure = Failure {
                message: "Could not transcribe this recording.".to_owned(),
                again: true,
            };
            crate::dictation::heard(&mut folder.runtime, Heard::Failed(failure));
        }
        folder.pass(if silent { 21_000 } else { 0 });
        assert!(says(&folder.runtime, "talia was not restarted"), "{silent}");
        assert!(!folder.runtime.state.updater.asking());
        assert_eq!(folder.runtime.take_shell_request(), None);
    }
}
