//! The question "Add to another machine" (`AddProjectToMachineDialog`).

use rune::{Color, El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};
use talia_native_client::second_machine::{FILE_MAX_BYTES, FILES_MAX_COUNT, Ignored, Protocol};
use talia_native_parts::checkbox::Checkbox;

use crate::app::second_machine::Form;
use crate::app::{App, Main, Screen};
use crate::handoff_view::said;
use crate::look::{Look, SMALL, TINY, TITLE};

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
        ButtonVariant::Contrast
    } else {
        ButtonVariant::Neutral
    };
    Button::new(words)
        .variant(variant)
        .on_press(move |app: &mut App| press(app))
        .build(&look.kit)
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
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match &mut main.handoff.add {
                Some(form) => &mut form.path,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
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
        .label(&one.path)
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
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App| act(app, Main::toggle_all_copied))
        .build(&look.kit)
        .key("add-files-all");
    let list = col()
        .key("add-file-list")
        .max_h(180.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .radius(8.0)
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
    let button = Button::new(&words)
        .variant(ButtonVariant::Submit)
        .disabled(form.files.is_none());
    let target = form.target.clone();
    let go = button
        .on_press(move |app: &mut App| app.start_adding(&target, count))
        .build(&look.kit)
        .key(format!("add-go:{}:{count}", form.target));
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App| act(app, Main::close_add_question))
        .build(&look.kit)
        .key("add-cancel");
    let what = match count {
        0 => format!("git clone {}", form.repository),
        1 => format!("git clone {} + 1 file", form.repository),
        many => format!("git clone {} + {many} files", form.repository),
    };
    let card = col()
        .key("add-dialog")
        .role("dialog")
        .label("Add to another machine")
        .w(520.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| act(app, Main::close_add_question))
        .child(
            col()
                .key("add-head")
                .gap(4.0)
                .child(text("Add to another machine").font(TITLE).color(look.title))
                .child(said(
                    format!(
                        "Clone {} and bring the local files git does not track.",
                        form.repository
                    ),
                    look.muted,
                )),
        )
        .child(machines(look, form))
        .child(address(look, form))
        .child(folder(look, form))
        .child(files(look, form))
        .child(said(what, look.faint))
        .children(form.error.as_ref().map(|why| {
            col()
                .key("add-error")
                .role("alert")
                .label(why.clone())
                .child(said(why.clone(), look.failed))
        }))
        .child(
            row()
                .key("add-buttons")
                .gap(8.0)
                .child(el().grow(1.0))
                .child(cancel)
                .child(go),
        );
    col()
        .key("add-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .px(24.0)
        .pt(48.0)
        .fill(Color::BLACK.alpha(0.2))
        .hit()
        .child(card)
}
