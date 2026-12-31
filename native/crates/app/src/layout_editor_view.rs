//! "Your layout" of Settings › Layout (`LayoutEditor.tsx`): the picture of the panes, whose lines
//! can be dragged, a menu on each pane, and kinds of pane to drag onto it.

use rune::{Cursor, Drag, El, Icon, Key, KeyEvent, Phase, Tx, col, el, icon, row, text};
use rune_kit::{Placement, Popover, SegmentedControl, Slider};
use talia_native_client::layout_template::{
    Axis, Divider, Frame, PaneKind, PaneSlot, Path, Span, Template, slots,
};
use talia_native_client::tabs::Direction;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::layout_page::{CANVAS_HEIGHT, CANVAS_PADDING, Chip};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::palette_view::keys_of;
use crate::preferences_view::marked;
use crate::settings_page::heading;

/// Half of the room between two panes.
const GAP: f32 = 3.0;
/// How wide the strip is in which a line is taken.
const GRIP: f32 = 8.0;
/// What an arrow key moves a line by.
const STEP: f64 = 0.05;
/// How far a press on a chip goes before it is a drag, so that a press still adds.
const SLOP: f32 = 6.0;
const CARD_PADDING: [f32; 2] = [16.0, 12.0];

fn sign(kind: PaneKind) -> &'static Icon {
    match kind {
        PaneKind::Chat => &icons::MESSAGE_SQUARE,
        PaneKind::Terminal => &icons::TERMINAL,
        PaneKind::Diff => &icons::DIFF,
        PaneKind::Files => &icons::FOLDER,
        PaneKind::Browser => &icons::GLOBE,
    }
}

fn percent(share: f64) -> String {
    format!("{}%", (share * 100.0).round())
}

/// A box of the picture, in points of the canvas, with the gap to what is beside it.
fn boxed(frame: Frame, (width, height): (f64, f64)) -> [f32; 4] {
    let side = |at: bool| if at { 0.0 } else { GAP };
    let start_x = side(frame.left <= 1e-6);
    let end_x = side(frame.left + frame.width >= 1.0 - 1e-6);
    let start_y = side(frame.top <= 1e-6);
    let end_y = side(frame.top + frame.height >= 1.0 - 1e-6);
    let [left, width_of] = [frame.left, frame.width].map(|share| (share * width) as f32);
    let [top, height_of] = [frame.top, frame.height].map(|share| (share * height) as f32);
    [
        CANVAS_PADDING + left + start_x,
        CANVAS_PADDING + top + start_y,
        (width_of - start_x - end_x).max(0.0),
        (height_of - start_y - end_y).max(0.0),
    ]
}

fn placed([left, top, width, height]: [f32; 4]) -> El {
    el().absolute(left, top).size(width, height)
}

fn with(app: &mut App, act: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
    }
}

pub(crate) fn editor(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let section = col()
        .key("layout-editor")
        .gap(10.0)
        .child(header(look, main))
        .child(card(look, main, layer));
    marked(look, main, "layout-template", section)
}

fn header(look: &Look, main: &Main) -> El {
    let button = |words: &str, key: &'static str, on: bool, act: fn(&mut Main)| {
        Button::new(words)
            .variant(Variant::Ghost)
            .size(Size::Micro)
            .disabled(!on)
            .build(look.paint())
            .key(key)
            .on_press(move |app: &mut App| with(app, act))
    };
    let changed = main.layout_prefs().template != Template::default();
    row()
        .gap(6.0)
        .items_center()
        .child(heading(look, "Your layout").grow(1.0))
        .child(button(
            "Undo",
            "layout-undo",
            main.layout_editor.can_undo(),
            Main::undo_template,
        ))
        .child(button(
            "Reset",
            "layout-reset",
            changed,
            Main::reset_template,
        ))
}

fn card(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let ghost = main.layout_editor.chip.map(|chip| ghost(look, main, chip));
    col()
        .radius(values::CARD)
        .border(1.0, look.line)
        .fill(look.raised)
        .px(CARD_PADDING[0])
        .py(CARD_PADDING[1])
        .gap(12.0)
        .child(canvas(look, main, layer))
        .child(chips(look, main))
        .children(ghost)
}

