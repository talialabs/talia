//! What is shown over the live page while it is marked: the tools, the boxes and lines, and what
//! is said of it all with the buttons that add it to the message.

use rune::{Color, Cursor, El, Key, KeyEvent, LineCap, Shape, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::browser_draw::{INK, place};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::browser_mark::{EDGE, MarkTool, STROKE};
use crate::app::comment_help::Field;
use crate::app::dictation::Press;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::prose::Prose as _;
use crate::{comment_help_view, icons, pane_view};

pub(crate) const FIELD: &str = "browser-mark-comment";
/// How wide the panel is where the page has the room, and how tall it is taken to be before it
/// was laid out.
const PANEL_WIDTH: f32 = 400.0;
const PANEL_HEIGHT: f32 = 104.0;
/// How much of the top of the room the row of tools takes: the panel stays below it.
const TOOLS: f32 = 48.0;

/// The button beside the address. None where an annotation has nowhere to go or no page to be on.
pub fn button(look: &Look, main: &Main, tab: &str) -> Option<El> {
    let live = main.page.live.as_ref().filter(|live| live.tab == tab)?;
    let is_drawn = if live.here {
        main.shows_page_here()
    } else {
        live.size.is_some()
    };
    if !is_drawn || !main.takes_drawing() || main.browser_tab(tab)?.url.is_empty() {
        return None;
    }
    let on = main.picking_element();
    let button = el()
        .key("browser-pick")
        .role("button")
        .label(if on {
            "Cancel annotation"
        } else {
            "Annotate preview"
        })
        .checked(on)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::POINTER, 14.0).color(if on { look.text } else { look.muted }))
        .on_press(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                let was = main.asked_to_pick() || main.picking_element();
                main.toggle_element_pick(now);
                // The page has the keyboard, so that Escape ends it.
                if main.asked_to_pick() || main.picking_element() {
                    tx.focus_in(main.pane_key(), crate::app::browser::PAGE, false);
                } else if was {
                    keys_back(main, tx);
                }
            }
        });
    Some(if on { button.fill(look.hover) } else { button })
}

/// The marking is over, and with it the fields that had the keyboard: a page of this computer has it
/// as before.
pub(crate) fn keys_back(main: &Main, tx: &mut Tx) {
    if main.watches_here() {
        tx.focus_in(main.pane_key(), crate::app::browser::PAGE, false);
    }
}

/// The cursor of the tool in the hand.
pub(crate) fn pointed(page: El, main: &Main) -> El {
    match main.mark_tool() {
        None | Some(MarkTool::Select) => page,
        Some(_) => page.cursor(Cursor::Crosshair),
    }
}

/// What stands over the page while it is marked: the boxes and lines, the tools at the top and
/// the panel at the bottom.
pub fn over(room: El, look: &Look, main: &Main, tab: &str) -> El {
    let Some(tool) = main.mark_tool() else {
        return room;
    };
    pointed(room, main)
        .children(shapes(main))
        .child(tools(look, main, tool))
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

fn tools(look: &Look, main: &Main, on: MarkTool) -> El {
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
                .children(
                    main.mark_selects()
                        .then(|| tool("Select", MarkTool::Select)),
                )
                .child(tool("Region", MarkTool::Region))
                .child(tool("Draw", MarkTool::Draw))
                .child(tool("Erase", MarkTool::Erase))
                .children(main.mark_why_not().map(|why| {
                    el().key("browser-mark-why")
                        .h(26.0)
                        .px(6.0)
                        .center()
                        .child(text(why).font(TINY).color(look.muted))
                })),
        )
}

/// Where the panel stands in the room, beside what is marked; none while there is nothing to
/// place it by, and it stands at the bottom.
fn beside(main: &Main, (wide, high): (f32, f32)) -> Option<(f32, f32)> {
    let (x, y, width, height) = main.mark_bounds()?;
    let room = main.page.area.map(|area| (area.width, area.height))?;
    let (left, top) = main.browser_place(x, y)?;
    let (right, bottom) = main.browser_place(x + width, y + height)?;
    let marked = [left, top - TOOLS, right - left, bottom - top];
    let (x, y) = place::beside(marked, (wide, high), (room.0, room.1 - TOOLS));
    Some((x, y + TOOLS))
}

