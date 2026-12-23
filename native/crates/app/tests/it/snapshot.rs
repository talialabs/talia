//! "Take snapshot" with the system stood in: no picture of a screen is taken here.

use std::sync::Arc;

use rune::privacy::{self, Permission, PermissionStatus};
use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native_client::snapshot::{self, Ask, Desktop, Failure, Taken};
use talia_native_client::{Action, Event};

use crate::palette::chord;
use crate::window::{actions, main_of, toasted};
use crate::{scene, settle};

#[derive(Debug)]
struct Stood {
    asks_leave: bool,
    taken: Result<(), fn() -> Failure>,
}

impl Desktop for Stood {
    fn take(&self, _: &Ask) -> Result<Taken, Failure> {
        self.taken.map_err(|failure| failure())?;
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0, 0, 0, 4, 0, 0, 0, 3, 8, 6, 0, 0, 0]);
        Ok(Taken {
            png,
            app_name: "Notes".to_owned(),
            window_title: "Shopping".to_owned(),
            app_identifier: None,
        })
    }

    fn needs_screen_recording(&self) -> bool {
        self.asks_leave
    }
}

fn with(stood: Stood) -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.state.snapshots = Some(Arc::new(stood));
    runtime
}

fn choose(runtime: &mut Runtime<App>) {
    chord(runtime);
    for letter in "take snapshot".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

/// Does what the client does with the last capture asked for.
fn answered(runtime: &mut Runtime<App>) {
    let asked = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::SnapShot {
                number,
                desktop,
                ask,
                captured_at,
            } => Some((
                *number,
                snapshot::answer(desktop.as_ref(), ask, captured_at),
            )),
            _ => None,
        });
    let (number, answer) = asked.expect("a capture was asked for");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    runtime.update(|_, _| ());
}

#[test]
fn the_picture_goes_into_the_draft_with_what_it_is_of() {
    let mut runtime = with(Stood {
        asks_leave: false,
        taken: Ok(()),
    });
    choose(&mut runtime);
    assert!(main_of(&runtime).pictures().is_empty());
    answered(&mut runtime);
    let [picture] = main_of(&runtime).pictures() else {
        panic!("one picture");
    };
    assert!(picture.name.starts_with("window-"), "{}", picture.name);
    let source = picture.source.as_deref().expect("a source");
    assert_eq!(source["kind"], "snap-shot");
    assert_eq!(source["appName"], "Notes");
    assert_eq!(source["windowTitle"], "Shopping");
}

#[test]
fn a_failure_is_said_and_a_closed_chooser_is_not() {
    let mut runtime = with(Stood {
        asks_leave: false,
        taken: Err(|| Failure::Cancelled),
    });
    choose(&mut runtime);
    answered(&mut runtime);
    assert_eq!(toasted(&runtime), None);
    assert!(main_of(&runtime).pictures().is_empty());

    runtime.state.snapshots = Some(Arc::new(Stood {
        asks_leave: false,
        taken: Err(|| Failure::Refused),
    }));
    choose(&mut runtime);
    answered(&mut runtime);
    let said = toasted(&runtime).expect("a notice");
    assert_eq!(said.0, "Snapshot failed");
    assert_eq!(said.1, "Your desktop did not allow the snapshot.");
}

#[test]
fn a_mac_that_has_not_allowed_it_is_asked_and_told() {
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Denied);
    let mut runtime = with(Stood {
        asks_leave: true,
        taken: Ok(()),
    });
    choose(&mut runtime);
    let asked = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::SnapShot { .. }));
    assert!(!asked, "nothing is taken without leave");
    let said = toasted(&runtime).expect("a notice");
    assert_eq!(said.0, "Snapshot failed");
    assert!(said.1.contains("System Settings"), "{}", said.1);
    assert_eq!(privacy::take_open_settings_requests().len(), 1);
    privacy::clear_headless_state();
}

#[test]
fn a_system_that_cannot_has_no_row_for_it() {
    let mut runtime = scene("tools");
    chord(&mut runtime);
    for letter in "take snapshot".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let asked = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::SnapShot { .. }));
    assert!(!asked);
}
