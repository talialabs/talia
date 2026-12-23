//! The system's global shortcut (Carbon on a Mac), asked from a thread of its own: the answer
//! must not hold the window.

use std::sync::Arc;
use std::sync::mpsc;

use rune::{AppHandle, Shortcut, ShortcutError, ShortcutId};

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
        let mut held: Option<(Shortcut, ShortcutId)> = None;
        for chord in asked {
            let result = swap(
                &mut held,
                chord.as_ref(),
                |chord| {
                    handle.register_shortcut_named(
                        chord.clone(),
                        "snapshot",
                        "Take snapshot",
                        |app: &mut App, _| app.snapshot_pressed(),
                    )
                },
                // One the system dropped already is gone either way.
                |id| {
                    handle.unregister_shortcut(id).ok();
                },
            );
            handle.update(move |app, _| app.snapshot_shortcut_bound(chord, result));
        }
    });
    Arc::new(System(send))
}

/// Takes `chord` before the one held is let go, so that a refused one leaves that one working.
/// The chord held already is not asked for again.
fn swap<Id>(
    held: &mut Option<(Shortcut, Id)>,
    chord: Option<&Shortcut>,
    take: impl FnOnce(&Shortcut) -> Result<Id, ShortcutError>,
    release: impl FnOnce(Id),
) -> Result<(), ShortcutError> {
    if chord == held.as_ref().map(|(chord, _)| chord) {
        return Ok(());
    }
    let new = match chord {
        Some(chord) => Some((chord.clone(), take(chord)?)),
        None => None,
    };
    if let Some((_, id)) = std::mem::replace(held, new) {
        release(id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_chord_leaves_the_one_held() {
        let chord = |words: &str| words.parse::<Shortcut>().expect("a chord");
        let (one, two) = (chord("ctrl+shift+2"), chord("ctrl+alt+s"));
        let mut held = None;
        let none = |_: u8| panic!("nothing to let go");
        assert_eq!(swap(&mut held, Some(&one), |_| Ok(1), none), Ok(()));
        let refused = swap(
            &mut held,
            Some(&two),
            |_| Err(ShortcutError::Conflict),
            none,
        );
        assert_eq!(refused, Err(ShortcutError::Conflict));
        assert_eq!(held, Some((one.clone(), 1)));
        let again = swap(&mut held, Some(&one), |_| panic!("held already"), none);
        assert_eq!(again, Ok(()));
        let mut gone = None;
        assert_eq!(
            swap(&mut held, Some(&two), |_| Ok(2), |id| gone = Some(id)),
            Ok(())
        );
        assert_eq!((gone, held.clone()), (Some(1), Some((two, 2))));
        assert_eq!(
            swap(&mut held, None, |_| Ok(3), |id| gone = Some(id)),
            Ok(())
        );
        assert_eq!((gone, held), (Some(2), None));
    }
}