fn canvas(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let editor = &main.layout_editor;
    let template = main.shown_template();
    let inner = editor.inner();
    let (panes, lines) = slots(&template);
    let mut drawn: Vec<El> = { panes.iter() }
        .map(|slot| pane(look, main, slot, inner))
        .collect();
    let dragged = editor.divider.as_ref().map(|(at, _)| *at);
    for (at, line) in lines.iter().enumerate() {
        drawn.push(divider(look, at, line, inner, dragged == Some(at)));
    }
    if let Some(chip) = editor.chip {
        feedback(look, &template, &panes, chip, inner, &mut drawn);
    }
    if let Some(line) = dragged.and_then(|at| lines.get(at)) {
        drawn.push(readout(look, line, inner));
    }
    if let Some(path) = editor.selected {
        menu(look, main, &template, path, layer);
    }
    el().key("layout-canvas")
        .h(CANVAS_HEIGHT)
        .radius(8.0)
        .border(1.0, look.line)
        .fill(look.window)
        .on_layout(|app: &mut App, rect: [f32; 4]| {
            with(app, |main| main.layout_editor.canvas = rect)
        })
        .children(drawn)
}

fn pane_key(path: Path) -> String {
    format!("layout-pane-{}-{}", path.column, path.pane)
}

fn pane(look: &Look, main: &Main, slot: &PaneSlot, inner: (f64, f64)) -> El {
    let path = slot.path;
    let name = slot.kind.label();
    let selected = main.layout_editor.selected == Some(path);
    let badge = slot.badge.map(|share| {
        el().px(6.0)
            .radius(4.0)
            .fill(look.hover)
            .child(text(percent(share)).font(TINY).color(look.muted))
    });
    let head = row()
        .h(20.0)
        .px(7.0)
        .gap(5.0)
        .items_center()
        .child(icon(sign(slot.kind), 11.0).color(look.muted))
        .child(
            text(name)
                .font(TINY_MEDIUM)
                .color(look.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(badge);
    // A few bars stand for what the pane holds.
    let widths: &[f32] = match slot.kind {
        PaneKind::Chat => &[0.55, 0.8, 0.4],
        PaneKind::Terminal => &[0.35, 0.5, 0.25],
        PaneKind::Diff => &[0.7, 0.7, 0.45],
        PaneKind::Files | PaneKind::Browser => &[0.6, 0.45, 0.55],
    };
    let [left, top, width, height] = boxed(slot.frame, inner);
    let bars = { widths.iter() }.map(|part| {
        el().w((width - 16.0).max(0.0) * part)
            .h(4.0)
            .radius(2.0)
            .fill(look.line)
    });
    placed([left, top, width, height])
        .key(pane_key(path))
        .radius(6.0)
        .border(1.0, if selected { look.muted } else { look.line })
        .fill(look.panel)
        .clip_rounded(6.0)
        .role("button")
        .focusable(true)
        .label(format!("{name} pane"))
        .hover_fill(look.hover)
        .child(
            col()
                .child(head)
                .child(col().px(8.0).py(6.0).gap(6.0).children(bars)),
        )
        .on_press(move |app: &mut App| with(app, |main| main.choose_template_pane(Some(path))))
}

/// The line between two panes or columns: dragged, or moved with the arrow keys.
fn divider(look: &Look, at: usize, line: &Divider, inner: (f64, f64), dragged: bool) -> El {
    let level = line.column.is_some();
    let (width, height) = inner;
    let along = |start: f64, span: f64, whole: f64| ((start + span * line.share) * whole) as f32;
    let strip = if level {
        [
            CANVAS_PADDING + (line.pair.left * width) as f32,
            CANVAS_PADDING + along(line.pair.top, line.pair.height, height) - GRIP / 2.0,
            (line.pair.width * width) as f32,
            GRIP,
        ]
    } else {
        [
            CANVAS_PADDING + along(line.pair.left, line.pair.width, width) - GRIP / 2.0,
            CANVAS_PADDING + (line.pair.top * height) as f32,
            GRIP,
            (line.pair.height * height) as f32,
        ]
    };
    let grip = el()
        .size(
            if level { 28.0 } else { 4.0 },
            if level { 4.0 } else { 28.0 },
        )
        .radius(2.0)
        .fill(if dragged { look.text } else { look.faint });
    let (back, forward, name, cursor) = if level {
        (Key::Up, Key::Down, "Resize panes", Cursor::ResizeRow)
    } else {
        (
            Key::Left,
            Key::Right,
            "Resize columns",
            Cursor::ResizeColumn,
        )
    };
    placed(strip)
        .key(format!("layout-divider-{at}"))
        .center()
        .role("slider")
        .focusable(true)
        .label(name)
        .cursor(cursor)
        .child(grip)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let travel = if level { drag.dy } else { drag.dx };
            with(app, |main| match drag.phase {
                Phase::Down => {}
                Phase::Move => main.drag_divider(at, travel),
                Phase::Up => main.end_divider(!drag.cancelled()),
            });
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let step = match &event.key {
                key if *key == forward => STEP,
                key if *key == back => -STEP,
                _ => return false,
            };
            with(app, |main| main.nudge_divider(at, step));
            true
        })
}

