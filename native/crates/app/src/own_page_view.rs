//! A page an agent showed that this computer draws (`app::own_page`), at its place in the answer
//! and enlarged: its strips one under another, and the mouse, the wheel and the keys go to it.

use rune::{
    Cursor, Drag, El, KeyEvent, Mods, Phase, PointerButton, PointerEvent, SurfaceFit, Tx,
    WheelEvent, col, el, row, text,
};
use talia_native_client::html::{self, Page};
use talia_native_page::{Held, Look as PageLook, Size};

use crate::app::browser::Pressed;
use crate::app::html::{Spot, State, zoomed_width};
use crate::app::own_page::{self, Key, Shown};
use crate::app::{App, Main};
use crate::look::{Look, SMALL};
use crate::pane_view::act_in;

/// The words of a `title` grow no wider than this, and stand this far below the mouse.
const HINT: (f32, f32) = (320.0, 20.0);

fn cursor(css: &str) -> Cursor {
    match css {
        "pointer" => Cursor::Pointer,
        "text" | "vertical-text" => Cursor::Text,
        "grab" => Cursor::Grab,
        "grabbing" => Cursor::Grabbing,
        "not-allowed" | "no-drop" => Cursor::NotAllowed,
        "move" => Cursor::Move,
        "all-scroll" => Cursor::AllScroll,
        "col-resize" => Cursor::ResizeColumn,
        "row-resize" => Cursor::ResizeRow,
        "ew-resize" | "e-resize" | "w-resize" => Cursor::ResizeEw,
        "ns-resize" | "n-resize" | "s-resize" => Cursor::ResizeNs,
        "nwse-resize" | "nw-resize" | "se-resize" => Cursor::ResizeNwse,
        "nesw-resize" | "ne-resize" | "sw-resize" => Cursor::ResizeNesw,
        _ => Cursor::Default,
    }
}

fn number(button: PointerButton) -> u8 {
    match button {
        PointerButton::Middle => 1,
        PointerButton::Secondary => 2,
        _ => 0,
    }
}

fn held(mods: Mods) -> Held {
    Held {
        shift: mods.shift,
        control: mods.ctrl,
        alt: mods.alt,
        meta: mods.logo,
    }
}

/// How the key of a page's element begins. What is typed there is the page's.
pub(crate) const KEYS: &str = "own-page-";

/// The key of a page's element, which also takes the keyboard.
#[must_use]
pub fn key_of(spot: Spot, attachment: &str) -> String {
    format!("{KEYS}{spot:?}-{attachment}")
}

fn press(app: &mut App, key: &Key, down: bool, event: &KeyEvent, tx: &mut Tx) -> bool {
    let now = app.time();
    let Some(main) = app.main_mut() else {
        return false;
    };
    match main.own_page_key(key, down, event, now) {
        Pressed::No => false,
        Pressed::Done => true,
        Pressed::Leave => {
            tx.blur();
            true
        }
        Pressed::Paste => {
            let key = key.clone();
            tx.read_clipboard(move |app: &mut App, content, _| {
                act_in(app, key.0.pane, |app| {
                    if let Some(main) = app.main_mut() {
                        main.own_page_paste(&key, content.text().to_owned());
                    }
                });
            });
            true
        }
    }
}

fn page_look(look: &Look, dark: bool) -> PageLook {
    PageLook {
        dark,
        variables: look.page.to_string(),
    }
}

/// How a page fills its place.
#[derive(Clone, Copy, Debug)]
pub enum Fit {
    /// It is as wide as that.
    Place,
    /// It is laid out for a card this wide, and drawn this many percent of that.
    Card(f32, u32),
    /// It is drawn this many percent of its size, and laid out for less room if that is more.
    Sized(u32),
    /// It is laid out this wide, and drawn as wide as its place.
    Fixed(u32),
}

