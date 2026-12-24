//! The system's own dialogs for files, for every place of the app that asks for one.
//!
//! One that cannot be shown says so in words. Cancelled, it says nothing and nothing is called.

use std::path::PathBuf;

use rune::{FileDialogOptions, FileDialogResult, Tx};

use crate::app::App;
use crate::app::notices::Notice;

/// Rune compiles without its feature `native-file-dialog` too, and then shows no dialog at all. This
/// name exists only with it.
const _: fn() -> rune::FileDialogs = rune::FileDialogs::native;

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
    tx.open_file(options, |app: &mut App, chosen, _: &mut Tx| {
        answered(app, chosen, take);
    });
}

/// Asks for one file or several.
pub(crate) fn open_several(
    tx: &mut Tx,
    options: FileDialogOptions,
    take: impl FnOnce(&mut App, Vec<PathBuf>) + 'static,
) {
    tx.open_files(options, |app: &mut App, chosen, _: &mut Tx| match chosen {
        Ok(Some(paths)) if !paths.is_empty() => take(app, paths),
        Ok(_) => {}
        Err(error) => refused(app, error.0),
    });
}

/// Asks where a file is to be written.
pub(crate) fn save(
    tx: &mut Tx,
    options: FileDialogOptions,
    take: impl FnOnce(&mut App, PathBuf) + 'static,
) {
    tx.save_file(options, |app: &mut App, chosen, _: &mut Tx| {
        answered(app, chosen, take);
    });
}
