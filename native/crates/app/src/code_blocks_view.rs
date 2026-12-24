//! What a code block and a table offer, as in the web app's `MarkdownCodeBlock.tsx` and
//! `MarkdownTable.tsx`: the head of a block with its language or file, the wrap switch, "Run in
//! terminal" and the copy button, the blocks of a diff and of a Mermaid diagram, the diagram shown
//! large, and the menu of the forms a table is copied in.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;

use rune::{
    ClipboardContent, ClipboardImage, Color, Cursor, El, Icon, TextStyle, Tx, WakeKey, col, el,
    icon, row, text,
};
use rune_kit::markdown::{CodeFrame, DiffFrame, FenceContext};
use rune_kit::mermaid::{self, FenceState};
use rune_kit::{Markdown, Menu, MenuItem, Placement};
use talia_native_client::code_blocks::table::{self, Format};
use talia_native_client::code_blocks::{self, Fence};

use crate::app::code_blocks::State;
use crate::app::{App, Main};
use crate::look::{Look, TINY};
use crate::rows::{self, copy_button};
use crate::{file_icons, icons};

/// Wakes the window when a "Copied" is over.
const COPIED: WakeKey = WakeKey::new(34);

/// The forms a table is copied in as words, in the web app's order.
const FORMS: [(&str, Format); 4] = [
    ("Copy as Markdown", Format::Markdown),
    ("Copy as CSV", Format::Csv),
    ("Copy as HTML", Format::Html),
    ("Copy for chat apps", Format::Chat),
];

/// The element a table is drawn in to take its picture.
const PICTURE: &str = "table-picture";

/// Keys the wrap switch of the diff blocks apart from the other blocks, which the kit counts on
/// their own.
const DIFFS: usize = 1 << 20;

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

/// The table being copied as a picture, drawn where the window does not show it.
pub fn picture(look: &Look, main: &Main) -> Option<El> {
    let source = main.code_blocks.picture()?;
    Some(
        el().key(PICTURE)
            .absolute(-20_000.0, 0.0)
            .padding(16.0)
            .fill(look.panel)
            .child(
                look.typeset(Markdown::new(source), source)
                    .style(look.markdown.clone())
                    .build(&look.kit),
            ),
    )
}

/// Marks the button of `table`, or of an error, as copied for a moment.
pub(crate) fn say_copied(app: &mut App, server: &str, table: &str, tx: &mut Tx) {
    let now = app.time();
    if let Some(main) = app.server_mut(server) {
        main.close_table_menu();
        let until = main.table_copied(table, now);
        tx.wake_at_unix_key(COPIED, until);
    }
}

/// Takes the picture of the drawn table to the clipboard.
fn copy_picture(server: String, table: String, tx: &mut Tx) {
    tx.capture_subtree(PICTURE, move |app: &mut App, taken, tx| {
        let picture = taken.and_then(|pixels| {
            let (width, height, rgba) = pixels.to_rgba().ok_or("no pixels")?;
            let png =
                rune::encode_png_rgba8(width, height, &rgba).map_err(|error| error.to_string())?;
            ClipboardImage::from_png(png).ok_or_else(|| "too large".to_owned())
        });
        if let Some(main) = app.server_mut(&server) {
            main.set_table_picture(None);
        }
        match picture {
            Ok(picture) => {
                tx.copy_rich(ClipboardContent::new(String::new()).with_image(picture));
                say_copied(app, &server, &table, tx);
            }
            Err(error) => {
                if let Some(main) = app.server_mut(&server) {
                    main.say(
                        None,
                        format!("The table cannot be copied as a picture: {error}"),
                    );
                }
            }
        }
    });
}

/// The open menu of a table and the diagram shown large, over everything else.
pub fn layers(app: &App, main: &Main, dark: bool, window: (f32, f32), layer: &mut Vec<El>) {
    if let Some(source) = main.code_blocks.large() {
        layer.extend(large(app.look(dark), source, window));
    }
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
                    Some(html) => tx.copy_rich(ClipboardContent::new(copied.text).with_html(html)),
                    None => tx.copy(copied.text),
                }
                let server = app.shown_server().to_owned();
                say_copied(app, &server, &table, tx);
            }),
        );
    }
    let (table_of, source_of) = (table.to_owned(), source.to_owned());
    menu = menu.item(MenuItem::new("Copy as PNG").on_select_tx(
        move |app: &mut App, tx: &mut Tx| {
            let server = app.shown_server().to_owned();
            if let Some(main) = app.main_mut() {
                main.close_table_menu();
                main.set_table_picture(Some(source_of.clone()));
                copy_picture(server, table_of.clone(), tx);
            }
        },
    ));
    menu.build_overlay(&app.look(dark).kit, layer);
}