/// Says how wide the page is and what it is to look like, whenever either is another.
fn measure(look: &Look, key: &Key, dark: bool, fit: Fit) -> El {
    let key = key.clone();
    let look_of_page = page_look(look, dark);
    // Drawn larger the page keeps its place's width, so another zoom is another element: one that is
    // new says how wide it is.
    let drawn = match fit {
        Fit::Place => "100".to_owned(),
        Fit::Card(_, percent) | Fit::Sized(percent) => percent.to_string(),
        Fit::Fixed(width) => format!("of-{width}"),
    };
    el().key(format!("look-{}-{dark}-{drawn}", look.stamp))
        .absolute(0.0, 0.0)
        .w_full()
        .h(1.0)
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            if rect[2] < 1.0 {
                return;
            }
            let screen = tx.scale();
            #[expect(clippy::cast_precision_loss, reason = "a width and a small percentage")]
            let size = match fit {
                Fit::Card(card, zoom) => Size {
                    width: zoomed_width(card, zoom) as f32,
                    scale: screen * zoom as f32 / 100.0,
                },
                Fit::Place => Size {
                    width: rect[2],
                    scale: screen,
                },
                Fit::Sized(percent) => Size {
                    width: rect[2] * 100.0 / percent as f32,
                    scale: screen * percent as f32 / 100.0,
                },
                Fit::Fixed(width) => Size {
                    width: width as f32,
                    scale: screen * rect[2] / width as f32,
                },
            };
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.own_page_sized(&key, size, screen, &look_of_page, now);
            }
        })
}

/// One strip's place, which says when it comes onto the screen and when it leaves it.
fn slot(key: &Key, strip: u32, height: f32) -> El {
    let (seen, gone) = (key.clone(), key.clone());
    col()
        .key(format!("own-strip-{strip}"))
        .w_full()
        .h(height)
        .on_visible(move |app: &mut App, on: bool, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.own_page_seen(&seen, strip, on, now);
            }
        })
        .on_unmount(move |app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.own_page_seen(&gone, strip, false, now);
            }
        })
}

/// The words of what the mouse rests on, inside the page: what holds it may cut what stands out.
fn hint(look: &Look, words: &str, at: (f32, f32), page: (f32, f32)) -> El {
    let said = col()
        .key("page-hint")
        .max_w(HINT.0.min(page.0))
        .px(8.0)
        .py(4.0)
        .radius(6.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(text(words.to_owned()).font(SMALL).color(look.text).wrap());
    // From the mouse to the side with more room, and above it at the page's end.
    let to_left = at.0 > page.0 / 2.0;
    let side = if to_left {
        row().w(at.0).justify_end()
    } else {
        row().w(page.0 - at.0)
    };
    let left = if to_left { 0.0 } else { at.0 };
    let is_low = at.1 + 80.0 > page.1 && at.1 > page.1 / 2.0;
    let side = side.key("page-hint-side");
    if is_low {
        let above = (at.1 - 8.0).max(0.0);
        return col()
            .key("page-hint-room")
            .absolute(left, 0.0)
            .h(above)
            .justify_end()
            .child(side.child(said));
    }
    side.absolute(left, at.1 + HINT.1).child(said)
}

/// The strips of a page, or the room for them.
fn strips(look: &Look, page: &Page, key: &Key, shown: Option<&Shown>, room: f32) -> Vec<El> {
    let laid = shown.filter(|shown| shown.count() > 0);
    let Some(shown) = laid else {
        let mut wait = slot(key, 0, room);
        if shown.is_some_and(|shown| shown.is_slow) {
            let words = format!("Loading {}\u{2026}", page.title);
            let said = text(words).font(SMALL).color(look.muted).wrap();
            wait = wait.center().child(said);
        }
        return vec![wait];
    };
    (0..shown.count())
        .map(|strip| {
            let place = slot(key, strip, shown.strip_height(strip));
            let Some(painted) = shown.strips.get(&strip) else {
                return place;
            };
            // As large as its pixels, so that each is one of the screen's.
            let (wide, tall) = shown.points(painted.size);
            place.child(
                el().w(wide)
                    .h(tall)
                    .pixels_fit(&painted.pixels, SurfaceFit::Stretch),
            )
        })
        .collect()
}

/// The page, as wide as what holds it. `room` is its height while that is not known.
#[must_use]
pub fn frame(
    look: &Look,
    page: &Page,
    spot: Spot,
    state: &State,
    dark: bool,
    room: f32,
    fit: Fit,
) -> El {
    let key: Key = (spot, page.attachment.clone());
    let shown = state.own.get(spot, &page.attachment);
    let name = key_of(spot, &page.attachment);
    let focus = name.clone();
    let (dragged, moved, turned) = (key.clone(), key.clone(), key.clone());
    let (pressed, released) = (key.clone(), key.clone());
    let (left, focused) = (key.clone(), key.clone());
    let mut frame = col()
        .key(name)
        .w_full()
        .role("document")
        .label(page.title.clone())
        .focusable(true)
        .cursor(cursor(shown.map_or("", |shown| &shown.cursor)))
        .pointer_buttons([
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
        ])
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            let button = number(tx.button());
            let now = app.time();
            let Some(main) = app.main_mut() else { return };
            let (at, mods) = ((drag.x, drag.y), held(drag.press_mods));
            match drag.phase {
                Phase::Down => {
                    // In its pane: the same page can be in two panes, under the same key.
                    crate::pane_view::focus_now(main, tx, &focus, false);
                    main.own_page_button(&dragged, button, true, at, mods, now);
                }
                Phase::Move => main.own_page_move(&dragged, at, mods),
                Phase::Up => main.own_page_button(&dragged, button, false, at, mods, now),
            }
        })
        .on_pointer_move_local(move |app: &mut App, event: PointerEvent, _: &mut Tx| {
            if event.pressing {
                return;
            }
            if let Some(main) = app.main_mut() {
                main.own_page_move(&moved, (event.x, event.y), Held::default());
            }
        })
        .on_hover_change(move |app: &mut App, inside: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut()
                && !inside
            {
                main.own_page_left(&left);
            }
        })
        .on_wheel(move |app: &mut App, event: WheelEvent, _: &mut Tx| {
            let now = app.time();
            let Some(main) = app.main_mut() else {
                return false;
            };
            // The wheel says where the content goes; the page hears where the view goes.
            let by = (-event.dx, -event.dy);
            main.own_page_wheel(&turned, (event.x, event.y), by, held(event.mods), now)
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            press(app, &pressed, true, event, tx)
        })
        .on_key_up(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            press(app, &released, false, event, tx)
        })
        .on_focus_change(move |app: &mut App, on: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.own_page_focus(&focused, on);
            }
        })
        .children(strips(look, page, &key, shown, room))
        .child(measure(look, &key, dark, fit));
    if let Some((shown, size)) = shown.and_then(|shown| Some((shown, shown.size()?)))
        && let Some((words, at)) = shown.hint()
    {
        frame = frame.child(hint(look, words, at, size));
    }
    frame
}

