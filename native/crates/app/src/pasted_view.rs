//! What the message field shows of keys that wait beside it (the web app's `PastedSecretChips`),
//! the choice between files and a secret, and "Add a secret".

use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, icon, row, text};
use rune_kit::{Button as KitButton, ButtonVariant, ControlSize, Menu, MenuItem, TextInput};
use talia_native_client::pasted::{AS_IS, NameProblem, PRIVACY};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::pasted::{self, Place};
use crate::app::{App, Main, PaneId};
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::{composer, icons, pane_view};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// The keys that wait at a field.
pub fn view(look: &Look, main: &Main, place: &Place) -> Option<El> {
    let keys = main.keys_at(place);
    if keys.is_empty() {
        return None;
    }
    let busy = main.is_saving_at(place);
    let chips = keys.iter().map(|(key, duplicate)| {
        let id = key.id;
        let open = main.pasted.open == Some(id);
        let sign = if *duplicate {
            &icons::WARNING
        } else {
            &icons::KEY
        };
        let chip = row()
            .key(format!("key-{id}"))
            .role("button")
            .focusable(true)
            .label(key.name.clone())
            .expanded(open)
            .radius(8.0)
            .px(8.0)
            .py(3.0)
            .fill(look.code)
            .hover_fill(look.hover)
            .items_center()
            .gap(5.0)
            .child(icon(sign, 12.0).color(look.waiting))
            .child(
                text(key.name.clone())
                    .font(TINY)
                    .color(look.text)
                    .truncate()
                    .max_w(220.0),
            )
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted));
        let chip = if busy {
            chip.disabled(true)
        } else {
            chip.on_press(move |app: &mut App| act(app, |main| main.toggle_key(id)))
        };
        // What gives the keyboard back to it has to name it in its pane.
        let back = pane_view::way_back(main, &format!("key-{id}"));
        row().key(back).child(chip)
    });
    let chips: Vec<El> = chips.collect();
    let card = keys
        .iter()
        .find(|(key, _)| main.pasted.open == Some(key.id))
        .map(|(key, duplicate)| card(look, main, key, *duplicate, busy));
    let duplicates = keys.iter().any(|(_, duplicate)| *duplicate);
    let words = match keys.len() {
        1 => "Secure key".to_owned(),
        count => format!("Secure all ({count})"),
    };
    let secured = place.clone();
    let secure = small(words, ButtonVariant::Neutral)
        .on_press(move |app: &mut App| act(app, |main| main.secure_keys_at(&secured)))
        .build(&look.kit)
        .key("secure")
        .disabled(duplicates || busy || !main.can_store_keys());
    Some(
        col()
            .key("pasted-keys")
            .px(12.0)
            .pb(8.0)
            .gap(8.0)
            .items_start()
            .child(row().key("chips").flex_wrap().gap(6.0).children(chips))
            .children(card)
            .child(secure),
    )
}

fn small(words: impl Into<String>, variant: ButtonVariant) -> KitButton {
    KitButton::new(words.into())
        .variant(variant)
        .control_size(ControlSize::Small)
}