/// A diagram as large as the window lets it be.
fn large(look: &Look, source: &str, (wide, high): (f32, f32)) -> Option<El> {
    let room = [(wide - 96.0).max(1.0), (high - 96.0).max(1.0)];
    let drawing = mermaid::drawing(source, &look.markdown, room[0])?;
    let [width, height] = drawing.size;
    let scale = (room[0] / width).min(room[1] / height).min(2.5);
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.set_large_diagram(None);
        }
    };
    let framed = el()
        .key("frame")
        .size(width * scale + 32.0, height * scale + 32.0)
        .center()
        .radius(12.0)
        .fill(look.panel)
        .child(
            el().size(width, height)
                .min_w(width)
                .min_h(height)
                .scale(scale)
                .child(drawing.el),
        );
    let shut = el()
        .absolute(12.0, 36.0)
        .key("close-diagram")
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Close preview")
        .on_press(close)
        .child(icon(&icons::CLOSE, 16.0).color(Color::WHITE));
    Some(
        el().key("large-diagram")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .fill(Color::BLACK.alpha(0.8))
            .role("dialog")
            .label("Mermaid diagram")
            .modal(true, close)
            .on_press(close)
            .child(framed)
            .child(shut),
    )
}

/// Whether the blocks of one text wrap: the setting, and the switches that were pressed.
#[derive(Clone, Hash)]
struct Wraps {
    default: bool,
    switched: Vec<(usize, bool)>,
}

impl Wraps {
    fn of(&self, block: usize) -> bool {
        let switched = self.switched.iter().find(|(of, _)| *of == block);
        switched.map_or(self.default, |(_, wraps)| *wraps)
    }

    /// Whether some block may run past the text's width.
    fn runs_on(&self) -> bool {
        !self.default || self.switched.iter().any(|(_, wraps)| !wraps)
    }
}

/// Gives the code, diff and diagram blocks of the Markdown text `words`, keyed `doc`, their heads
/// and their wrapping. None of them is offered to be run: the words may be of another machine, of
/// the user or of a file.
pub fn frames(
    markdown: Markdown,
    look: &Look,
    doc: &str,
    words: &str,
    streaming: bool,
    state: &State,
) -> Markdown {
    framed(markdown, look, doc, words, streaming, state, false)
}

/// [`frames`] of an answer of the open thread, whose shell lines "Run in terminal" runs.
pub fn answer_frames(
    markdown: Markdown,
    look: &Look,
    doc: &str,
    words: &str,
    streaming: bool,
    state: &State,
) -> Markdown {
    framed(markdown, look, doc, words, streaming, state, true)
}

