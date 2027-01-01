//! Above the message field: a send that waits for its files (`ComposerHeldSendBanner.tsx`) and the
//! prompts that were put aside (`ComposerStashMenu.tsx`, `ComposerStashBadge.tsx`).

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::time::{Millis, age};
use talia_native_client::unsent::Unsent;
use talia_native_client::ways::snippet;
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::Question;
use talia_native_parts::keys::Keys;

use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::{composer, icons, keys};

/// "Sending message", while the files go up.
pub fn held(look: &Look, main: &Main) -> Option<El> {
    if !main.sending_is_held() {
        return None;
    }
    let cancel = text("Cancel")
        .key("cancel-send")
        .role("button")
        .focusable(true)
        .font(TINY_MEDIUM)
        .color(look.muted)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.cancel_held_send();
            }
        });
    Some(
        row()
            .key("held-send")
            .role("status")
            .px(14.0)
            .pt(10.0)
            .gap(10.0)
            .items_center()
            .child(text("Sending message").font(TINY_MEDIUM).color(look.text))
            .child(
                text("Edit or press Esc to cancel")
                    .font(TINY)
                    .color(look.muted)
                    .truncate()
                    .grow(1.0),
            )
            .child(cancel),
    )
}

/// "Stash 3", which opens the list.
pub fn badge(look: &Look, main: &Main) -> Option<El> {
    let count = main.stashed().len();
    (count > 0).then(|| {
        text(format!("Stash {count}"))
            .key("stash-badge")
            .role("button")
            .label(format!("Stashed prompts: {count}. Open stash."))
            .focusable(true)
            .font(TINY_MEDIUM)
            .color(look.muted)
            // The field keeps the keyboard, which the keys of the list need.
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.toggle_stash_menu();
                    composer::focus(main, tx);
                }
            })
    })
}

/// The key that writes the suggested prompt the field shows.
pub fn suggestion(look: &Look, main: &Main) -> Option<El> {
    main.prompt_suggestion().map(|_| {
        el().key("use-suggestion")
            .role("button")
            .label("Use suggested prompt")
            .focusable(true)
            .h(32.0)
            .px(8.0)
            .radius(10.0)
            .center()
            // The button says what it does.
            .child(Keys::new(["⇥ Tab"]).build(look.paint()).a11y_hidden())
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.accept_suggestion();
                    composer::focus(main, tx);
                }
            })
    })
}

/// The list of what was put aside, the newest first.
pub fn menu(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let at = main.stash_menu()?;
    let stashed = main.stashed();
    let count = stashed.len();
    let prompts = if count == 1 { "prompt" } else { "prompts" };
    let head = row()
        .key("stash-head")
        .px(8.0)
        .h(24.0)
        .items_center()
        .child(text("Stash").font(TINY_MEDIUM).color(look.text).grow(1.0))
        .child(
            text(format!("{count} {prompts}"))
                .font(TINY)
                .color(look.muted),
        );
    let none = (count == 0).then(|| {
        // As the web app writes the shortcut of its `stash` (`formatShortcutLabel`).
        let stash = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        text(format!(
            "Nothing stashed yet. Press {stash} with a prompt in the composer to stash it."
        ))
        .key("stash-none")
        .px(8.0)
        .py(4.0)
        .font(TINY)
        .color(look.muted)
        .wrap()
    });
    let rows = stashed.iter().enumerate();
    let rows = rows.map(|(index, one)| entry(look, one, index == at, now));
    let list = col()
        .key("stash-list")
        .role("list")
        .label("Stashed prompts")
        .max_h(220.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .gap(1.0)
        .children(rows);
    Some(
        col()
            .key("stash-menu")
            .px(6.0)
            .pt(8.0)
            .gap(2.0)
            .child(head)
            .children(none)
            .child(list),
    )
}

fn entry(look: &Look, one: &Unsent, marked: bool, now: Millis) -> El {
    let written = &one.written;
    let (pictures, files) = (written.pictures.len(), written.files.len());
    let words = snippet(&written.text, pictures, files);
    // Beside words, how much goes along.
    let along = (!written.text.trim().is_empty() && pictures + files > 0)
        .then(|| snippet("", pictures, files));
    let restored = one.thread.clone();
    let deleted = one.thread.clone();
    let restore = text(words.clone())
        .key("restore-stashed")
        .role("button")
        .label(format!("Restore stashed prompt: {words}"))
        .focusable(true)
        .font(TINY)
        .color(look.text)
        .truncate()
        .grow(1.0)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.unstash(&restored);
                composer::focus(main, tx);
            }
        });
    let delete = el()
        .key("delete-stashed")
        .role("button")
        .label("Delete stashed prompt")
        .help("Delete stashed prompt")
        .focusable(true)
        .size(20.0, 20.0)
        .center()
        .child(icon(&icons::CLOSE, 11.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_delete_stashed(Some(&deleted));
            }
        });
    let line = row()
        .key(one.thread.clone())
        .role("listitem")
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .child(restore)
        .children(along.map(|along| text(along).key("along").font(TINY).color(look.muted)))
        .children(
            one.stashed
                .map(|then| text(age(then, now)).key("age").font(TINY).color(look.muted)),
        )
        .child(delete);
    if marked { line.fill(look.hover) } else { line }
}

