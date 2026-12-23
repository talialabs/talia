//! Arranging tabs and panes with the mouse, and what the keys do for the same: what is drawn, and
//! what hears the pointer. The state is in `app/drag.rs`.
//!
//! - [`tab`], [`plus`], [`strip`], [`pane`] and [`row`] go around what others draw, and make it
//!   something that can be dragged or dropped on.
//! - [`beside`] and [`below`] are the edges between panes.
//! - [`overlay`] shows over the panes where a drop goes, and what hangs on the pointer (the web
//!   app's `DropZones.tsx`).

use rune::{
    Color, Cursor, Drag, El, Icon, Key, KeyEvent, Mods, PayloadHover, Phase, PointerEvent, Tx, col,
    el, icon, row as line, text,
};
use rune_kit::MenuItem;
use talia_native_client::tabs::{self, Direction, Drop, Frame, PaneFrame};

use crate::app::carry::{Edge, Guide, Load};
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::sidebar::ThreadDrag;
use crate::{icons, tabs_view};

/// So far a press may go before it is a drag.
const SLOP: f32 = 6.0;
/// The drop zones stand off the pane, and half that much off its middle.
const INSET: f64 = 8.0;
/// The marks at the sides of a pane, and the bars beside all of them.
const GRIP: (f64, f64) = (40.0, 4.0);
const BAR: f64 = 6.0;
const BAR_GAP: f64 = 4.0;
/// From a tab to the mark of where another goes.
const MARK_GAP: f64 = 3.0;
/// Where an edge between panes can be taken.
const HANDLE: f32 = 8.0;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// Keeps where something is drawn. Only what is drawn over the panes follows from it.
fn drawn_at(app: &mut App, tx: &mut Tx, keep: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        keep(main);
        if main.carried().is_none() && main.edge_guide().is_none() {
            tx.live_only();
        }
    }
}

/// Makes this something that can be dragged: `take` says what hangs on the pointer. A press that
/// stays where it is does what it did before.
fn carries(drawn: El, main: &Main, take: impl Fn(&mut Main) + 'static) -> El {
    let drawn = if main.carried().is_some() {
        drawn.cursor(Cursor::Grabbing)
    } else {
        drawn
    };
    drawn
        .click_slop(SLOP)
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| hears(app, drag, tx, &take))
}

fn hears(app: &mut App, drag: &mut Drag, tx: &mut Tx, take: impl Fn(&mut Main)) {
    let Some(main) = app.main_mut() else {
        return;
    };
    match drag.phase {
        Phase::Down => {}
        Phase::Move => {
            // Once only: what is no longer carried was given up.
            if drag.data == 0.0 {
                let far = drag.dx.abs() > SLOP || drag.dy.abs() > SLOP;
                if !far || drag.press_mods() != Mods::NONE {
                    return;
                }
                drag.data = 1.0;
                take(main);
            }
            main.carry_to(drag.window_point());
        }
        Phase::Up if drag.cancelled() => main.give_up_drag(),
        Phase::Up => {
            main.carry_to(drag.window_point());
            if main.drop_carried() {
                tabs_view::focus(main, tx);
            }
        }
    }
}

/// A tab: it is dragged, alone or with the others that are chosen, and ⌘ and ⇧ choose it.
pub fn tab(look: &Look, main: &Main, id: &str, drawn: El) -> El {
    let [take, seen, one, range, both] = std::array::from_fn(|_| id.to_owned());
    let picked = main.is_picked(id);
    let pick = |id: String, range: bool| {
        move |app: &mut App, _: &mut Tx| act(app, |main| main.pick_tab(&id, range))
    };
    let drawn = carries(drawn, main, move |main| main.carry_tab(&take))
        .chain_on_press(|app: &mut App, _: &mut Tx| act(app, Main::unpick_tabs))
        .on_press_with(Mods::CMD, pick(one, false))
        .on_press_with(Mods::SHIFT, pick(range, true))
        .on_press_with(Mods::SHIFT.union(Mods::CMD), pick(both, true))
        .chain_on_drawn_layout_tx(move |app: &mut App, rect, tx: &mut Tx| {
            drawn_at(app, tx, |main| main.place_tab(&seen, rect));
        });
    let drawn = if main.is_carried(id) {
        drawn.opacity(0.5)
    } else {
        drawn
    };
    if picked {
        let ring = el()
            .key("picked")
            .pin(Some(2.0), Some(0.0), Some(2.0), Some(0.0))
            .radius(8.0)
            .fill(look.hover)
            .border(1.0, look.text.alpha(0.26))
            .inert();
        drawn.a11y_selected(true).child(ring)
    } else {
        drawn
    }
}