fn framed(
    markdown: Markdown,
    look: &Look,
    doc: &str,
    words: &str,
    streaming: bool,
    state: &State,
    runs: bool,
) -> Markdown {
    let wraps = Wraps {
        default: state.wraps_by_default(),
        switched: state.switched(doc),
    };
    let fences: Rc<[Fence]> = if words.contains("```") || words.contains("~~~") {
        code_blocks::fences(words).into()
    } else {
        [].into()
    };
    let mut key = DefaultHasher::new();
    (
        look.kit.dark,
        look.stamp,
        streaming,
        look.code_font.size.to_bits(),
    )
        .hash(&mut key);
    for fence in fences.iter() {
        (&fence.language, &fence.meta).hash(&mut key);
    }
    let key = key.finish();
    let said = |names: &[&str]| {
        fences.iter().any(|fence| {
            let first = fence.language.split(',').next().unwrap_or_default();
            names.iter().any(|name| first.eq_ignore_ascii_case(name))
        })
    };
    let blocks = Blocks {
        inks: Inks::of(look),
        code_font: look.code_font,
        dark: look.kit.dark,
        added: look.done,
        removed: look.failed,
        doc: doc.into(),
        fences: fences.clone(),
        wraps: wraps.clone(),
        runs,
    };
    let code_wraps = wraps.clone();
    let head = blocks.clone();
    let mut markdown = markdown
        // The web app's code blocks wrap their lines until their switch or the setting says
        // otherwise. Only then may lines run past the text's width, and a table of the same text
        // with them.
        .wrap_code(true)
        .scroll_wide(wraps.runs_on())
        .code_wrap(move |block, _| code_wraps.of(block))
        .code_wrap_key(&wraps)
        .code_frame(move |card, code| head.code(card, code, streaming))
        .code_frame_key((key, &wraps));
    // Either of these keeps the kit from caching the text, so only a text that has such a block
    // gets it.
    if said(&["diff", "patch"]) {
        let diff = blocks.clone();
        markdown = markdown.diff_frame(move |_, frame| diff.diff(frame));
    }
    if said(&["mermaid"]) {
        // The kit's own drawing would show a diagram it cannot draw as bare source.
        let sources = state.sources(doc);
        markdown =
            markdown.diagram_renderer(move |source, fence| blocks.diagram(source, fence, &sources));
    }
    markdown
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
                rows::hold(app, tx);
                if let Some(main) = app.main_mut() {
                    press(main);
                }
            })
            .child(icon(sign, 12.0).color(ink))
    }

    fn copy(self, source: &str) -> El {
        let source = source.strip_suffix('\n').unwrap_or(source);
        copy_button(self.muted, self.hover, "copy", "Copy code", source)
    }
}

/// What the blocks of one text are drawn from.
#[derive(Clone)]
struct Blocks {
    inks: Inks,
    code_font: TextStyle,
    dark: bool,
    added: Color,
    removed: Color,
    doc: Rc<str>,
    fences: Rc<[Fence]>,
    wraps: Wraps,
    /// Shell lines can be run here.
    runs: bool,
}

impl Blocks {
    /// What the fence of the block with this language and code said, if there is one: the first
    /// of the same.
    fn fence(&self, language: &str, source: &str) -> Option<&Fence> {
        let source = source.trim_end();
        { self.fences.iter() }.find(|fence| {
            let first = fence.language.split(',').next().unwrap_or_default();
            first.eq_ignore_ascii_case(language) && fence.code.trim_end() == source
        })
    }

    fn wrap_switch(&self, block: usize) -> El {
        let wrapped = self.wraps.of(block);
        let label = if wrapped {
            "Disable line wrap"
        } else {
            "Wrap lines"
        };
        let ink = if wrapped {
            self.inks.strong
        } else {
            self.inks.muted
        };
        let doc = self.doc.clone();
        self.inks
            .button("wrap", label, &icons::WRAP, ink, move |main| {
                main.toggle_code_wrap(&doc, block);
            })
            .checked(wrapped)
    }

    /// What a head says of its block: the file it names, else the language's icon, else the
    /// language.
    fn name(&self, title: Option<&str>, language: &str) -> El {
        let words = |words: &str| {
            text(words.to_owned())
                .font(TINY.mono())
                .color(self.inks.muted)
                .min_w(0.0)
                .truncate()
        };
        let named = row().key("language").gap(6.0).items_center().min_w(0.0);
        let dark = self.dark;
        if let Some(title) = title {
            let sign = file_icons::of_path(title, dark);
            return named
                .label(title)
                .children(sign)
                .child(words(title).key("words"));
        }
        match file_icons::of_language(language, dark) {
            Some(sign) => named
                .role("img")
                .label(format!("Language: {language}"))
                .help(language)
                .child(sign),
            None => named.label(language).child(words(language)),
        }
    }

    /// A block: its name and buttons over its body.
    fn block(&self, index: usize, name: El, tools: Vec<El>, body: El) -> El {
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
            .border(1.0, self.inks.edge)
            .child(
                row()
                    .h(32.0)
                    .pl(14.0)
                    .pr(6.0)
                    .gap(8.0)
                    .items_center()
                    .justify_between()
                    .border_sides([0.0, 0.0, 1.0, 0.0], self.inks.line)
                    .fill(self.inks.fill)
                    .child(name)
                    .child(tools),
            )
            .child(body)
    }

