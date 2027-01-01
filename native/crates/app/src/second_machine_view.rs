//! The question "Add to another machine" (`AddProjectToMachineDialog`).

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::TextInput;
use talia_native_client::second_machine::{FILE_MAX_BYTES, FILES_MAX_COUNT, Ignored, Protocol};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;
use talia_native_parts::dialog::Dialog;
use talia_native_parts::values;

use crate::app::second_machine::Form;
use crate::app::{App, Main};
use crate::handoff_view::said;
use crate::keys::meant;
use crate::look::{Look, TINY};
use crate::starts_view::foot;

/// `max-w-xl`.
const WIDE: f32 = 576.0;

fn act(app: &mut App, act: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{} MB", bytes.div_ceil(1_048_576)),
    }
}

/// One of a few, side by side.
fn pick(look: &Look, key: String, words: &str, on: bool, press: impl Fn(&mut App) + 'static) -> El {
    let variant = if on {
        Variant::Default
    } else {
        Variant::Secondary
    };
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App| press(app))
        .key(key)
        .checked(on)
}

fn part(look: &Look, key: &str, name: String, body: El) -> El {
    col()
        .key(key.to_owned())
        .gap(4.0)
        .child(text(name).font(TINY).color(look.muted))
        .child(body)
}

fn machines(look: &Look, form: &Form) -> El {
    let choices = form.targets.iter().map(|(id, label)| {
        let key = format!("add-target:{id}");
        let on = *id == form.target;
        let id = id.clone();
        pick(look, key, label, on, move |app: &mut App| {
            app.pick_add_target(&id);
        })
    });
    let body = row().gap(6.0).flex_wrap().children(choices);
    part(look, "add-targets", "On".to_owned(), body)
}

fn address(look: &Look, form: &Form) -> El {
    let both = form.offers(Protocol::Ssh) && form.offers(Protocol::Https);
    let choices = both.then(|| {
        let one = |protocol, name: &str| {
            let key = format!("add-protocol:{name}");
            let on = form.protocol == Some(protocol);
            pick(look, key, name, on, move |app: &mut App| {
                act(app, |main| main.pick_protocol(protocol));
            })
        };
        row()
            .key("add-protocols")
            .gap(6.0)
            .child(one(Protocol::Ssh, "SSH"))
            .child(one(Protocol::Https, "HTTPS"))
    });
    let body = col()
        .gap(6.0)
        .children(choices)
        .child(said(form.remote(), look.text));
    part(look, "add-address", "Clone over".to_owned(), body)
}

fn folder(look: &Look, form: &Form) -> El {
    let field = TextInput::new(&form.path)
        .label("Folder")
        .width(None)
        .on_edit(|app: &mut App| {
            app.field(|main| main.handoff.add.as_mut().map(|form| &mut form.path))
        })
        .on_change(|app: &mut App, _: &mut Tx| act(app, Main::folder_typed))
        .build(&look.kit)
        .key("add-folder");
    let name = format!("Folder on {}", form.label());
    part(look, "add-into", name, field)
}

fn file(look: &Look, form: &Form, one: &Ignored) -> El {
    let on = form.selected.contains(&one.path);
    let large = one.byte_length > FILE_MAX_BYTES;
    let about = if large {
        "Over 1 MB".to_owned()
    } else {
        size(one.byte_length)
    };
    let off = large || !on && form.selected.len() >= FILES_MAX_COUNT;
    let path = one.path.clone();
    let check = Checkbox::new(on)
        // It is written beside it, in the letters of a path.
        .label(&one.path)
        .hide_label()
        .aria_disabled(off)
        .on_toggle(move |app: &mut App| {
            if !off {
                act(app, |main| main.toggle_copied(&path));
            }
        })
        .build(look.paint())
        .key(format!("add-file:{}", one.path));
    let ink = if large { look.faint } else { look.text };
    row()
        .key(format!("add-file-row:{}", one.path))
        .px(8.0)
        .py(3.0)
        .gap(8.0)
        .items_center()
        .child(check)
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(one.path.clone())
                    .font(TINY.mono())
                    .color(ink)
                    .truncate(),
            ),
        )
        .child(text(about).font(TINY).color(look.muted))
}

fn files(look: &Look, form: &Form) -> El {
    let name = "Copy ignored files".to_owned();
    let listing = match &form.files {
        None => return part(look, "add-files", name, said("Listing…", look.muted)),
        Some(Err(why)) => {
            let why = col()
                .role("alert")
                .label(why.clone())
                .child(said(why.clone(), look.failed));
            return part(look, "add-files", name, why);
        }
        Some(Ok(listing)) => listing,
    };
    if listing.files.is_empty() {
        let none = said("No ignored files to copy.", look.muted);
        return part(look, "add-files", name, none);
    }
    let small = { listing.files.iter() }.filter(|one| one.byte_length <= FILE_MAX_BYTES);
    let all = small.clone().all(|one| form.selected.contains(&one.path));
    let toggle = Button::new(if all { "None" } else { "All" })
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::toggle_all_copied))
        .key("add-files-all");
    let list = col()
        .key("add-file-list")
        .max_h(180.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .radius(values::CONTROL)
        .fill(look.code)
        .children(listing.files.iter().map(|one| file(look, form, one)));
    let mut about = "Files are copied after the clone finishes. Folders git ignores whole, like \
                     node_modules, are left out."
        .to_owned();
    if listing.truncated {
        about = format!(
            "Only the first {} files are shown. {about}",
            listing.files.len()
        );
    }
    let (ticked, of) = (form.selected.len(), listing.files.len());
    let ticked = format!("{ticked} of {of} ticked");
    let body = col()
        .gap(6.0)
        .child(
            row()
                .gap(8.0)
                .child(toggle)
                .child(el().grow(1.0))
                .child(said(ticked, look.muted)),
        )
        .child(list)
        .child(said(about, look.muted));
    part(look, "add-files", name, body)
}

pub fn dialog(app: &App, form: &Form, dark: bool) -> El {
    let look = app.look(dark);
    let count = form.selected.len();
    let mut words = format!("Clone to {}", form.label());
    if form.then.is_some() {
        words = format!("Clone to {} and move", form.label());
    }
    let target = form.target.clone();
    let go = foot(
        look,
        &format!("add-go:{target}:{count}"),
        &words,
        Variant::Default,
        form.files.is_none(),
        // Not with the second press of a double click on "Add project and move".
        meant(move |app: &mut App, _: &mut Tx| app.start_adding(&target, count)),
    );
    let cancel = foot(
        look,
        "add-cancel",
        "Cancel",
        Variant::Secondary,
        false,
        |app: &mut App, _: &mut Tx| act(app, Main::close_add_question),
    );
    let what = match count {
        0 => format!("git clone {}", form.repository),
        1 => format!("git clone {} + 1 file", form.repository),
        many => format!("git clone {} + {many} files", form.repository),
    };
    // A press beside it does nothing: a folder that was typed and the ticks would be lost.
    Dialog::new(
        "add-backdrop",
        "add-dialog",
        "Add to another machine",
        |app: &mut App| act(app, Main::close_add_question),
    )
    .wide(WIDE)
    .words(format!(
        "Clone {} and bring the local files git does not track.",
        form.repository
    ))
    .body([
        machines(look, form),
        address(look, form),
        folder(look, form),
        files(look, form),
        said(what, look.faint),
    ])
    .error(form.error.clone())
    .foot([cancel, go])
    .build(look.paint())
}