/// "Top 60%" or "Left 60%" on the line that is dragged.
fn readout(look: &Look, line: &Divider, (width, height): (f64, f64)) -> El {
    let level = line.column.is_some();
    let share = if level {
        (line.share, 0.5)
    } else {
        (0.5, line.share)
    };
    let x = (line.pair.left + line.pair.width * share.1) * width;
    let y = (line.pair.top + line.pair.height * share.0) * height;
    let words = format!(
        "{} {}",
        if level { "Top" } else { "Left" },
        percent(line.share)
    );
    row()
        .key("layout-readout")
        .role("status")
        .label(words.clone())
        .absolute(
            CANVAS_PADDING + x as f32 - 38.0,
            CANVAS_PADDING + y as f32 - 13.0,
        )
        .size(76.0, 26.0)
        .center()
        .radius(6.0)
        .fill(look.title)
        .child(text(words).font(TINY_MEDIUM).color(look.panel))
}

/// While a chip is dragged: the edges that take it, and where the pane would go.
fn feedback(
    look: &Look,
    template: &Template,
    panes: &[PaneSlot],
    chip: Chip,
    inner: (f64, f64),
    drawn: &mut Vec<El>,
) {
    let width = inner.0 as f32;
    let height = inner.1 as f32;
    let at = chip.drop;
    let bar = |frame: [f32; 4], on: bool| {
        placed(frame)
            .radius(2.0)
            .fill(if on { look.title } else { look.line })
    };
    for slot in panes {
        let [left, top, wide, high] = boxed(slot.frame, inner);
        let (middle, centre) = (left + wide / 2.0, top + high / 2.0);
        for (side, grip) in [
            (Direction::Left, [left + 6.0, centre - 10.0, 4.0, 20.0]),
            (
                Direction::Right,
                [left + wide - 10.0, centre - 10.0, 4.0, 20.0],
            ),
            (Direction::Up, [middle - 10.0, top + 22.0, 20.0, 4.0]),
            (
                Direction::Down,
                [middle - 10.0, top + high - 10.0, 20.0, 4.0],
            ),
        ] {
            let on = at
                == Some(talia_native_client::layout_template::Drop::Split(
                    slot.path, side,
                ));
            drawn.push(bar(grip, on));
        }
    }
    use talia_native_client::layout_template::{Drop, Side};
    let edge = CANVAS_PADDING;
    for (side, frame) in [
        (Side::Left, [edge - 6.0, edge, 3.0, height]),
        (Side::Right, [edge + width + 3.0, edge, 3.0, height]),
        (Side::Bottom, [edge, edge + height + 3.0, width, 3.0]),
    ] {
        drawn.push(bar(frame, at == Some(Drop::Edge(side))));
    }
    let Some((target, zone)) = at.and_then(|at| Some((at, template.zone(at)?))) else {
        return;
    };
    let words = target.label();
    let pill = row()
        .px(8.0)
        .h(24.0)
        .radius(6.0)
        .items_center()
        .fill(look.title)
        .child(text(words).font(TINY_MEDIUM).color(look.panel));
    drawn.push(
        placed(boxed(zone, inner))
            .key("layout-drop")
            .role("status")
            .label(words)
            .radius(6.0)
            .border(1.0, look.title)
            .center()
            .child(pill),
    );
}