/// How tall a page stands in this spot before it is laid out.
#[must_use]
pub fn room(look: &Look, page: &Page, state: &State, spot: Spot) -> f32 {
    let (wide, before) = state.own.room(spot, &page.attachment, look.column);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "the column's width"
    )]
    let told = html::frame_height(page, wide.round() as u32) as f32;
    before.unwrap_or(told)
}

/// Tells how pages stand in a conversation, whether or not one of them is in sight. `width`: how
/// wide they are where they are wider than the messages.
pub(crate) fn lane(look: &Look, main: &Main, dark: bool, width: Option<f32>) -> El {
    let pane = main.pane();
    let thread = main.thread_id().unwrap_or_default();
    let look_of_page = page_look(look, dark);
    // One for each thread: that it is laid out says that the rows are.
    let line = el()
        .key(format!("page-lane-{thread}-{}-{dark}", look.stamp))
        .h(0.0)
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], tx: &mut Tx| {
            if rect[2] < 1.0 {
                return;
            }
            let screen = tx.scale();
            let size = Size {
                width: rect[2],
                scale: screen,
            };
            let now = app.time();
            let is_new = app.main_with_mut(pane).and_then(|main| {
                main.in_pane(pane, |main| main.own_lane(size, screen, &look_of_page, now))
            });
            if is_new == Some(true) {
                tx.wake_at_unix_key(own_page::WAKE, now);
            } else {
                // It moves with each step of a scroll, and that says nothing.
                tx.live_only();
            }
        });
    let line = match width {
        Some(width) => return line.w(width),
        None => line.w_full(),
    };
    col()
        .key("page-lane")
        .w_full()
        .max_w(look.column + 2.0 * main.lane_pad())
        .px(main.lane_pad())
        .child(line)
}