/// The "+" after the tabs: a new tab is dragged from it to where it should be.
pub fn plus(main: &Main, drawn: El) -> El {
    carries(drawn, main, Main::carry_new_tab)
}

/// The row of tabs of a pane. While some are chosen, Escape lets them go.
pub fn strip(main: &Main, drawn: El) -> El {
    let place = main.place().to_owned();
    let drawn = drawn.chain_on_drawn_layout_tx(move |app: &mut App, rect, tx: &mut Tx| {
        drawn_at(app, tx, |main| main.place_strip(&place, rect));
    });
    if main.has_picked() {
        drawn.on_escape(|app: &mut App, _: &mut Tx| act(app, Main::unpick_tabs))
    } else {
        drawn
    }
}

/// A pane with all that is in it.
pub fn pane(main: &Main, drawn: El) -> El {
    let place = main.place().to_owned();
    drawn.chain_on_drawn_layout_tx(move |app: &mut App, rect, tx: &mut Tx| {
        drawn_at(app, tx, |main| main.place_pane(&place, rect));
    })
}

/// The window: a row of the list that is let go anywhere but over the list or a message field goes
/// into the pane or between the tabs that are there.
pub fn takes_rows(window: El) -> El {
    let to = |point: PointerEvent| [point.window_x, point.window_y];
    window
        .on_payload_hover(move |app: &mut App, hover: &PayloadHover, _: &mut Tx| {
            let Some(row) = hover.payload().downcast_ref::<ThreadDrag>() else {
                return;
            };
            app.carry_row(row, hover.point().map(to), None);
        })
        .on_payload_drop_as(
            move |app: &mut App, row: &ThreadDrag, point: PointerEvent, tx: &mut Tx| {
                app.carry_row(row, Some(to(point)), None);
                if let Some(main) = app.main_mut()
                    && main.drop_carried()
                {
                    tabs_view::focus(main, tx);
                }
            },
        )
}

/// The message field of a pane, which takes a row before the pane does
/// (`moveLayoutDrag`'s `composer`): it is lit, and no place in the panes is offered.
pub fn field(look: &Look, main: &Main, drawn: El) -> El {
    let pane = main.pane();
    let drawn = drawn.on_payload_hover(move |app: &mut App, hover: &PayloadHover, _: &mut Tx| {
        if let Some(row) = hover.payload().downcast_ref::<ThreadDrag>() {
            let at = hover.point().map(|point| [point.window_x, point.window_y]);
            app.carry_row(row, at, Some(pane));
        }
    });
    let lit = main.carried().is_some_and(|one| one.field == Some(pane));
    drawn.children(lit.then(|| {
        el().key("takes")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(18.0)
            .border(2.0, look.link)
            .inert()
    }))
}

/// What a thread's menu begins with: what dragging it to the right of the open one does.
pub fn to_the_side(thread: &str) -> MenuItem {
    let thread = thread.to_owned();
    MenuItem::new("Open to the side").on_select_tx(move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.close_row_menu();
            main.open_beside(&thread, Direction::Right);
            tabs_view::focus(main, tx);
        }
    })
}

/// The edge right of a column.
pub fn beside(look: &Look, main: &Main, column: &str) -> El {
    let face = el()
        .key("face")
        .role("separator")
        .label("Resize column")
        .absolute(-HANDLE / 2.0, 0.0)
        .w(HANDLE)
        .h_full()
        .cursor(Cursor::ResizeColumn)
        .child(
            col()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pt(52.0)
                .pb(48.0)
                .items_center()
                .fill(look.text.alpha(0.06))
                .child(bar(look).w(2.0).grow(1.0)),
        );
    let edge = Edge::Column(column.to_owned());
    el().key(format!("edge:{column}"))
        .w(0.0)
        .h_full()
        .paint_order(1)
        .child(moves(main, edge, face))
}

/// The edge below a pane.
pub fn below(look: &Look, main: &Main, pane: &str) -> El {
    let face = el()
        .key("face")
        .role("separator")
        .label("Resize pane")
        .absolute(0.0, -HANDLE / 2.0)
        .w_full()
        .h(HANDLE)
        .cursor(Cursor::ResizeRow)
        .child(
            line()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .px(52.0)
                .items_center()
                .fill(look.text.alpha(0.06))
                .child(bar(look).h(2.0).grow(1.0)),
        );
    let edge = Edge::Pane(pane.to_owned());
    el().key(format!("edge:{pane}"))
        .w_full()
        .h(0.0)
        .paint_order(1)
        .child(moves(main, edge, face))
}