fn chips(look: &Look, main: &Main) -> El {
    let chips = PaneKind::ALL.map(|kind| chip(look, kind));
    let hint = if main.layout_editor.chip.is_some() {
        "Edges extend"
    } else {
        "Drag dividers to resize"
    };
    row()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(text("Drag in").font(TINY).color(look.faint))
        .children(chips)
        .child(el().grow(1.0))
        .child(text(hint).font(TINY).color(look.faint))
}

fn chip(look: &Look, kind: PaneKind) -> El {
    let name = kind.label();
    row()
        .key(format!("layout-chip-{}", name.to_lowercase()))
        .h(26.0)
        .px(9.0)
        .gap(6.0)
        .radius(7.0)
        .border(1.0, look.line)
        .items_center()
        .role("button")
        .focusable(true)
        .label(name)
        .help("Drag onto the layout, or click to add it on the right")
        .cursor(Cursor::Grab)
        .hover_fill(look.hover)
        .child(icon(sign(kind), 12.0).color(look.muted))
        .child(text(name).font(TINY).color(look.text))
        .on_press(move |app: &mut App| with(app, |main| main.add_template_pane(kind)))
        .click_slop(SLOP)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            with(app, |main| match drag.phase {
                Phase::Down => {}
                Phase::Move => {
                    let far = drag.dx.abs() > SLOP || drag.dy.abs() > SLOP;
                    if far || main.layout_editor.chip.is_some() {
                        let [x, y] = drag.window_point();
                        main.carry_pane_kind(kind, [x, y]);
                    }
                }
                Phase::Up => main.drop_pane_kind(!drag.cancelled()),
            });
        })
}

/// The kind that hangs on the pointer, a little askew.
fn ghost(look: &Look, main: &Main, chip: Chip) -> El {
    let [left, top, ..] = main.layout_editor.canvas;
    row()
        .absolute(
            chip.point[0] - left + CARD_PADDING[0] + 8.0,
            chip.point[1] - top + CARD_PADDING[1] + 8.0,
        )
        .h(26.0)
        .px(9.0)
        .gap(6.0)
        .radius(7.0)
        .items_center()
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .rotate((-2.0_f32).to_radians())
        .child(icon(sign(chip.kind), 12.0).color(look.muted))
        .child(text(chip.kind.label()).font(TINY).color(look.text))
}