/// What the web app shows in a chip's popover.
fn card(look: &Look, main: &Main, key: &pasted::Key, duplicate: bool, busy: bool) -> El {
    let id = key.id;
    let shell = col()
        .key(format!("card-{id}"))
        .role("group")
        .label(key.name.clone())
        .w(360.0)
        .max_w_full()
        .padding(10.0)
        .gap(8.0)
        .radius(10.0)
        .border(1.0, look.line)
        .fill(look.raised)
        // As the popover of the web app: Escape closes it and does nothing else.
        .on_escape(|app: &mut App, _: &mut Tx| act(app, Main::hide_keys))
        .focus_return(pane_view::way_back(main, &format!("key-{id}")));
    if key.confirming {
        let cancel = small("Cancel", ButtonVariant::Ghost)
            .on_press(move |app: &mut App| act(app, |main| main.confirm_plain_key(id, false)))
            .build(&look.kit)
            .key("cancel");
        let paste = small("Paste as is", ButtonVariant::Danger)
            .on_press(crate::keys::meant_for(move |main| main.paste_plain_key(id)))
            .build(&look.kit)
            .key("paste")
            .disabled(busy);
        return shell
            .child(
                text(AS_IS)
                    .key("warning")
                    .font(TINY)
                    .color(look.text)
                    .wrap(),
            )
            .child(
                row()
                    .key("answer")
                    .gap(4.0)
                    .justify_end()
                    .child(cancel)
                    .child(paste),
            );
    }
    let name = TextInput::new(&key.rename)
        .label("Key name")
        .width(None)
        .text_style(SMALL.mono())
        .disabled(busy)
        .on_edit(move |app: &mut App| name_field(app, id))
        .on_submit(move |app: &mut App, _: &mut Tx| act(app, |main| main.rename_key(id)))
        .build(&look.kit)
        .key("name")
        .grow(1.0);
    let rename = (key.rename.text != key.name).then(|| {
        small("Rename", ButtonVariant::Neutral)
            .on_press(move |app: &mut App| act(app, |main| main.rename_key(id)))
            .build(&look.kit)
            .key("rename")
            .disabled(busy || main.new_key_name(id).is_none())
    });
    let shown = key.shown;
    let value = if shown {
        key.value().to_owned()
    } else {
        key.mask()
    };
    let sign = if shown { &icons::EYE_OFF } else { &icons::EYE };
    let show = KitButton::new(format!("Show {}", key.name))
        .label_with(move |_, ink| icon(sign, 14.0).color(ink))
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .pressed(shown)
        .on_press(move |app: &mut App| act(app, |main| main.reveal_key(id)))
        .build(&look.kit)
        .key("show");
    let replace = duplicate.then(|| {
        let button = small("Replace existing", ButtonVariant::Warning)
            .on_press(move |app: &mut App| act(app, |main| main.replace_key(id)))
            .build(&look.kit)
            .key("replace")
            .disabled(busy);
        row()
            .key("duplicate")
            .gap(8.0)
            .items_center()
            .justify_between()
            .child(text("Duplicate key name").font(TINY).color(look.waiting))
            .child(button)
    });
    let remove = small("Remove", ButtonVariant::Ghost)
        .on_press(crate::keys::meant_for(move |main| main.remove_key(id)))
        .build(&look.kit)
        .key("remove")
        .disabled(busy);
    let plain = small("Paste as is", ButtonVariant::Neutral)
        .on_press(move |app: &mut App| act(app, |main| main.confirm_plain_key(id, true)))
        .build(&look.kit)
        .key("plain")
        .disabled(busy);
    shell
        .child(
            row()
                .key("rename-row")
                .gap(4.0)
                .items_center()
                .child(name)
                .children(rename),
        )
        .child(
            row()
                .key("value-row")
                .gap(8.0)
                .items_center()
                .justify_between()
                .child(
                    text(value)
                        .key("value")
                        .font(TINY.mono())
                        .color(look.text)
                        .wrap()
                        .min_w(0.0),
                )
                .child(show),
        )
        .children(replace)
        .child(
            // A key held before the server had said that it saves none.
            text(if main.can_store_keys() {
                PRIVACY
            } else {
                "This server cannot save pasted keys. Remove it, or paste it as is."
            })
            .key("privacy")
            .font(TINY)
            .color(look.muted)
            .wrap(),
        )
        .child(
            row()
                .key("actions")
                .justify_between()
                .child(remove)
                .child(plain),
        )
}

fn name_field(app: &mut App, id: u64) -> &mut TextEdit {
    let main = match &mut app.screen {
        crate::app::Screen::Main(main) => Some(main),
        crate::app::Screen::Pairing(_) => None,
    };
    match main.and_then(|main| main.key_name_field(id)) {
        Some(edit) => edit,
        None => &mut app.nowhere,
    }
}

fn menu_id(pane: PaneId) -> String {
    format!("attach-{pane:?}")
}

/// The button that attaches, where a secret can be added as well as files.
pub fn attach(look: &Look, main: &Main, button: El) -> El {
    let pane = main.pane();
    let trigger = button
        .label("Attach files or a secret")
        .help("Attach files or a secret")
        .expanded(main.pasted.attach_menu == Some(pane));
    Menu::new(menu_id(pane))
        .trigger(trigger)
        .open(main.pasted.attach_menu == Some(pane))
        .on_toggle(move |app: &mut App| {
            act(app, |main| {
                let open = main.pasted.attach_menu == Some(pane);
                main.pasted.attach_menu = (!open).then_some(pane);
            });
        })
        .build_trigger(&look.kit)
}