fn bar(look: &Look) -> El {
    el().radius(1.0).fill(look.text.alpha(0.5))
}

/// The edge follows the pointer, and arrow keys while it has the keyboard. Its face is seen under
/// the pointer.
fn moves(main: &Main, edge: Edge, mut face: El) -> El {
    let grabbed = main.is_grabbed(&edge);
    if let Some(tint) = face.children.pop() {
        let rest = if grabbed { 1.0 } else { 0.0 };
        face = face.child(tint.group_opacity(rest, 1.0));
    }
    let upright = matches!(edge, Edge::Column(_));
    let taken = edge.clone();
    face.hover_group()
        .focusable(true)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            act(app, |main| match drag.phase {
                Phase::Down => main.grab_edge(&taken),
                Phase::Move => main.drag_edge(if upright { drag.dx } else { drag.dy }),
                Phase::Up if drag.cancelled() => main.give_up_drag(),
                Phase::Up => main.drop_edge(),
            });
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let grows = match event.key {
                Key::Left if upright => false,
                Key::Right if upright => true,
                Key::Up if !upright => false,
                Key::Down if !upright => true,
                _ => return false,
            };
            if event.mods != Mods::NONE {
                return false;
            }
            act(app, |main| main.step_edge(&edge, grows));
            true
        })
        .on_focus_change(|app: &mut App, focused: bool, _: &mut Tx| {
            if !focused {
                act(app, Main::leave_edge);
            }
        })
}

/// Everything that is drawn over the panes while something is dragged. It hears nothing.
pub fn overlay(app: &App, main: &Main, dark: bool) -> Option<El> {
    let look = app.look(dark);
    let mut drawn = Vec::new();
    if let Some(guide) = main.edge_guide() {
        edge(look, &guide, &mut drawn);
    } else {
        zones(look, main, &mut drawn)?;
    }
    Some(
        el().key("drag-overlay")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .inert()
            .children(drawn),
    )
}

/// A box at this place of the window.
fn at(frame: Frame) -> El {
    let [left, top] = [frame.left, frame.top].map(|side| side as f32);
    let wide = (frame.right - frame.left).max(0.0) as f32;
    let high = (frame.bottom - frame.top).max(0.0) as f32;
    el().absolute(left, top).size(wide, high)
}

fn around(x: f64, y: f64, wide: f64, high: f64) -> Frame {
    Frame {
        left: x - wide / 2.0,
        top: y - high / 2.0,
        right: x + wide / 2.0,
        bottom: y + high / 2.0,
    }
}

fn zones(look: &Look, main: &Main, drawn: &mut Vec<El>) -> Option<()> {
    let carried = main.carried()?;
    let panes = main.pane_frames();
    let [x, y] = carried.at;
    let all = main.panes_frame();
    // A thread that is still in the list is only shown to come along.
    let in_list = matches!(carried.load, Load::Thread(_))
        && all.is_some_and(|all| carried.over.is_none() && x < all.left);
    if let Some(all) = all.filter(|_| !in_list) {
        let over = carried.over.as_ref();
        for (edge, middle) in [
            (tabs::Edge::Left, all.left - BAR_GAP - BAR / 2.0),
            (tabs::Edge::Right, all.right + BAR_GAP - BAR / 2.0),
        ] {
            let on = over == Some(&Drop::Edge(edge));
            let (fill, ring) = if on { (0.35, 0.5) } else { (0.12, 0.2) };
            let high = all.bottom - all.top - 2.0 * INSET;
            let middle = middle.max(BAR / 2.0);
            drawn.push(
                at(around(middle, (all.top + all.bottom) / 2.0, BAR, high))
                    .key(format!("bar-{edge:?}"))
                    .radius(3.0)
                    .fill(look.text.alpha(fill))
                    .border(1.0, look.text.alpha(ring)),
            );
        }
        let zone = over.and_then(|over| Some((over, zone(over, &panes, all)?)));
        if let Some((_, zone)) = zone {
            drawn.push(
                at(zone)
                    .key("drop-zone")
                    .radius(12.0)
                    .fill(look.text.alpha(0.04))
                    .border(1.0, look.text.alpha(0.22)),
            );
        }
        for pane in &panes {
            grips(look, pane, over, drawn);
        }
        let marker = { over.filter(|_| !main.is_filled_by_drop()) }
            .and_then(|over| marker(main, &panes, over));
        if let Some(marker) = marker {
            drawn.push(at(marker).key("drop-marker").radius(1.0).fill(look.title));
        }
        if let Some((over, zone)) = zone {
            let middle = [
                (zone.left + zone.right) / 2.0,
                (zone.top + zone.bottom) / 2.0,
            ];
            let (sign, words) = landing(main, &panes, over);
            drawn.push(pill(look, middle, sign, words.to_owned(), "drop-pill"));
        }
    }
    // The row of a thread hangs on the pointer itself.
    if !matches!(carried.load, Load::Thread(_)) {
        drawn.extend(ghost(look, main, [x, y]));
    }
    Some(())
}

