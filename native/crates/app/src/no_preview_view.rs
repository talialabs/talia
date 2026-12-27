//! What a tab says of a file that nothing here shows, and what can be done with it
//! (`AttachmentFilePreview.tsx`).

use rune::{El, col, row, text};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::small_menu::Act;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};

/// Of a file of the host: it is saved, or opened there by another program. The other programs of
/// "Open in" stand in the head.
pub(crate) fn of_file(look: &Look, app: &App, main: &Main, path: &str) -> El {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let mut buttons = Vec::new();
    if app.downloads.is_some() {
        let of = path.to_owned();
        buttons.push(download(look, name).on_press(move |app: &mut App| {
            let folder = app.downloads.clone();
            if let (Some(folder), Some(main)) = (folder, app.main_mut()) {
                main.download_file(folder, &of);
            }
        }));
    }
    let whole = main.absolute(path);
    let ways = whole.map_or_else(Vec::new, |whole| main.opening_entries(&whole));
    for (words, act) in ways {
        let Act::OpenOutside {
            path,
            editor,
            reveal,
            failed,
        } = act
        else {
            continue;
        };
        let key = if reveal {
            "no-preview-reveal"
        } else {
            "no-preview-open"
        };
        let button = Button::new(words)
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .key(key)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_outside(&path, editor, reveal, failed.clone());
                }
            });
        buttons.push(button);
    }
    view(look, name, buttons)
}

/// The button that saves it, still without what it does.
pub(crate) fn download(look: &Look, name: &str) -> El {
    Button::new("Download")
        .variant(Variant::Outline)
        .size(Size::Xs)
        .build(look.paint())
        .key("no-preview-download")
        .label(format!("Download {name}"))
}

/// The words, with `buttons` under them.
pub(crate) fn view(look: &Look, name: &str, buttons: Vec<El>) -> El {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let hint = match ending.filter(|ending| !ending.is_empty()) {
        Some(ending) => format!("Save it to open in an app that supports {ending} files."),
        None => "Save it to open in an app that supports this format.".to_owned(),
    };
    let title = text("No preview for this file").font(SMALL);
    let buttons = (!buttons.is_empty()).then(|| {
        row()
            .key("no-preview-ways")
            .pt(8.0)
            .gap(8.0)
            .flex_wrap()
            .items_center()
            .justify_center()
            .children(buttons)
    });
    col()
        .key("no-preview")
        .grow(1.0)
        .center()
        .px(24.0)
        .gap(4.0)
        .child(title.color(look.text))
        .child(text(hint).font(TINY).color(look.muted).wrap())
        .children(buttons)
}
