//! What a code block and a table offer, as in the web app's `MarkdownCodeBlock.tsx` and
//! `MarkdownTable.tsx`: the head of a block with its language or file, the wrap switch and the copy
//! button, the diagram of a Mermaid block, and the menu of the forms a table is copied in.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;

use rune::{ClipboardContent, Color, El, Icon, Tx, WakeKey, col, el, icon, row, text};
use rune_kit::markdown::{CodeFrame, FenceContext};
use rune_kit::mermaid::{self, FenceState};
use rune_kit::{Markdown, Menu, MenuItem, Placement};
use talia_native_client::code_blocks::table::{self, Format};
use talia_native_client::code_blocks::{self, Fence};

use crate::app::code_blocks::State;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::rows::copy_button;

/// Wakes the window when a "Copied" is over.
const COPIED: WakeKey = WakeKey::new(34);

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

/// Gives the code blocks and diagrams of the Markdown text `words`, keyed `doc`, their heads and
/// their wrapping.
pub fn frames(markdown: Markdown, look: &Look, doc: &str, words: &str, state: &State) -> Markdown {
    let unwrapped = state.unwrapped(doc);
    let sources = state.sources(doc);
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
    let key = key.finish();
    let head = head(look, doc, fences.clone());
    let diagrams = { fences.iter() }.any(|fence| fence.language.eq_ignore_ascii_case("mermaid"));
    let wraps = unwrapped.clone();
    let markdown = markdown
        // The web app's code blocks wrap their lines until their switch says otherwise. Only then
        // may lines run past the text's width, and a table of the same text with them.
        .wrap_code(true)
        .scroll_wide(!unwrapped.is_empty())
        .code_wrap(move |block, _| !wraps.contains(&block))
        .code_wrap_key(&unwrapped)
        .code_frame(head)
        .code_frame_key(key);
    if !diagrams {
        return markdown;
    }
    // A renderer of its own keeps the kit from caching the text, so only a text with a diagram
    // has one. The kit's drawing would show a diagram it cannot draw as bare source.
    markdown.diagram_renderer(diagram(look, doc, fences, sources, unwrapped))
}

/// What the fence of the block with this language and code said, if there is one: the first of
/// the same.
fn fence_of<'a>(fences: &'a [Fence], language: &str, source: &str) -> Option<&'a Fence> {
    let source = source.trim_end();
    { fences.iter() }.find(|fence| {
        let first = fence.language.split(',').next().unwrap_or_default();
        first.eq_ignore_ascii_case(language) && fence.code.trim_end() == source
    })
}

/// The colours of a head and its buttons.
#[derive(Clone, Copy)]
struct Inks {
    edge: Color,
    fill: Color,
    line: Color,
    muted: Color,
    strong: Color,
    hover: Color,
}

impl Inks {
    fn of(look: &Look) -> Self {
        Self {
            edge: look.edge,
            fill: look.code_head,
            line: look.line,
            muted: look.muted,
            strong: look.text,
            hover: look.hover,
        }
    }

    /// A button of a head. What it does changes the block's height; the rows stay where they are.
    fn button(
        self,
        key: &str,
        label: &str,
        sign: &'static Icon,
        ink: Color,
        press: impl Fn(&mut Main) + 'static,
    ) -> El {
        el().key(key)
            .size(24.0, 24.0)
            .radius(8.0)
            .center()
            .role("button")
            .focusable(true)
            .label(label)
            .help(label)
            .hover_fill(self.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                tx.release_stick_bottom(crate::thread::SCROLL);
                if let Some(main) = app.main_mut() {
                    press(main);
                }
            })
            .child(icon(sign, 12.0).color(ink))
    }

    fn wrap(self, doc: &Rc<str>, block: usize, wrapped: bool) -> El {
        let label = if wrapped {
            "Disable line wrap"
        } else {
            "Wrap lines"
        };
        let ink = if wrapped { self.strong } else { self.muted };
        let doc = doc.clone();
        self.button("wrap", label, &icons::WRAP, ink, move |main| {
            main.toggle_code_wrap(&doc, block);
        })
        .checked(wrapped)
    }

    fn copy(self, source: &str) -> El {
        let source = source.strip_suffix('\n').unwrap_or(source);
        copy_button(self.muted, self.hover, "copy", "Copy code", source)
    }

    /// A block: its name and buttons over its body.
    fn block(self, index: usize, name: &str, tools: Vec<El>, body: El) -> El {
        let label = text(name.to_owned())
            .key("language")
            .font(TINY.mono())
            .color(self.muted)
            .min_w(0.0)
            .truncate();
        let tools = row()
            .gap(2.0)
            .role("toolbar")
            .label("Code block actions")
            .children(tools);
        col()
            .key(format!("code-{index}"))
            .w_full()
            .min_w(0.0)
            .radius(10.0)
            .clip_rounded(10.0)
            .border(1.0, self.edge)
            .child(
                row()
                    .h(32.0)
                    .pl(14.0)
                    .pr(6.0)
                    .gap(8.0)
                    .items_center()
                    .justify_between()
                    .border_sides([0.0, 0.0, 1.0, 0.0], self.line)
                    .fill(self.fill)
                    .child(label)
                    .child(tools),
            )
            .child(body)
    }
}

