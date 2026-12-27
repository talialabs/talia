//! The message to who has talia's old icon in the Dock, with a script in place of the Mac's
//! `osascript`.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::dock_icon::TITLE;
use talia_native::scenes;
use talia_native::{LEAST_SIZE, SIZE};
use talia_native_client::Store;
use talia_native_client::dock_icon::{Dock, GIVEN_FROM, MADE_FROM};
use talia_native_client::time::Millis;

use crate::server::until;
use crate::window::toasted;
use crate::{scene_folder, scene_with, settle};

const OLD: Option<Millis> = Some(GIVEN_FROM - 1);

/// A Mac: its Dock, and talia's folder, which stays through its starts.
struct Mac {
    home: tempfile::TempDir,
    folder: PathBuf,
}

impl Mac {
    /// `looks` and `renews` are what the Dock's script says.
    fn new(looks: &str, renews: &str) -> Self {
        let home = tempfile::tempdir().expect("a folder");
        let mac = Self {
            home,
            folder: scene_folder(),
        };
        mac.says(looks, renews);
        mac
    }

    fn with_old_icon(renews: &str) -> Self {
        Self::new(&seen(1, MADE_FROM - 1), renews)
    }

    fn says(&self, looks: &str, renews: &str) {
        let asked = self.home.path().join("asked");
        let body = format!(
            "#!/bin/sh\ncat > /dev/null\necho \"$4\" >> '{}'\ncase \"$4\" in\n\
             look) echo '{looks}' ;;\n*) echo '{renews}' ;;\nesac\n",
            asked.display()
        );
        let path = self.script();
        std::fs::write(&path, body).expect("a script");
        let runs = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(path, runs).expect("its mode");
    }

    fn script(&self) -> PathBuf {
        self.home.path().join("osascript")
    }

    /// What the Dock was asked for, in turn.
    fn asked(&self) -> Vec<String> {
        let asked = std::fs::read_to_string(self.home.path().join("asked")).unwrap_or_default();
        asked.lines().map(str::to_owned).collect()
    }

    fn start(&self, size: (f32, f32), since: Option<Millis>) -> Runtime<App> {
        let mut runtime = scene_with(self.folder.clone(), "tools", size, || scenes::NOW);
        let dock = Dock {
            osascript: self.script(),
        };
        let app = "/Applications/talia.app".into();
        runtime.state.look_at_dock(dock, app, since);
        settle(&mut runtime);
        runtime
    }

    /// Started, and the message is there.
    fn told(&self) -> Runtime<App> {
        let mut runtime = self.start(SIZE, OLD);
        until(&mut runtime, "the message", says(TITLE));
        settle(&mut runtime);
        runtime
    }

    /// Whether a further start asks the Dock nothing and says nothing.
    fn is_settled(&self) -> bool {
        let before = self.asked().len();
        let runtime = self.start(SIZE, OLD);
        let device = Store::new(self.folder.clone()).device();
        device.kept("dockIconSettled").is_some()
            && self.asked().len() == before
            && toasted(&runtime).is_none()
    }
}

fn seen(kept: usize, made: Millis) -> String {
    let made = vec![made.to_string(); kept].join(",");
    format!("{{\"managed\":false,\"kept\":{kept},\"made\":[{made}]}}")
}

fn says(title: &str) -> impl Fn(&Runtime<App>) -> bool {
    move |runtime| toasted(runtime).is_some_and(|(said, _)| said == title)
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    let button = { runtime.elements().into_iter() }.find(|one| {
        !one.exiting && one.key.as_deref() == Some(key) && one.path.contains("/notices")
    });
    runtime.click(&button.unwrap_or_else(|| panic!("no {key}")).path);
    settle(runtime);
}

const DONE: &str = r#"{"done":true,"why":""}"#;

#[test]
fn a_press_updates_the_dock_once_and_the_message_does_not_come_again() {
    let mac = Mac::with_old_icon(DONE);
    let mut runtime = mac.told();
    assert_eq!(mac.asked(), ["look"], "nothing is done before the press");
    press(&mut runtime, "action");
    until(
        &mut runtime,
        "the end",
        says("The Dock shows talia's new icon"),
    );
    assert_eq!(mac.asked(), ["look", "renew"]);
    assert!(mac.is_settled());
}

