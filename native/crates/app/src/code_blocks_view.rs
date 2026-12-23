//! What a code block and a table offer, as in the web app's `MarkdownCodeBlock.tsx` and
//! `MarkdownTable.tsx`: the head of a block with its language or file, the wrap switch and the copy
//! button, and the menu of the forms a table is copied in.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;

use rune::{ClipboardContent, El, Tx, WakeKey, col, el, icon, row, text};
use rune_kit::markdown::CodeFrame;
use rune_kit::{Markdown, Menu, MenuItem, Placement};
use talia_native_client::code_blocks::table::{self, Format};
use talia_native_client::code_blocks::{self, Fence};

use crate::app::code_blocks::State;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, TINY};
use crate::rows::copy_button;

/// Wakes the window when a "Copied" is over.
const COPIED: WakeKey = WakeKey::new(32);

/// The forms a table is copied in, in the web app's order and words.
const FORMS: [(&str, Format); 4] = [
    ("Copy as Markdown", Format::Markdown),
    ("Copy as CSV", Format::Csv),
    ("Copy as HTML", Format::Html),
    ("Copy for chat apps", Format::Chat),
];

/// The button under the table written in `source`, keyed `table`, which opens its menu.
pub fn table_button(look: &Look, table: &str, source: &str, state: &State) -> El {
    let copied = state.copied(table);
    let label = if copied { "Copied" } else { "Copy table" };
    let open = state.table_menu().is_some_and(|(of, _)| of == table);
    let (key, source) = (table.to_owned(), source.to_owned());
    let button = el()
        .key("copy-table")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .expanded(open)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_table_menu(&key, &source);
            }
        })
        .child(icon(if copied { &icons::CHECK } else { &icons::COPY }, 12.0).color(look.muted));
    Menu::new(table)
        .trigger(button)
        .open(open)
        .build_trigger(&look.kit)
}

/// The open menu of a table, over everything else.
pub fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((table, source)) = main.code_blocks.table_menu() else {
        return;
    };
    let mut menu = Menu::new(table)
        .label("Copy table")
        .open(true)
        .placement(Placement::BottomEnd)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_table_menu();
            }
        });
    for (words, form) in FORMS {
        let (table, source) = (table.to_owned(), source.to_owned());
        menu = menu.item(
            MenuItem::new(words).on_select_tx(move |app: &mut App, tx: &mut Tx| {
                let copied = table::copy(&source, form);
                match copied.html {
                    Some(html) => {
                        tx.copy_rich(ClipboardContent::new(copied.text).with_html(html));
                    }
                    None => tx.copy(copied.text),
                }
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.close_table_menu();
                    tx.wake_at_unix_key(COPIED, main.table_copied(&table, now));
                }
            }),
        );
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}

/// Gives the code blocks of the Markdown text `words`, keyed `doc`, their heads and their wrapping.
pub fn frames(markdown: Markdown, look: &Look, doc: &str, words: &str, state: &State) -> Markdown {
    let unwrapped = state.unwrapped(doc);
    let fences: Rc<[Fence]> = if words.contains("```") || words.contains("~~~") {
        code_blocks::fences(words).into()
    } else {
        [].into()
    };
    let mut key = DefaultHasher::new();
    look.kit.dark.hash(&mut key);
    for fence in fences.iter() {
        (&fence.language, &fence.meta).hash(&mut key);
    }
    let head = head(look, doc, fences);
    let wraps = unwrapped.clone();
    markdown
        // The web app's code blocks wrap their lines until their switch says otherwise. Only then
        // may lines run past the text's width, and a table of the same text with them.
        .wrap_code(true)
        .scroll_wide(!unwrapped.is_empty())
        .code_wrap(move |block, _| !wraps.contains(&block))
        .code_wrap_key(unwrapped)
        .code_frame(head)
        .code_frame_key(key.finish())
}

/// What the fence of `code` said, if there is one: the first of the same code and language.
fn fence_of<'a>(fences: &'a [Fence], code: &CodeFrame<'_>) -> Option<&'a Fence> {
    let language = code.language.unwrap_or_default();
    let source = code.source.trim_end();
    { fences.iter() }.find(|fence| {
        let first = fence.language.split(',').next().unwrap_or_default();
        first == language && fence.code.trim_end() == source
    })
}

fn head(
    look: &Look,
    doc: &str,
    fences: Rc<[Fence]>,
) -> impl Fn(El, &CodeFrame<'_>) -> El + 'static {
    let (edge, fill, line) = (look.edge, look.code_head, look.line);
    let (ink, strong, hover) = (look.muted, look.text, look.hover);
    let doc: Rc<str> = doc.into();
    move |card, code| {
        let fence = fence_of(&fences, code);
        let title = fence.and_then(Fence::title);
        let language = match fence.map(|fence| fence.language.as_str()) {
            Some("") => None,
            said => said.or(code.language),
        };
        // A file name says more than the language; without either it is plain text.
        let name = title.or(language).unwrap_or("text");
        let label = text(name.to_owned())
            .key("language")
            .font(TINY.mono())
            .color(ink)
            .min_w(0.0)
            .truncate();
        let (wrapped, block, toggled) = (code.wrapped, code.index, doc.clone());
        let wrap_label = if wrapped {
            "Disable line wrap"
        } else {
            "Wrap lines"
        };
        let wrap = el()
            .key("wrap")
            .size(24.0, 24.0)
            .radius(8.0)
            .center()
            .role("button")
            .focusable(true)
            .label(wrap_label)
            .help(wrap_label)
            .checked(wrapped)
            .hover_fill(hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                // The block changes its height; the rows stay where they are.
                tx.release_stick_bottom(crate::thread::SCROLL);
                if let Some(main) = app.main_mut() {
                    main.toggle_code_wrap(&toggled, block);
                }
            })
            .child(icon(&icons::WRAP, 12.0).color(if wrapped { strong } else { ink }));
        let tools = row()
            .gap(2.0)
            .role("toolbar")
            .label("Code block actions")
            .child(wrap)
            .child(copy_button(
                ink,
                hover,
                "copy",
                "Copy code",
                code.source.strip_suffix('\n').unwrap_or(code.source),
            ));
        col()
            .key(format!("code-{}", code.index))
            .w_full()
            .min_w(0.0)
            .radius(10.0)
            .clip_rounded(10.0)
            .border(1.0, edge)
            .child(
                row()
                    .h(32.0)
                    .pl(14.0)
                    .pr(6.0)
                    .gap(8.0)
                    .items_center()
                    .justify_between()
                    .border_sides([0.0, 0.0, 1.0, 0.0], line)
                    .fill(fill)
                    .child(label)
                    .child(tools),
            )
            .child(card)
    }
}
