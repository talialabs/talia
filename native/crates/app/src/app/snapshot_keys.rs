//! The system's global shortcut (Carbon on a Mac), asked from a thread of its own: the answer
//! must not hold the window.

use std::sync::Arc;
use std::sync::mpsc;

use rune::{AppHandle, Shortcut, ShortcutId};

use super::App;
use super::snapshot_settings::Hotkeys;

struct System(mpsc::Sender<Option<Shortcut>>);

impl Hotkeys for System {
    fn bind(&self, chord: Option<Shortcut>) {
        // The thread ends with this; nothing is left to bind then.
        self.0.send(chord).ok();
    }
}

pub(crate) fn system(handle: AppHandle<App>) -> Arc<dyn Hotkeys> {
    let (send, asked) = mpsc::channel::<Option<Shortcut>>();
    std::thread::spawn(move || {
        let mut held: Option<ShortcutId> = None;
        for chord in asked {
            if let Some(id) = held.take() {
                // One the system dropped already is gone either way.
                handle.unregister_shortcut(id).ok();
            }
            let result = match &chord {
                None => Ok(()),
                Some(chord) => handle
                    .register_shortcut_named(
                        chord.clone(),
                        "snapshot",
                        "Take snapshot",
                        |app: &mut App, _| app.snapshot_pressed(),
                    )
                    .map(|id| held = Some(id)),
            };
            handle.update(move |app, _| app.snapshot_shortcut_bound(chord, result));
        }
    });
    Arc::new(System(send))
}