/// What a drop fills.
fn zone(over: &Drop, panes: &[PaneFrame], all: Frame) -> Option<Frame> {
    let of = |id: &str| panes.iter().find(|pane| pane.pane == id);
    match over {
        Drop::Edge(edge) => {
            let third = (all.right - all.left) / 3.0;
            Some(match edge {
                tabs::Edge::Left => Frame {
                    right: all.left + third,
                    ..all
                },
                tabs::Edge::Right => Frame {
                    left: all.right - third,
                    ..all
                },
                tabs::Edge::Bottom => return None,
            })
        }
        Drop::Into { pane, .. } => {
            let PaneFrame { frame, head, .. } = of(pane)?;
            let inset = INSET / 2.0;
            Some(Frame {
                left: frame.left + inset,
                top: frame.top + inset,
                right: frame.right - inset,
                bottom: frame.top + head - inset,
            })
        }
        Drop::Side { pane, side } => {
            let PaneFrame { frame, head, .. } = of(pane)?;
            let body = Frame {
                left: frame.left + INSET,
                top: frame.top + head,
                right: frame.right - INSET,
                bottom: frame.bottom - INSET,
            };
            let [x, y] = [
                (body.left + body.right) / 2.0,
                (body.top + body.bottom) / 2.0,
            ];
            let half = INSET - 0.5;
            Some(match side {
                Direction::Left => Frame {
                    right: x - half,
                    ..body
                },
                Direction::Right => Frame {
                    left: x + half,
                    ..body
                },
                Direction::Up => Frame {
                    bottom: y - half,
                    ..body
                },
                Direction::Down => Frame {
                    top: y + half,
                    ..body
                },
            })
        }
    }
}

/// A mark at each side of a pane that can be split there.
fn grips(look: &Look, pane: &PaneFrame, over: Option<&Drop>, drawn: &mut Vec<El>) {
    let frame = pane.frame;
    let top = frame.top + pane.head;
    let [x, y] = [(frame.left + frame.right) / 2.0, (top + frame.bottom) / 2.0];
    let (long, thick) = GRIP;
    for (side, place) in [
        (Direction::Up, around(x, top, long, thick)),
        (
            Direction::Down,
            around(x, frame.bottom - INSET, long, thick),
        ),
        (Direction::Left, around(frame.left + INSET, y, thick, long)),
        (
            Direction::Right,
            around(frame.right - INSET, y, thick, long),
        ),
    ] {
        let on = matches!(over, Some(Drop::Side { pane: id, side: one }) if *id == pane.pane && *one == side);
        let ink = if on {
            look.title
        } else {
            look.text.alpha(0.35)
        };
        drawn.push(
            at(place)
                .key(format!("grip-{side:?}:{}", pane.pane))
                .radius(2.0)
                .fill(ink),
        );
    }
}

/// Between which tabs it goes.
fn marker(main: &Main, panes: &[PaneFrame], over: &Drop) -> Option<Frame> {
    let Drop::Into {
        pane,
        index: Some(index),
    } = over
    else {
        return None;
    };
    let all = panes.iter().find(|one| one.pane == *pane)?;
    let stays = { all.tabs.iter() }.filter(|(tab, _)| !main.is_carried(tab));
    let tabs: Vec<Frame> = stays.map(|(_, frame)| *frame).collect();
    let before = index.checked_sub(1).and_then(|index| tabs.get(index));
    let (x, tab) = match (before, tabs.get(*index)) {
        (Some(before), Some(after)) => ((before.right + after.left) / 2.0, after),
        (None, Some(after)) => (after.left - MARK_GAP, after),
        (Some(before), None) => (before.right + MARK_GAP, before),
        (None, None) => return None,
    };
    let seen = main.strip_frame(pane).unwrap_or(all.frame);
    let x = x.min(seen.right).max(seen.left);
    Some(Frame {
        left: x - 1.0,
        right: x + 1.0,
        ..*tab
    })
}

