//! Beside the message field: the language of the code block the caret is in, with its list to
//! choose from, and the pastes the field takes.

use std::borrow::Cow;

use rune::{Align, ClipboardContent, El, KeyEvent, Side, TextEdit, Tx, col, el, icon, row};
use talia_native_client::pasted_links::{PictureRole, in_code, picture_role, restore_links};
use talia_native_client::writing::{self, LANGUAGES, language_label};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::menu::Row;
use talia_native_parts::searched::{Choice, Fits, Search, Searched};

use crate::app::{App, Main, PaneId};
use crate::floats::searched;
use crate::look::Look;
use crate::{composer, file_icons, icons, keys, pane_view};

/// How wide the list is (`w-56`), and its button at most.
const WIDE: f32 = 224.0;

/// "Code language" over the field while the caret is in a code block. Its list goes into `layers`.
pub fn code(look: &Look, main: &Main, layers: &mut Vec<El>) -> Option<El> {
    let word = main.code_language()?;
    let name = language_label(&word).to_owned();
    let dark = look.kit.dark;
    // One that is not listed stands over the others.
    let listed = writing::language(&word);
    let current = listed.map_or(word.as_str(), |(id, _)| id);
    let unknown = listed.is_none().then_some((current, current));
    let choices = { unknown.into_iter().chain(LANGUAGES) }.map(|(id, name)| {
        let row = Row::choice(name, id == current).ticked();
        let row = match file_icons::of_code(id, dark) {
            Some((sign, color)) => row.before(icon(sign, 14.0).color(color)),
            None => row,
        };
        Choice::new(id, row).also(id)
    });
    let button = Button::new(name.clone())
        .variant(Variant::GhostMuted)
        .size(Size::Xs)
        .trailing(&icons::CHEVRON_DOWN);
    let button = match file_icons::of_code(current, dark) {
        Some((sign, color)) => button.icon(sign).icon_color(color),
        None => button,
    };
    let button = button.build(look.paint()).max_w(WIDE);
    let (pane, now) = (main.pane(), current.to_owned());
    let thread = main.thread_id().map(str::to_owned);
    let list = Searched::new(
        // Each pane has a button of its own, and the list hangs on that one.
        pane_view::way_back(main, "code-language"),
        "Code languages",
        choices.collect(),
        move |app: &mut App| {
            app.search_in(pane, |pane| pane.writing.languages_on(thread.as_deref()))
        },
    )
    .hint("Search languages")
    .none("No matching languages.")
    .fits(Fits {
        apart: true,
        ..Fits::default()
    })
    .means(|typed| writing::language(typed).map(|(id, _)| id))
    .owned(move |row| pane_view::own(pane, row))
    .wide(WIDE)
    .at(Side::Bottom, Align::Start)
    .back_to(|app, tx| {
        if let Some(main) = app.main() {
            composer::focus(main, tx);
        }
    })
    .on_take(move |app, id, _| {
        if let Some(main) = app.main_mut().filter(|_| id != now) {
            main.choose_language(id);
        }
    });
    let closed = Search::default();
    let search = main.languages().unwrap_or(&closed);
    let button = button.label(format!("Code language: {name}"));
    let button = searched(look, list, search, button, layers);
    let line = row().key("code-bar").child(button).child(el().grow(1.0));
    Some(col().key("code-line").px(8.0).pt(6.0).child(line))
}

/// The clipboard with its words, when they lie on it as formatted text only, as some Mac apps put
/// them there (RTF, which Rune gives as HTML). None when it has plain words, or a picture or files,
/// which go before.
pub(crate) fn words_of(content: &ClipboardContent) -> Option<ClipboardContent> {
    let bare = content.text().is_empty() && content.image().is_none() && content.files().is_empty();
    let html = content.html().filter(|_| bare)?;
    let words = TextEdit::from_html(html).text.replace('\u{a0}', " ");
    let words = words.trim_end_matches('\n');
    (!words.is_empty()).then(|| ClipboardContent::new(words).with_html(html))
}

/// A paste into the field. True when it was taken here.
pub fn pasted(app: &mut App, content: &ClipboardContent, _: &mut Tx) -> bool {
    let formatted = words_of(content);
    let content = formatted.as_ref().unwrap_or(content);
    // Also one picked from the menu, which no key stands for: `mod+z` is the field's again.
    app.release_undo_keys();
    let now = app.time();
    let Some(main) = app.main_mut() else {
        return false;
    };
    let thread = main.thread_id().map(str::to_owned);
    if let Some(thread) = thread
        && (files_of(main, content, &thread) || picture_of(main, content, &thread))
    {
        return true;
    }
    // A quote's hidden comment from another program is shown, not folded into a chip.
    if let Some(words) = crate::app::quotes::foreign(content.text()) {
        main.paste_linked(&words);
        main.typed(now);
        return true;
    }
    let linked = with_links(content, &main.draft);
    let taken = match linked {
        Some(text) => {
            main.paste_linked(&text);
            true
        }
        // The field would find no words on the clipboard.
        None if formatted.is_some() => {
            main.paste_linked(content.text());
            true
        }
        None => main.paste_text(content.text(), true),
    };
    if taken {
        main.typed(now);
    }
    taken
}