/// The panel: what is said of the marked parts.
fn panel(look: &Look, main: &Main, tab: &str) -> Option<El> {
    let thread = main.thread_id()?.to_owned();
    if main.marked() == 0 {
        return None;
    }
    let body = said(look, main, &thread, tab)?;
    let area = main.page.area;
    let wide = area.map_or(PANEL_WIDTH, |area| PANEL_WIDTH.min(area.width - 16.0));
    let laid = main.mark_panel_height();
    let high = if laid > 0.0 { laid } else { PANEL_HEIGHT };
    // In a low pane the panel is no higher than the page: what it says of the looks scrolls,
    // and the buttons stay in sight.
    let most = area.map_or(f32::INFINITY, |area| {
        (area.height - TOOLS - 20.0).max(120.0)
    });
    let panel = col()
        .key("browser-mark-panel")
        .max_h(most)
        .min_h(0.0)
        .role("group")
        .label("Annotation")
        .hit()
        .px(8.0)
        .py(8.0)
        .gap(6.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .on_layout_tx(|app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut()
                && main.mark_panel_laid(rect[3], now)
            {
                pane_view::focus_now(main, tx, FIELD, false);
            }
        })
        .child(body);
    let room = col().key("browser-mark");
    Some(match beside(main, (wide, high)) {
        Some((left, top)) => room.absolute(left, top).child(panel.w(wide)),
        None => room
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .justify_end()
            .items_center()
            .px(8.0)
            .py(10.0)
            .child(panel.max_w(PANEL_WIDTH).w_full()),
    })
}

fn said(look: &Look, main: &Main, thread: &str, tab: &str) -> Option<El> {
    let comment = main.mark_comment(thread, tab)?;
    let pane = main.pane();
    let (of_thread, of_tab) = (thread.to_owned(), tab.to_owned());
    let field = TextArea::new(comment)
        .label("Comment on what is selected")
        .placeholder("Describe the change…")
        .width(None)
        .auto_grow(1, 4)
        // Return adds; Shift+Return begins a line; with ⌘ or Ctrl it sends.
        .on_submit(|app: &mut App, tx: &mut Tx| submit(app, false, tx))
        // While words are recorded and written the field holds still.
        .read_only(main.field_is_held(Field::Mark))
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let sends =
                event.key == Key::Enter && (event.mods.cmd || event.mods.ctrl || event.mods.logo);
            let ends = event.key == Key::Escape;
            if sends {
                submit(app, true, tx);
            } else if ends && let Some(main) = app.main_mut() {
                // What is being spoken goes first, and only then the marking.
                if main.field_is_held(Field::Mark) {
                    main.cancel_field_dictation(Field::Mark);
                } else {
                    main.end_element_pick();
                    keys_back(main, tx);
                }
            }
            sends || ends
        })
        .on_edit(move |app: &mut App| {
            app.field_of(pane, |main| main.mark_comment_mut(&of_thread, &of_tab))
        })
        .build(&look.kit)
        .prose()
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
            .size(Size::Xs)
            .disabled(off)
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let now = app.time();
                if app
                    .main_mut()
                    .is_some_and(|main| main.mark_buttons_live(now))
                {
                    submit(app, send, tx);
                }
            })
            .key(key)
    };
    let cancel = Button::new("Cancel")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut()
                && main.mark_buttons_live(now)
            {
                main.discard_marking();
                keys_back(main, tx);
            }
        })
        .key("browser-mark-cancel");
    let buttons = row()
        .key("browser-mark-buttons")
        .gap(6.0)
        .items_center()
        .child(
            el().key("browser-mark-count")
                .grow(1.0)
                .min_w(0.0)
                .child(text(elements).font(SMALL).color(look.muted).truncate()),
        )
        .children(crate::browser_style_view::toggle(look, main))
        .child(cancel)
        .child(press(
            "Add to message",
            "browser-mark-add",
            Variant::Outline,
            off,
            false,
        ))
        .child(press(
            "Send",
            "browser-mark-send",
            Variant::Default,
            off,
            true,
        ));
    Some(
        col()
            .key("browser-mark-said")
            .gap(6.0)
            // Rune shrinks nothing unless told: without it the panel's height holds nothing in.
            .shrink()
            .min_h(0.0)
            .children(crate::browser_style_view::panel(look, main))
            .children(crate::browser_style_view::too_many(look, main))
            .child(
                row()
                    .key("browser-mark-words")
                    .gap(6.0)
                    .items_start()
                    .child(
                        col()
                            .key("browser-mark-field")
                            .grow(1.0)
                            .min_w(0.0)
                            .child(field),
                    )
                    .children(comment_help_view::microphone(
                        look,
                        main,
                        Field::Mark,
                        FIELD,
                    )),
            )
            .child(buttons),
    )
}

fn submit(app: &mut App, send: bool, tx: &mut Tx) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        // Pressed while words are recorded: it happens once they are there.
        if main.field_send_waits(Field::Mark, Press::Mark { send }) {
            return;
        }
        main.submit_marking(send, now);
        // Without picking the chip is in the field already.
        main.send_marked_now(tx);
    }
}
