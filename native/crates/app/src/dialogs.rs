//! The system's own dialogs for files, for every place of the app that asks for one.
//!
//! One that cannot be shown says so in words. Cancelled, it says nothing and nothing is called.

use std::path::PathBuf;
use std::rc::Rc;

use rune::{FileDialogOptions, FileDialogResult, Tx};

use crate::app::App;
use crate::app::notices::Notice;

/// Rune compiles without its feature `native-file-dialog` too, and then shows no dialog at all. This
/// name exists only with it.
const _: fn() -> rune::FileDialogs = rune::FileDialogs::native;

thread_local! {
    /// Each dialog that is open holds one more of it, until it is answered or dropped.
    static OPEN: Rc<()> = Rc::new(());
}

/// A dialog is open. On a Mac it hangs on the window, whose red button does nothing meanwhile.
pub(crate) fn any_open() -> bool {
    OPEN.with(|open| Rc::strong_count(open) > 1)
}

fn refused(app: &mut App, why: String) {
    if let Some(main) = app.main_mut() {
        main.notify(Notice::error("Unable to open the file dialog").text(why));
    }
}

fn answered(app: &mut App, chosen: FileDialogResult, take: impl FnOnce(&mut App, PathBuf)) {
    match chosen {
        Ok(Some(path)) => take(app, path),
        Ok(None) => {}
        Err(error) => refused(app, error.0),
    }
}

/// Asks for one file.
pub(crate) fn open_one(
    tx: &mut Tx,
    options: FileDialogOptions,
    take: impl FnOnce(&mut App, PathBuf) + 'static,
) {
    let open = OPEN.with(Rc::clone);
    tx.open_file(options, move |app: &mut App, chosen, _: &mut Tx| {
        drop(open);
        answered(app, chosen, take);
    });
}

/// Asks for one file or several.
pub(crate) fn open_several(
    tx: &mut Tx,
    options: FileDialogOptions,
    take: impl FnOnce(&mut App, Vec<PathBuf>) + 'static,
) {
    let open = OPEN.with(Rc::clone);
    tx.open_files(options, move |app: &mut App, chosen, _: &mut Tx| {
        drop(open);
        match chosen {
            Ok(Some(paths)) if !paths.is_empty() => take(app, paths),
            Ok(_) => {}
            Err(error) => refused(app, error.0),
        }
    });
}

/// Asks where a file is to be written.
pub(crate) fn save(
    tx: &mut Tx,
    options: FileDialogOptions,
    take: impl FnOnce(&mut App, PathBuf) + 'static,
) {
    let open = OPEN.with(Rc::clone);
    tx.save_file(options, move |app: &mut App, chosen, _: &mut Tx| {
        drop(open);
        answered(app, chosen, take);
    });
}