/// What a drop does, in words.
fn landing(main: &Main, panes: &[PaneFrame], over: &Drop) -> (&'static Icon, &'static str) {
    match over {
        Drop::Into { pane, .. } => {
            let here = { panes.iter() }.any(|one| {
                one.pane == *pane && one.tabs.iter().any(|(tab, _)| main.is_carried(tab))
            });
            (
                &icons::APP_WINDOW,
                if here { "Move here" } else { "Add as tab" },
            )
        }
        Drop::Edge(_) => (&icons::COLUMNS, "New column"),
        Drop::Side { side, .. } => match side {
            Direction::Left | Direction::Right => (&icons::COLUMNS, "Side by side"),
            Direction::Up => (&icons::ROWS, "Above"),
            Direction::Down => (&icons::ROWS, "Below"),
        },
    }
}

/// Words on a dark ground in the light look, and the other way round, around this point.
fn pill(look: &Look, [x, y]: [f64; 2], sign: &'static Icon, words: String, key: &str) -> El {
    let ink: Color = look.panel;
    // As wide as it needs, in the middle of a box that is wide enough.
    line()
        .key(key.to_owned())
        .absolute(x as f32 - 120.0, y as f32 - 13.0)
        .size(240.0, 26.0)
        .center()
        .child(
            line()
                .role("status")
                .label(words.clone())
                .h(26.0)
                .px(10.0)
                .gap(6.0)
                .radius(8.0)
                .items_center()
                .fill(look.title)
                .box_shadow(look.raised_shadow)
                .child(icon(sign, 13.0).color(ink))
                .child(text(words).font(TINY).color(ink)),
        )
}

/// The tab that hangs on the pointer, a little askew.
fn ghost(look: &Look, main: &Main, [x, y]: [f64; 2]) -> Option<El> {
    let tab = main.carried_tab()?;
    let name = main.tab_name(&tab);
    let count = match &main.carried()?.load {
        Load::Tabs(_, all) => all.len(),
        _ => 1,
    };
    let sign = tabs_view::sign(look, &tab, &name);
    let badge = (count > 1).then(|| {
        el().key("count")
            .px(5.0)
            .radius(4.0)
            .fill(look.hover)
            .child(text(count.to_string()).font(TINY_MEDIUM).color(look.text))
    });
    Some(
        line()
            .key("carried")
            .role("status")
            .label(format!("Dragging {}", name.title))
            .absolute(x as f32 - 24.0, y as f32 - 14.0)
            .h(28.0)
            .px(10.0)
            .gap(7.0)
            .radius(8.0)
            .items_center()
            .fill(look.raised)
            .border(1.0, look.line)
            .box_shadow(look.raised_shadow)
            .rotate((-2.0_f32).to_radians())
            .child(sign)
            .child(
                text(name.title.to_string())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .max_w(240.0)
                    .truncate(),
            )
            .children(badge),
    )
}

/// The line on an edge that is being moved, and how large what is before it becomes.
fn edge(look: &Look, guide: &Guide, drawn: &mut Vec<El>) {
    let [x, y] = guide.at;
    let (line, middle, sign, what) = if guide.upright {
        let (top, bottom) = (y - guide.across / 2.0, y + guide.across / 2.0);
        let line = Frame {
            left: x - 1.0,
            top: top + 52.0,
            right: x + 1.0,
            bottom: bottom - 48.0,
        };
        let middle = [x, top + guide.across * 0.58];
        (line, middle, &icons::MOVE_ACROSS, "width")
    } else {
        let line = around(x, y, guide.across - 104.0, 2.0);
        (line, [x, y], &icons::MOVE_UP_DOWN, "height")
    };
    drawn.push(at(line).key("edge-line").radius(1.0).fill(look.title));
    let share = guide.share;
    let near = |preset: f64| guide.stepped && (share - preset).abs() < 1e-3;
    let words = if near(1.0) {
        format!("Full {what}")
    } else {
        let size = if near(1.0 / 3.0) {
            "⅓".to_owned()
        } else if near(0.5) {
            "½".to_owned()
        } else if near(2.0 / 3.0) {
            "⅔".to_owned()
        } else {
            format!("{}%", (share * 100.0).round())
        };
        format!("{size} {what}")
    };
    drawn.push(pill(look, middle, sign, words, "edge-pill"));
}

/// A command changes where the panes stand, and the keyboard follows. The keys mean nothing else,
/// also where there is nothing to change. Behind a page nobody would see it.
pub fn run(main: &mut Main, tx: &mut Tx, change: impl FnOnce(&mut Main)) -> bool {
    if main.covers_panes() {
        return true;
    }
    change(main);
    tabs_view::focus(main, tx);
    true
}