fn head(
    look: &Look,
    doc: &str,
    fences: Rc<[Fence]>,
) -> impl Fn(El, &CodeFrame<'_>) -> El + 'static {
    let inks = Inks::of(look);
    let doc: Rc<str> = doc.into();
    move |card, code| {
        let fence = fence_of(&fences, code.language.unwrap_or_default(), code.source);
        let title = fence.and_then(Fence::title);
        let language = match fence.map(|fence| fence.language.as_str()) {
            Some("") => None,
            said => said.or(code.language),
        };
        // A file name says more than the language; without either it is plain text.
        let name = title.or(language).unwrap_or("text");
        let tools = vec![
            inks.wrap(&doc, code.index, code.wrapped),
            inks.copy(code.source),
        ];
        inks.block(code.index, name, tools, card)
    }
}

/// A Mermaid block, as in the web app's `MarkdownMermaidCodeBlock.tsx`: its source while it
/// arrives or if it cannot be drawn, else the diagram with a button that shows the source.
fn diagram(
    look: &Look,
    doc: &str,
    fences: Rc<[Fence]>,
    sources: Vec<usize>,
    unwrapped: Vec<usize>,
) -> impl Fn(&str, &FenceContext<'_>) -> Option<El> + 'static {
    let inks = Inks::of(look);
    let doc: Rc<str> = doc.into();
    let (font, ink) = (SMALL.mono().lh(18.0), look.text);
    move |source, fence| {
        let index = fence.index;
        let state = FenceState::new(fence.streaming, false);
        let drawn = (!fence.open)
            .then(|| mermaid::diagram(source, fence.style, state, None))
            .flatten();
        let written = sources.contains(&index);
        let toggle = drawn.is_some().then(|| {
            let (label, sign) = if written {
                ("Show diagram", &icons::WORKFLOW)
            } else {
                ("Show code", &icons::CODE)
            };
            let doc = doc.clone();
            inks.button("view", label, sign, inks.muted, move |main| {
                main.toggle_diagram_source(&doc, index);
            })
        });
        let block = match drawn {
            Some(card) if !written => {
                let tools = toggle.into_iter().chain([inks.copy(source)]);
                // A head without a fill, as tall as a code block's, so that nothing jumps.
                let tools = row().gap(2.0).children(tools);
                // Built as the head with the source is, so that "Show code" moves no button.
                let head = row()
                    .h(32.0)
                    .pr(6.0)
                    .items_center()
                    .justify_end()
                    .child(el())
                    .child(tools);
                col()
                    .key(format!("code-{index}"))
                    .w_full()
                    .min_w(0.0)
                    .child(head)
                    .child(card)
            }
            _ => {
                let wrapped = !unwrapped.contains(&index);
                let words = text(source.trim_end_matches('\n').to_owned())
                    .key("source")
                    .font(font)
                    .color(ink)
                    .selectable(true);
                let body = if wrapped {
                    col().child(words.wrap_anywhere())
                } else {
                    col().w_full().scroll_x().child(words)
                };
                let name = fence_of(&fences, "mermaid", source).and_then(Fence::title);
                let tools = [inks.wrap(&doc, index, wrapped)]
                    .into_iter()
                    .chain(toggle)
                    .chain([inks.copy(source)])
                    .collect();
                inks.block(
                    index,
                    name.unwrap_or("mermaid"),
                    tools,
                    body.px(14.0).py(12.5),
                )
            }
        };
        // The kit keys what it is given as its own card.
        Some(col().w_full().min_w(0.0).child(block))
    }
}