/// Asks before a prompt that was put aside goes. The keys of its list need the message field, which
/// has the keyboard again after either answer.
pub fn question(look: &Look, main: &Main, now: Millis) -> Option<El> {
    let one = main.stashed_deleting()?;
    let (id, written) = (one.thread.clone(), &one.written);
    let (pictures, files) = (written.pictures.len(), written.files.len());
    // What is attached goes too, and is named as on its row, without the brackets.
    let attached = (pictures + files > 0).then(|| snippet("", pictures, files));
    let attached = attached.map(|said| said.trim_matches(['(', ')']).to_owned());
    let mut said = match (written.text.trim().is_empty(), attached) {
        (true, Some(attached)) => attached,
        (true, None) => snippet("", 0, 0),
        (false, Some(attached)) => format!("“{}” with {attached}", snippet(&written.text, 0, 0)),
        (false, None) => format!("“{}”", snippet(&written.text, 0, 0)),
    };
    if let Some(then) = one.stashed {
        said.push_str(&match age(then, now).as_str() {
            "now" => ", stashed just now".to_owned(),
            ago => format!(", stashed {ago} ago"),
        });
    }
    let keep = |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.ask_delete_stashed(None);
            composer::focus(main, tx);
        }
    };
    let delete = keys::act("stash-delete-yes", "Delete prompt", move |app, tx| {
        if let Some(main) = app.main_mut() {
            main.delete_stashed(&id);
            composer::focus(main, tx);
        }
    });
    let no = ("stash-delete-no", "Cancel");
    let title = "Delete this stashed prompt?";
    Some(
        Question::new(
            "stash-delete-over",
            "stash-delete-question",
            title,
            keep,
            no,
        )
        .words(format!("{said}.\nYou can't undo this."))
        .act(delete.variant(Variant::DestructiveOutline))
        .build(look.paint()),
    )
}

/// The keys of the open list, and Escape for a send that waits.
pub fn key(main: &mut Main, event: &KeyEvent) -> bool {
    let command = event.mods.cmd;
    if let Some(at) = main.stash_menu() {
        let marked = main.stashed().get(at).map(|one| one.thread.clone());
        match (&event.key, marked) {
            (Key::Escape, _) => main.close_stash_menu(),
            (Key::Up, _) => main.move_in_stash(true),
            (Key::Down, _) => main.move_in_stash(false),
            (Key::Enter, Some(id)) if !command && !event.mods.shift => main.unstash(&id),
            (Key::Backspace, Some(id)) if command => main.ask_delete_stashed(Some(&id)),
            _ => return false,
        }
        return true;
    }
    if event.key == Key::Escape && main.sending_is_held() {
        main.cancel_held_send();
        return true;
    }
    let mods = event.mods;
    let plain = !(mods.cmd || mods.alt || mods.ctrl || mods.shift);
    match event.key {
        Key::Tab | Key::Right if plain => main.accept_suggestion(),
        Key::Escape => main.dismiss_suggestion(),
        _ => false,
    }
}