/// Attaches the files that were copied in a file manager to the message of `thread`, in their order,
/// as dropped ones are. Their names, which it puts beside them as text, are not pasted.
pub(crate) fn files_of(main: &mut Main, content: &ClipboardContent, thread: &str) -> bool {
    // A queued message's words take no attachments.
    let queued = main.thread_id() == Some(thread) && main.editing_queued().is_some();
    if content.files().is_empty() || queued {
        return false;
    }
    main.attach_files_to(thread, content.files());
    true
}

/// Attaches the picture that was copied with the words, or that they only name, to the message of
/// `thread`. True when the words are not to be pasted.
pub(crate) fn picture_of(main: &mut Main, content: &ClipboardContent, thread: &str) -> bool {
    let Some(image) = content.image() else {
        return false;
    };
    let role = picture_role(content.text(), content.html());
    if role == PictureRole::Left {
        return false;
    }
    // Brought down where it is too large, as a picture pasted alone is, and said where that
    // cannot be done.
    let taken = main.take_picture(thread, "pasted.png", image.png().to_vec(), None);
    taken && role == PictureRole::Instead
}

/// The clipboard's text with the addresses of its links written in, as the web app pastes it into
/// words. None when there are none to write, or the caret stands in code.
pub(crate) fn with_links(content: &ClipboardContent, field: &TextEdit) -> Option<String> {
    let html = content.html()?;
    let plain = writing::plain(content.text());
    let Cow::Owned(linked) = restore_links(&plain, html) else {
        return None;
    };
    (!in_code(&field.text, field.range().0)).then_some(linked)
}

fn pastes_plain(event: &KeyEvent) -> bool {
    event.mods.cmd && event.mods.shift && keys::letter(event) == Some('v')
}

/// Ctrl or ⌘ with Shift and V in the field of a side chat.
pub(crate) fn side_key(app: &mut App, thread: &str, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(pane) = { app.main() }
        .filter(|_| pastes_plain(event))
        .map(Main::pane)
    else {
        return false;
    };
    let thread = thread.to_owned();
    tx.read_clipboard(move |app: &mut App, content, _| {
        pane_view::act_in(app, pane, |app| {
            let Some(main) = app.main_mut() else {
                return;
            };
            let formatted = words_of(content);
            main.paste_side_plain(&thread, formatted.as_ref().unwrap_or(content).text());
            // A chip that was chosen is gone, and what it stood for goes with it.
            main.follow_chips(&thread);
            composer::follow_lists(app, Some(&thread));
        });
    });
    true
}

/// ⌘V for the field of a side chat that had not the keyboard: as in it.
pub(crate) fn paste_in_side(
    app: &mut App,
    pane: PaneId,
    thread: String,
    event: &KeyEvent,
    tx: &mut Tx,
) {
    let files = app.main().map(|main| main.side_files(&thread));
    if files.is_some_and(|files| composer::paste(app, event, &files)) {
        return;
    }
    let plain = event.mods.shift;
    tx.read_clipboard(move |app: &mut App, content, _| {
        pane_view::act_in(app, pane, |app| {
            if !plain && crate::forks_view::side_pasted(app, content, &thread) {
                return;
            }
            let Some(main) = app.main_mut() else {
                return;
            };
            let formatted = words_of(content);
            main.paste_side_plain(&thread, formatted.as_ref().unwrap_or(content).text());
            main.follow_chips(&thread);
            composer::follow_lists(app, Some(&thread));
        });
    });
}

/// The key of the message field that is about its text: Ctrl or ⌘ with Shift and V pastes as plain
/// text, where a long text stays in the message.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !pastes_plain(event) {
        return false;
    }
    let Some(main) = app.main() else {
        return false;
    };
    let (pane, thread) = (main.pane(), main.thread_id().map(str::to_owned));
    tx.read_clipboard(move |app: &mut App, content, _| {
        let now = app.time();
        let Some(main) = app.main_with_mut(pane) else {
            return;
        };
        main.in_pane(pane, |main| {
            // The clipboard was asked for in this thread.
            if main.thread_id() == thread.as_deref() {
                let formatted = words_of(content);
                main.paste_plain(formatted.as_ref().unwrap_or(content).text());
                if let Some(thread) = &thread {
                    main.follow_chips(thread);
                }
                main.typed(now);
            }
        });
    });
    true
}