/// The open menu of the attach button, over everything else.
pub fn layers(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(pane) = main.pasted.attach_menu else {
        return;
    };
    let can = main.with_pane(pane, |main| {
        main.can_store_keys() && main.thread_id().is_some()
    });
    if can != Some(true) {
        return;
    }
    let files = MenuItem::new("Files…")
        .key("attach-files")
        .icon(&icons::FILE)
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            act(app, |main| main.pasted.attach_menu = None);
            if let Some(entered) = app.enter_pane(pane) {
                composer::pick_files(app, tx);
                app.leave_pane(entered);
            }
        });
    let secret = MenuItem::new("Secret…")
        .key("attach-secret")
        .icon(&icons::KEY)
        .on_select(move |app: &mut App| {
            act(app, |main| {
                main.in_pane(pane, |main| main.open_add_secret(None));
            });
        });
    Menu::new(menu_id(pane))
        .label("Attach files or a secret")
        .open(true)
        .on_close(|app: &mut App| act(app, |main| main.pasted.attach_menu = None))
        .item(files)
        .item(secret)
        .build_overlay(&app.look(dark).kit, layer);
}

/// "Add a secret".
pub fn dialog(app: &App, main: &Main, dark: bool) -> Option<El> {
    let dialog = main.add_secret_dialog()?;
    let look = app.look(dark);
    let value = TextInput::new(&dialog.value)
        .label("Value")
        .placeholder("Paste the secret")
        .secure()
        .width(None)
        .height(34.0)
        .text_style(SMALL.mono())
        .on_edit(value_field)
        .on_change(|app: &mut App, _: &mut Tx| act(app, Main::secret_value_changed))
        .build(&look.kit)
        .key("secret-value")
        .autofocus()
        .on_key_preview(enter);
    let name = TextInput::new(&dialog.name)
        .label("Name")
        .placeholder("API_KEY")
        .width(None)
        .height(34.0)
        .text_style(SMALL.mono())
        .on_edit(dialog_name_field)
        .build(&look.kit)
        .key("secret-name")
        .on_key_preview(enter);
    let problem = dialog.problem().map(|problem| {
        let color = match problem {
            NameProblem::Taken => look.waiting,
            NameProblem::Invalid => look.muted,
        };
        text(problem.words())
            .key("problem")
            .font(TINY)
            .color(color)
            .wrap()
    });
    let cancel = Button::new("Cancel")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::close_add_secret))
        .key("secret-cancel");
    let add = Button::new("Add to message")
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(!dialog.can_add())
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::add_secret))
        .key("secret-add");
    let labelled = |key: &str, words: &str, field: El| {
        col()
            .key(key.to_owned())
            .gap(6.0)
            .child(text(words.to_owned()).font(TINY).color(look.text))
            .child(field)
    };
    let card = col()
        .key("add-secret")
        .role("dialog")
        .label("Add a secret")
        .w(440.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| act(app, Main::close_add_secret))
        .child(
            col()
                .key("secret-head")
                .gap(4.0)
                .child(text("Add a secret").font(TITLE).color(look.text))
                .child(text(PRIVACY).font(TINY).color(look.muted).wrap()),
        )
        .child(labelled("secret-value-row", "Value", value))
        .child(labelled("secret-name-row", "Name", name).children(problem))
        .child(
            row()
                .key("secret-buttons")
                .gap(8.0)
                .justify_end()
                .child(cancel)
                .child(add),
        );
    Some(
        col()
            .key("add-secret-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(24.0)
            .pt(96.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(card),
    )
}

fn enter(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if event.key != Key::Enter {
        return false;
    }
    act(app, Main::add_secret);
    true
}

fn value_field(app: &mut App) -> &mut TextEdit {
    dialog_field(app, |dialog| &mut dialog.value)
}

fn dialog_name_field(app: &mut App) -> &mut TextEdit {
    dialog_field(app, |dialog| &mut dialog.name)
}

fn dialog_field(
    app: &mut App,
    field: impl FnOnce(&mut pasted::Dialog) -> &mut TextEdit,
) -> &mut TextEdit {
    let dialog = match &mut app.screen {
        crate::app::Screen::Main(main) => main.pasted.dialog.as_mut(),
        crate::app::Screen::Pairing(_) => None,
    };
    match dialog {
        Some(dialog) => field(dialog),
        None => &mut app.nowhere,
    }
}