/// A pane's menu: what kind it is, how far it reaches, how large it is, split and remove.
fn menu(look: &Look, main: &Main, template: &Template, path: Path, layer: &mut Vec<El>) {
    let Some(pane) = template.pane(path).copied() else {
        return;
    };
    let only_chat = template.is_only_chat(path);
    let section = |name: &str, inside: El| {
        col()
            .gap(6.0)
            .padding(6.0)
            .child(text(name.to_owned()).font(TINY).color(look.faint))
            .child(inside)
    };
    let kinds = PaneKind::ALL.map(|kind| {
        let off = only_chat && kind != PaneKind::Chat;
        let on = kind == pane.kind;
        let button = el()
            .key(format!("layout-kind-{}", kind.label().to_lowercase()))
            .grow(1.0)
            .h(28.0)
            .radius(6.0)
            .center()
            .role("button")
            .focusable(!off)
            .label(kind.label())
            .help(kind.label())
            .checked(on)
            .child(icon(sign(kind), 14.0).color(if off { look.faint } else { look.text }));
        let button = if on { button.fill(look.hover) } else { button };
        if off {
            button.disabled(true)
        } else {
            button
                .hover_fill(look.hover)
                .on_press(move |app: &mut App| with(app, |main| main.set_pane_kind(kind)))
        }
    });
    let kinds = section("Pane", row().gap(2.0).children(kinds));
    let spans = template.can_span(path).then(|| {
        let at = usize::from(pane.span == Span::Full);
        let spans = SegmentedControl::new(&["Under chat", "Full width"], Some(at))
            .label("Pane span")
            .segment_key(0, "layout-span-column")
            .segment_key(1, "layout-span-full")
            .on_pick(|app: &mut App, chosen, _: &mut Tx| {
                let span = if chosen == 1 {
                    Span::Full
                } else {
                    Span::Column
                };
                with(app, |main| main.set_pane_span(span));
            })
            .build(&look.kit);
        section("Spans", spans)
    });
    let size = template.measure(path).map(|(axis, share)| {
        let (name, label) = match axis {
            Axis::Height => ("Height", "Pane height"),
            Axis::Width => ("Width", "Column width"),
        };
        let said = percent(share);
        let slider = Slider::new("layout-size", (share * 100.0).round() as f32)
            .range(15.0..=85.0)
            .step(1.0)
            .label(label)
            .hide_label()
            .width(176.0)
            .value_text(said.clone())
            .on_change(|app: &mut App, value: f32, done: bool| {
                with(app, |main| {
                    main.set_pane_size(f64::from(value) / 100.0, done)
                });
            })
            .build(&look.kit);
        let said = el().w(36.0).child(text(said).font(TINY).color(look.text));
        section(
            name,
            row().gap(8.0).items_center().child(slider).child(said),
        )
    });
    let action = |sign: &'static Icon,
                  words: &str,
                  key: &'static str,
                  shortcut: Option<String>,
                  danger: bool,
                  act: Option<fn(&mut Main)>| {
        let ink = if act.is_none() {
            look.faint
        } else if danger {
            look.failed
        } else {
            look.text
        };
        let line = row()
            .key(key)
            .h(30.0)
            .px(8.0)
            .gap(8.0)
            .radius(6.0)
            .items_center()
            .role("button")
            .focusable(act.is_some())
            .label(words)
            .child(icon(sign, 14.0).color(ink))
            .child(text(words.to_owned()).font(TINY).color(ink).grow(1.0))
            .children(shortcut.map(|keys| text(keys).font(TINY).color(look.faint)));
        match act {
            Some(act) => line
                .hover_fill(look.hover)
                .on_press(move |app: &mut App| with(app, act)),
            None => line.disabled(true),
        }
    };
    let removes = template.count() > 1 && !only_chat;
    let backspace = if cfg!(target_os = "macos") {
        "⌫"
    } else {
        "Backspace"
    };
    let body = col()
        .key("layout-menu")
        .gap(2.0)
        .child(kinds)
        .children(spans)
        .children(size)
        .child(el().h(1.0).fill(look.line))
        .child(action(
            &icons::COLUMNS,
            "Split right",
            "layout-split-right",
            keys_of(main, "layout.splitRight"),
            false,
            Some(|main| main.split_template_pane(Direction::Right)),
        ))
        .child(action(
            &icons::ROWS,
            "Split down",
            "layout-split-down",
            keys_of(main, "layout.splitDown"),
            false,
            Some(|main| main.split_template_pane(Direction::Down)),
        ))
        .child(action(
            &icons::TRASH,
            "Remove pane",
            "layout-remove",
            Some(backspace.to_owned()),
            true,
            removes.then_some(Main::remove_template_pane as fn(&mut Main)),
        ));
    Popover::new("layout-menu-popover")
        .anchor_key(pane_key(path))
        .label(format!("{} pane", pane.kind.label()))
        .placement(Placement::Bottom)
        .width(248.0)
        .padding(4.0)
        .open(true)
        .on_close(|app: &mut App| with(app, |main| main.choose_template_pane(None)))
        .on_key(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let gone = matches!(event.key, Key::Backspace | Key::Delete);
            if gone {
                with(app, Main::remove_template_pane);
            }
            gone
        })
        .child(body)
        .build_overlay(&look.kit, layer);
}