#[test]
fn put_away_it_does_not_come_again_and_the_dock_is_left_alone() {
    for way in ["other", "close"] {
        let mac = Mac::with_old_icon(DONE);
        let mut runtime = mac.told();
        press(&mut runtime, way);
        until(&mut runtime, way, |runtime| toasted(runtime).is_none());
        assert_eq!(mac.asked(), ["look"], "{way}");
        assert!(mac.is_settled(), "{way}");
    }
}

/// Not seen is not put away: the app was closed over it.
#[test]
fn a_message_that_nobody_touched_comes_with_the_next_start() {
    let mac = Mac::with_old_icon(DONE);
    drop(mac.told());
    drop(mac.told());
    assert_eq!(mac.asked(), ["look", "look"]);
}

#[test]
fn when_it_does_not_work_the_steps_by_hand_are_said() {
    let mac = Mac::with_old_icon(r#"{"done":false,"why":"the Dock did not come back"}"#);
    let mut runtime = mac.told();
    press(&mut runtime, "action");
    let failed = "The Dock icon could not be updated";
    until(&mut runtime, "the steps", says(failed));
    let (_, text) = toasted(&runtime).expect("a message");
    assert!(text.contains("Options > Keep in Dock"), "{text}");
    settle(&mut runtime);
    press(&mut runtime, "action");
    until(&mut runtime, "its end", |runtime| {
        toasted(runtime).is_none()
    });
    assert!(mac.is_settled());
}

/// The end is said, and nothing before it.
#[test]
fn what_is_under_way_can_be_closed() {
    let mac = Mac::with_old_icon(DONE);
    let go = mac.home.path().join("go");
    let waits = format!(
        "'; until [ -e '{}' ]; do sleep 0.01; done; echo '{DONE}",
        go.display()
    );
    mac.says(&seen(1, MADE_FROM - 1), &waits);
    let mut runtime = mac.told();
    press(&mut runtime, "action");
    until(&mut runtime, "a start", says("Updating the Dock icon…"));
    press(&mut runtime, "close");
    until(&mut runtime, "its end", |runtime| {
        toasted(runtime).is_none()
    });
    std::fs::write(go, "").expect("a file");
    until(
        &mut runtime,
        "the end",
        says("The Dock shows talia's new icon"),
    );
}

#[test]
fn who_has_no_old_icon_is_told_nothing() {
    // Not kept in the Dock, and put there anew since.
    for looks in [seen(0, 0), seen(1, MADE_FROM)] {
        let mac = Mac::new(&looks, DONE);
        let mut runtime = mac.start(SIZE, OLD);
        until(&mut runtime, "a question", |_| !mac.asked().is_empty());
        settle(&mut runtime);
        assert!(toasted(&runtime).is_none());
        // Nothing is kept of it: this copy may have been another one than the one in the Dock.
        mac.says(&seen(1, MADE_FROM - 1), DONE);
        drop(mac.told());
    }
    // Installed since: the Dock is not even asked.
    for since in [Some(GIVEN_FROM), None] {
        let mac = Mac::with_old_icon(DONE);
        let runtime = mac.start(SIZE, since);
        assert!(toasted(&runtime).is_none());
        assert!(mac.asked().is_empty());
    }
}

#[test]
fn the_buttons_are_there_in_the_least_window() {
    let mac = Mac::with_old_icon(DONE);
    let mut runtime = mac.start(LEAST_SIZE, OLD);
    until(&mut runtime, "the message", says(TITLE));
    settle(&mut runtime);
    for key in ["action", "other", "close"] {
        let all = runtime.elements().into_iter();
        let button = { all.filter(|one| one.path.contains("/notices")) }
            .find(|one| one.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no {key}"));
        let [left, top, wide, high] = button.rect;
        assert!(left >= 0.0 && left + wide <= LEAST_SIZE.0, "{key} {left}");
        assert!(top >= 0.0 && top + high <= LEAST_SIZE.1, "{key} {top}");
    }
}
