//! Beside the message field: the language of the code block the caret is in, with its list to
//! choose from, and the pastes the field takes.

use std::borrow::Cow;

use rune::{
    ClipboardContent, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::TextInput;
use talia_native_client::pasted_links::{PictureRole, in_code, picture_role, restore_links};
use talia_native_client::writing::{self, language_label};

use crate::app::writing::Language;
use crate::app::{App, Main};
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::{composer, icons, keys, pane_view};

const SEARCH: &str = "code-language-search";

fn row_key(id: &str) -> String {
    format!("language:{id}")
}

/// "Code language" over the field while the caret is in a code block, and its list.
pub fn code(look: &Look, main: &Main) -> Option<El> {
    let word = main.code_language()?;
    let name = language_label(&word).to_owned();
    let open = main.languages();
    let button = row()
        .key("code-language")
        .role("button")
        .focusable(true)
        .label(format!("Code language: {name}"))
        .expanded(open.is_some())
        .h(24.0)
        .px(8.0)
        .gap(4.0)
        .radius(7.0)
        .items_center()
        .child(text(name).font(TINY_MEDIUM).color(look.muted))
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted))
        .on_press(|app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            if main.languages().is_some() {
                main.close_languages();
                composer::focus(main, tx);
            } else {
                if let Some(current) = main.open_languages() {
                    tx.scroll_into_view(row_key(&current));
                }
                pane_view::focus(main, tx, SEARCH);
            }
        });
    let list = open.map(|open| {
        let pane = main.pane();
        let search = TextInput::new(&open.search)
            .label("Search languages")
            .placeholder("Search languages")
            .width(None)
            .height(28.0)
            .text_style(SMALL)
            .leading_icon(&icons::SEARCH)
            .leading_icon_size(14.0)
            .on_edit(move |app: &mut App| app.text_in(pane, |pane| pane.writing.search_text()))
            .on_input_selection(|app: &mut App, _| {
                if let Some(main) = app.main_mut() {
                    main.searched_languages();
                }
            })
            .build(&look.kit)
            .key(SEARCH)
            .on_key_preview(search_key)
            .radius(7.0);
        let rows = main.language_rows();
        let none = rows.is_empty().then(|| {
            text("No matching languages.")
                .key("language-none")
                .px(8.0)
                .py(6.0)
                .font(TINY)
                .color(look.muted)
        });
        let rows = col()
            .key("languages")
            .role("menu")
            .label("Code languages")
            .max_h(196.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(rows.into_iter().map(|one| language(look, one)));
        col()
            .key("language-list")
            .closes_when_left(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_languages();
                }
            })
            .on_escape(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.close_languages();
                    composer::focus(main, tx);
                }
            })
            // A press on a row leaves the caret in the search field.
            .preserve_focus_on_press(true)
            .gap(4.0)
            .child(search)
            .children(none)
            .child(rows)
    });
    Some(
        col()
            .key("code-line")
            .px(8.0)
            .pt(6.0)
            .gap(4.0)
            .child(row().key("code-bar").child(button).child(el().grow(1.0)))
            .children(list),
    )
}

fn language(look: &Look, one: Language) -> El {
    let id = one.id;
    let line = row()
        .key(row_key(&id))
        .role("menuitemradio")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(one.name.as_str())
        .checked(one.current)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .child(text(one.name).font(TINY_MEDIUM).color(look.text).grow(1.0))
        .children(
            one.current
                .then(|| icon(&icons::CHECK, 14.0).color(look.text)),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.choose_language(&id);
                composer::focus(main, tx);
            }
        });
    if one.marked {
        line.fill(look.hover)
    } else {
        line
    }
}

/// Up, Down, Return and Escape in the list's search field.
fn search_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Up | Key::Down => {
            if let Some(id) = main.move_in_languages(event.key == Key::Up) {
                tx.scroll_into_view(row_key(&id));
            }
        }
        Key::Enter => {
            let marked = main.language_rows().into_iter().find(|row| row.marked);
            if let Some(marked) = marked {
                main.choose_language(&marked.id);
                composer::focus(main, tx);
            }
        }
        Key::Escape => {
            main.close_languages();
            composer::focus(main, tx);
        }
        _ => return false,
    }
    true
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

/// The keys of the message field that are about its text: Escape closes the list of languages, and
/// Ctrl or ⌘ with Shift and V pastes as plain text, where a long text stays in the message.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape
        && let Some(main) = app.main_mut().filter(|main| main.languages().is_some())
    {
        main.close_languages();
        return true;
    }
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
