//! What is shown over the live page while it is marked: the tools, the boxes and lines, and what
//! is said of it all with the buttons that add it to the message.

use rune::{Color, Cursor, El, Key, KeyEvent, LineCap, Shape, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, TextArea};
use talia_native_client::browser_draw::INK;

use crate::app::browser_mark::{EDGE, MarkTool, STROKE};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, TINY_MEDIUM};

const FIELD: &str = "browser-mark-comment";

/// What stands over the page while it is marked: the boxes and lines, the tools at the top and
/// the panel at the bottom.
pub fn over(room: El, look: &Look, main: &Main, tab: &str) -> El {
    let Some(tool) = main.mark_tool() else {
        return room;
    };
    let room = if tool == MarkTool::Select {
        room
    } else {
        room.cursor(Cursor::Crosshair)
    };
    room.children(shapes(main))
        .child(tools(look, tool))
        .children(panel(look, main, tab))
}

fn ink() -> Color {
    Color::srgb_u8(INK[0], INK[1], INK[2])
}

/// The marked boxes and lines, where they are on the page.
fn shapes(main: &Main) -> Vec<El> {
    let marks = main.mark_shapes();
    let Some((origin, one)) = (main.browser_place(0.0, 0.0)).zip(main.browser_place(1.0, 1.0))
    else {
        return Vec::new();
    };
    let scale = (one.0 - origin.0).max(0.000_1);
    #[expect(clippy::cast_possible_truncation, reason = "points of a window")]
    let place =
        move |(x, y): (f64, f64)| [origin.0 + x as f32 * scale, origin.1 + y as f32 * scale];
    #[expect(clippy::cast_possible_truncation, reason = "points of a window")]
    let (stroke, edge) = (STROKE as f32 * scale, EDGE as f32 * scale);
    let mut over: Vec<El> = (marks.regions.iter().enumerate())
        .map(|(number, &(x, y, width, height))| {
            let [left, top] = place((x, y));
            let [right, bottom] = place((x + width, y + height));
            el().key(format!("browser-mark-region:{number}"))
                .role("img")
                .label("Marked region")
                .absolute(left, top)
                .size(right - left, bottom - top)
                .radius(3.0)
                .fill(ink().alpha(0.06))
                .border(edge, ink())
        })
        .collect();
    if !marks.strokes.is_empty() {
        let strokes = marks.strokes;
        let count = strokes.len();
        over.push(
            el().key("browser-mark-strokes")
                .role("img")
                .label(if count == 1 {
                    "1 drawing".to_owned()
                } else {
                    format!("{count} drawings")
                })
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .shape_with(move |_, _| {
                    let mut shape = Shape::new();
                    for points in &strokes {
                        for two in points.windows(2) {
                            let (from, to) = (place(two[0]), place(two[1]));
                            shape = shape.line(from, to, stroke, LineCap::Round, ink());
                        }
                    }
                    shape
                }),
        );
    }
    over
}

fn tools(look: &Look, on: MarkTool) -> El {
    let tool = |words: &'static str, this: MarkTool| {
        let chosen = on == this;
        el().key(format!("browser-mark-tool:{words}"))
            .role("button")
            .label(words)
            .checked(chosen)
            .focusable(true)
            .h(26.0)
            .px(10.0)
            .center()
            .radius(7.0)
            .fill(if chosen {
                look.hover
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(look.hover)
            .child(
                text(words)
                    .font(TINY_MEDIUM)
                    .color(if chosen { look.text } else { look.muted }),
            )
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.take_mark_tool(this);
                }
            })
    };
    row()
        .key("browser-mark-tools-room")
        .absolute(0.0, 10.0)
        .w_full()
        .justify_center()
        .child(
            row()
                .key("browser-mark-tools")
                .role("group")
                .label("Annotation tools")
                .hit()
                .gap(2.0)
                .px(4.0)
                .py(4.0)
                .radius(9.0)
                .fill(look.raised)
                .border(1.0, look.line)
                .child(tool("Select", MarkTool::Select))
                .child(tool("Region", MarkTool::Region))
                .child(tool("Draw", MarkTool::Draw))
                .child(tool("Erase", MarkTool::Erase)),
        )
}

/// The panel at the bottom of the page: what is said of the marked parts.
fn panel(look: &Look, main: &Main, tab: &str) -> Option<El> {
    let thread = main.thread_id()?.to_owned();
    if main.marked() == 0 {
        return None;
    }
    let body = said(look, main, &thread, tab)?;
    Some(
        col()
            .key("browser-mark")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .justify_end()
            .items_center()
            .px(8.0)
            .py(10.0)
            .child(
                col()
                    .key("browser-mark-panel")
                    .role("group")
                    .label("Annotation")
                    .hit()
                    .max_w(420.0)
                    .w_full()
                    .px(8.0)
                    .py(8.0)
                    .gap(6.0)
                    .radius(10.0)
                    .fill(look.raised)
                    .border(1.0, look.line)
                    .child(body),
            ),
    )
}

fn said(look: &Look, main: &Main, thread: &str, tab: &str) -> Option<El> {
    let comment = main.mark_comment(thread, tab)?;
    let (of_thread, of_tab) = (thread.to_owned(), tab.to_owned());
    let field = TextArea::new(comment)
        .label("Comment on what is selected")
        .placeholder("Describe the change…")
        .width(None)
        .auto_grow(1, 4)
        // Return adds; Shift+Return begins a line; with ⌘ or Ctrl it sends.
        .on_submit(|app: &mut App, _: &mut Tx| submit(app, false))
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let sends =
                event.key == Key::Enter && (event.mods.cmd || event.mods.ctrl || event.mods.logo);
            let ends = event.key == Key::Escape;
            if sends {
                submit(app, true);
            } else if ends && let Some(main) = app.main_mut() {
                main.end_element_pick();
            }
            sends || ends
        })
        .on_edit(move |app: &mut App| {
            let field = match &mut app.screen {
                Screen::Main(main) => main.mark_comment_mut(&of_thread, &of_tab),
                Screen::Pairing(_) => None,
            };
            field.unwrap_or(&mut app.nowhere)
        })
        .build(&look.kit)
        .key(FIELD);
    let count = main.marked_elements();
    let elements = match count {
        0 => String::new(),
        1 => "1 element".to_owned(),
        _ => format!("{count} elements"),
    };
    let off = main.mark_going() || !main.takes_drawing();
    let press = |words: &'static str, key: &'static str, variant, off: bool, send: bool| {
        Button::new(words)
            .variant(variant)
            .disabled(off)
            .on_press(move |app: &mut App, _: &mut Tx| submit(app, send))
            .build(&look.kit)
            .key(key)
    };
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.discard_marking();
            }
        })
        .build(&look.kit)
        .key("browser-mark-cancel");
    let buttons = row()
        .key("browser-mark-buttons")
        .gap(6.0)
        .items_center()
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .child(text(elements).font(SMALL).color(look.muted)),
        )
        .children(crate::browser_style_view::toggle(look, main))
        .child(cancel)
        .child(press(
            "Add to message",
            "browser-mark-add",
            ButtonVariant::Outline,
            off,
            false,
        ))
        .child(press(
            "Send",
            "browser-mark-send",
            ButtonVariant::Submit,
            off,
            true,
        ));
    Some(
        col()
            .key("browser-mark-said")
            .gap(6.0)
            .children(crate::browser_style_view::panel(look, main))
            .child(field)
            .child(buttons),
    )
}

fn submit(app: &mut App, send: bool) {
    let now = app.time();
    if let Screen::Main(main) = &mut app.screen {
        main.submit_marking(send, now);
    }
}