    fn code(&self, card: El, code: &CodeFrame<'_>, streaming: bool) -> El {
        let fence = self.fence(code.language.unwrap_or_default(), code.source);
        let title = fence.and_then(Fence::title);
        let language = match fence.map(|fence| fence.language.as_str()) {
            Some("") => None,
            said => said.or(code.language),
        };
        let language = language.unwrap_or("text");
        // Only a block that is all there can be run; its last line then ends like the others.
        let run = (self.runs && !streaming && !code.open)
            .then(|| format!("{}\n", code.source.trim_end_matches('\n')))
            .and_then(|code| code_blocks::runnable(language, &code).map(str::to_owned));
        let run = run.map(|command| {
            let sign = &icons::PLAY;
            self.inks.button(
                "run",
                "Run in terminal",
                sign,
                self.inks.muted,
                move |main| {
                    main.run_in_terminal(&command);
                },
            )
        });
        let tools = [self.wrap_switch(code.index)]
            .into_iter()
            .chain(run)
            .chain([self.inks.copy(code.source)])
            .collect();
        self.block(code.index, self.name(title, language), tools, card)
    }

    /// The lines of a diff or of a diagram's source, wrapped or running on.
    fn lines(&self, source: &str, wrapped: bool, color: impl Fn(&str) -> Color) -> El {
        let font = self.code_font;
        let lines = source.trim_end_matches('\n').split('\n').map(|line| {
            let shown = if line.is_empty() { " " } else { line };
            let words = text(shown.to_owned())
                .font(font)
                .color(color(line))
                .selectable(true);
            if wrapped {
                words.wrap_anywhere()
            } else {
                words
            }
        });
        let body = if wrapped {
            col().children(lines)
        } else {
            col()
                .w_full()
                .scroll_x()
                .child(col().items_start().children(lines))
        };
        body.key("source").px(14.0).py(12.5)
    }

    fn diff(&self, diff: &DiffFrame<'_>) -> El {
        let index = DIFFS + diff.index;
        let language = |fence: &&Fence| {
            let first = fence.language.split(',').next().unwrap_or_default();
            first.eq_ignore_ascii_case("diff") || first.eq_ignore_ascii_case("patch")
        };
        // The kit counts the diffs on their own, so this one is found by its place.
        let fence = self.fences.iter().filter(language).nth(diff.index);
        let body = self.lines(diff.source, self.wraps.of(index), |line| {
            let header = ["@@", "diff ", "index ", "--- ", "+++ "];
            if header.iter().any(|start| line.starts_with(start)) {
                self.inks.muted
            } else if line.starts_with('+') {
                self.added
            } else if line.starts_with('-') {
                self.removed
            } else {
                self.inks.strong
            }
        });
        let name = self.name(
            fence.and_then(Fence::title),
            fence.map_or("diff", |fence| fence.language.as_str()),
        );
        let tools = vec![self.wrap_switch(index), self.inks.copy(diff.source)];
        self.block(index, name, tools, body)
    }

    /// A Mermaid block, as in the web app's `MarkdownMermaidCodeBlock.tsx`: its source while it
    /// arrives or if it cannot be drawn, else the diagram with a button that shows the source.
    fn diagram(&self, source: &str, fence: &FenceContext<'_>, sources: &[usize]) -> Option<El> {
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
            let doc = self.doc.clone();
            self.inks
                .button("view", label, sign, self.inks.muted, move |main| {
                    main.toggle_diagram_source(&doc, index);
                })
        });
        let block = match drawn {
            Some(card) if !written => {
                let tools = toggle.into_iter().chain([self.inks.copy(source)]);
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
                let large = source.to_owned();
                let card = el()
                    .key("expand")
                    .w_full()
                    .role("button")
                    .focusable(true)
                    .label("Expand diagram")
                    .cursor(Cursor::ZoomIn)
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.set_large_diagram(Some(large.clone()));
                        }
                    })
                    .child(card);
                col()
                    .key(format!("code-{index}"))
                    .w_full()
                    .min_w(0.0)
                    .child(head)
                    .child(card)
            }
            _ => {
                let ink = self.inks.strong;
                let body = self.lines(source, self.wraps.of(index), |_| ink);
                let title = self.fence("mermaid", source).and_then(Fence::title);
                let tools = [self.wrap_switch(index)]
                    .into_iter()
                    .chain(toggle)
                    .chain([self.inks.copy(source)])
                    .collect();
                self.block(index, self.name(title, "mermaid"), tools, body)
            }
        };
        // The kit keys what it is given as its own card.
        Some(col().w_full().min_w(0.0).child(block))
    }
}
