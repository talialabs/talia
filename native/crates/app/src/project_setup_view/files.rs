//! The dialog that takes a picture as a project's icon: the web app's
//! `ProjectFaviconPickerDialog`.

use rune::{El, FileDialogOptions, GrowthSpec, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{ButtonVariant, TextInput};
use talia_native_client::project_setup::IMAGE_EXTENSIONS;

use crate::app::{App, Main};
use crate::broadcast_view;
use crate::dialogs;
use crate::file_icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::pane_view::own_machine;
use crate::sign_in_view::{button, over_window};

const WIDTH: f32 = 520.0;
/// What Return takes, and at most as many rows are drawn.
const SHOWN: usize = 200;
const ROW: f32 = 40.0;

/// The name the web app has for this system's file manager.
const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(target_os = "windows") {
    "File Explorer"
} else {
    "Files"
};

fn query_lens(app: &mut App) -> &mut rune::TextEdit {
    app.field(|main| main.icon_files_mut().map(|files| &mut files.query))
}

/// The rows are built later than the rest, when the server on the window is the app's again and not
/// the one whose project it is.
pub(crate) fn dialog(look: &Look, app: &App, main: &Main, window: (f32, f32)) -> Option<El> {
    let server = app.shown_server();
    let files = main.icon_files()?;
    let (named, listed) = (server.to_owned(), server.to_owned());
    let search = TextInput::new(&files.query)
        .label("Search image files")
        .placeholder("Search image files…")
        .width(None)
        .height(32.0)
        .text_style(SMALL)
        .on_edit(query_lens)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.search_icon_files();
            }
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pick_first_icon_file();
            }
        })
        .build(&look.kit)
        .key("icon-files-search");
    let written = files.query.text.trim();
    let answered = files
        .found
        .as_ref()
        .is_some_and(|(query, _)| query == written);
    let found: &[String] = files.found.as_ref().map_or(&[], |(_, found)| found);
    let words = match (&files.problem, answered, found.is_empty()) {
        (Some(problem), _, _) => Some(problem.clone()),
        (None, false, _) if written.is_empty() => Some("Indexing project files…".to_owned()),
        (None, false, _) => Some("Searching project files…".to_owned()),
        (None, true, true) if written.is_empty() => Some("No image files found.".to_owned()),
        (None, true, true) => Some("No matching image files.".to_owned()),
        (None, true, false) => None,
    };
    let dark = look.kit.dark;
    let rows = col()
        .key("icon-files-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            found.len().min(SHOWN),
            ROW,
            move |app: &App, index| {
                let files = app.server_screen(&named).and_then(Main::icon_files);
                let path = files.and_then(|files| files.path(index));
                format!("icon-file-{}", path.unwrap_or_default()).into()
            },
            broadcast_view::rows(move |app: &App, index| match app.server_screen(&listed) {
                Some(main) => own_machine(&listed, file_row(app.look(dark), main, index)),
                None => el(),
            }),
        )
        .on_visible_rows(|app: &mut App, seen| {
            if let Some(main) = app.main_mut() {
                main.show_icon_files(seen);
            }
            false
        });
    let height = (window.1 - 280.0).clamp(160.0, 320.0);
    let external = main.icon_folder_here().map(|folder| {
        let project = files.project.clone();
        el().key("icon-files-external")
            .role("button")
            .focusable(true)
            .label(format!("Open in {FILE_MANAGER}"))
            .h(28.0)
            .px(10.0)
            .radius(7.0)
            .center()
            .hover_fill(look.hover)
            .child(
                text(format!("Open in {FILE_MANAGER}"))
                    .font(SMALL)
                    .color(look.muted),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let server = app.shown_server().to_owned();
                let extensions = IMAGE_EXTENSIONS.iter().map(|one| (*one).to_owned());
                let options = FileDialogOptions {
                    directory: Some(folder.clone()),
                    filters: vec![("Images".to_owned(), extensions.collect())],
                    ..FileDialogOptions::default()
                };
                let project = project.clone();
                dialogs::open_one(tx, options, move |app, path| {
                    let Some(main) = app.server_mut(&server) else {
                        return;
                    };
                    // Not if the dialog was left while the system's was open.
                    if main
                        .icon_files()
                        .is_some_and(|files| files.project == project)
                    {
                        main.pick_icon_file_here(&path);
                    }
                });
            })
    });
    // Such a picture is on one machine's disk.
    let copies = app.named_with(main, &files.project);
    let several = copies.iter().any(|one| one.server != server);
    let outside = { copies.first() }.filter(|_| several && external.is_some());
    let outside = outside.map(|own| {
        text(format!(
            "A picture from outside the project’s folder is used on {} only.",
            own.machine
        ))
        .key("icon-files-outside")
        .font(TINY)
        .color(look.muted)
        .wrap()
    });
    let content = col()
        .gap(12.0)
        .child(text("Choose project icon").font(TITLE).color(look.text))
        .child(col().key("icon-files-field").child(search))
        .child(
            col()
                .key("icon-files-list")
                .h(height)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(words.map(|words| {
                    text(words)
                        .font(SMALL)
                        .color(look.muted)
                        .wrap()
                        .key("icon-files-words")
                }))
                .child(rows),
        )
        .children(outside)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .children(external)
                .child(el().grow(1.0))
                .child(button(
                    look,
                    "icon-files-close",
                    "Close",
                    ButtonVariant::Neutral,
                    false,
                    Main::close_icon_files,
                )),
        );
    Some(over_window(
        look,
        "Choose project icon file",
        WIDTH,
        Main::close_icon_files,
        content,
    ))
}

/// One picture that was found, small, with its name and where it is.
fn file_row(look: &Look, main: &Main, index: usize) -> El {
    let Some((files, path)) = main
        .icon_files()
        .and_then(|files| Some((files, files.path(index)?)))
    else {
        return el().h(ROW);
    };
    let written = files.query.text.trim();
    let found = files.found.as_ref();
    let answered = found.is_some_and(|(query, _)| query == written);
    let picture = match files.thumbnail(path) {
        Some(pixels) => el().size(32.0, 32.0).radius(3.0).pixels(pixels),
        None => el()
            .size(32.0, 32.0)
            .center()
            .children(file_icons::of_path(path, look.kit.dark)),
    };
    let name = path.rsplit('/').next().unwrap_or(path).to_owned();
    let chosen = path.to_owned();
    row()
        .key(format!("icon-file-{path}"))
        .role("button")
        .focusable(true)
        .label(path.to_owned())
        .disabled(!answered)
        .h(ROW)
        .px(8.0)
        .gap(9.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(picture)
        .child(text(name).font(SMALL_MEDIUM).color(look.text))
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(path.to_owned())
                    .font(TINY)
                    .color(look.faint)
                    .truncate(),
            ),
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_icon_file(&chosen);
            }
        })
}
