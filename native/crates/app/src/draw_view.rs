//! Drawing on a picture, in the viewer (`ImageAnnotationOverlay`): the tools in its bar, the
//! picture with its marks, and the keys.

use rune::{
    Color, Drag, El, Icon, Key, KeyEvent, LineCap, Phase, Shape, SurfaceFit, Tx, canvas, col, el,
    hex, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, TextInput};

use crate::app::drawing::{COLORS, Drawing};
use crate::app::viewer::Open;
use crate::app::{App, Main};
use crate::draw::{self, Mark, Tool};
use crate::icons;
use crate::look::{Look, TINY_MEDIUM};

const DONE: &str = "done-drawing";

const TOOLS: [(Tool, &str, &str, &str, &Icon); 4] = [
    (
        Tool::Draw,
        "tool-draw",
        "Draw freehand (D)",
        "Draw",
        &icons::PENCIL,
    ),
    (
        Tool::Arrow,
        "tool-arrow",
        "Draw an arrow (A)",
        "Arrow",
        &icons::ARROW_UP_RIGHT,
    ),
    (
        Tool::Text,
        "tool-text",
        "Add a text label (T)",
        "Text",
        &icons::TYPE,
    ),
    (
        Tool::Erase,
        "tool-erase",
        "Erase a stroke (E)",
        "Erase",
        &icons::ERASER,
    ),
];

fn act(change: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            change(main);
        }
    }
}

fn swatch(rgb: [u8; 3], or: Color) -> Color {
    let [red, green, blue] = rgb;
    hex(&format!("#{red:02x}{green:02x}{blue:02x}")).unwrap_or(or)
}

/// The theme's colour to draw with.
fn theme(look: &Look) -> [u8; 3] {
    let written = look.link.hex();
    let part = |at: usize| {
        written
            .get(at..at + 2)
            .and_then(|two| u8::from_str_radix(two, 16).ok())
            .unwrap_or_default()
    };
    [part(1), part(3), part(5)]
}

/// The drawing tools, undo, the colours, Cancel and Done, for the viewer's bar.
pub fn tools(look: &Look, drawing: &Drawing) -> Vec<El> {
    let tools = TOOLS.map(|(tool, key, label, words, sign)| {
        let on = drawing.tool == tool;
        row()
            .key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .help(label)
            .checked(on)
            .h(28.0)
            .px(8.0)
            .gap(5.0)
            .items_center()
            .radius(8.0)
            .fill(if on { look.hover } else { Color::TRANSPARENT })
            .hover_fill(look.hover)
            .child(icon(sign, 14.0).color(if on { look.text } else { look.muted }))
            .child(
                text(words)
                    .font(TINY_MEDIUM)
                    .color(if on { look.text } else { look.muted }),
            )
            .on_press(act(move |main| main.drawing_tool(tool)))
    });
    let undo = el()
        .key("undo-drawing")
        .role("button")
        .focusable(true)
        .label("Undo")
        .help("Undo")
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::UNDO, 14.0).color(look.muted));
    let undo = if drawing.can_undo() {
        undo.on_press(act(Main::undo_drawing))
    } else {
        undo.aria_disabled(true).opacity(0.4).focusable(false)
    };
    let names = std::iter::once(("Theme color", theme(look))).chain(COLORS);
    let colors = names.enumerate().map(|(index, (name, rgb))| {
        let on = drawing.color == index;
        el().key(format!("color-{index}"))
            .role("radio")
            .focusable(true)
            .label(name)
            .help(name)
            .checked(on)
            .size(24.0, 24.0)
            .radius(12.0)
            .center()
            .border(2.0, if on { look.text } else { Color::TRANSPARENT })
            .child(
                el().size(14.0, 14.0)
                    .radius(7.0)
                    .fill(swatch(rgb, look.link))
                    .border(1.0, look.edge),
            )
            .on_press(act(move |main| main.drawing_color(index)))
    });
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(act(Main::cancel_drawing))
        .build(&look.kit)
        .key("cancel-drawing");
    let done = Button::new("Done")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .on_press(act(Main::finish_drawing))
        .build(&look.kit)
        .key(DONE)
        // Return is Done, wherever in the dialog the keyboard is.
        .default_button()
        .autofocus();
    vec![
        row()
            .key("drawing-tools")
            .role("group")
            .label("Drawing tool")
            .gap(2.0)
            .children(tools),
        undo,
        row()
            .key("stroke-colors")
            .role("radiogroup")
            .label("Stroke color")
            .children(colors),
        cancel,
        done,
    ]
}

/// The lines of a mark, over a picture that is shown with `scale` points to a pixel.
fn painted(shape: Shape, mark: &Mark, scale: f32) -> Shape {
    let at = |[x, y]: [f32; 2]| [x * scale, y * scale];
    let line = |shape: Shape, points: &[[f32; 2]], width: f32, color: Color| {
        { points.windows(2) }.fold(shape, |shape, two| {
            shape.line(at(two[0]), at(two[1]), width * scale, LineCap::Round, color)
        })
    };
    match mark {
        Mark::Stroke {
            points,
            width,
            color,
        } => line(shape, points, *width, swatch(*color, Color::WHITE)),
        Mark::Arrow {
            from,
            tip,
            head,
            width,
            color,
        } => {
            let color = swatch(*color, Color::WHITE);
            let shaft = line(shape, &[*from, *tip], *width, color);
            line(shaft, &[head[0], *tip, head[1]], *width, color)
        }
        Mark::Label { .. } => shape,
    }
}

/// A label's words where they will be painted.
fn written(mark: &Mark, scale: f32) -> Option<El> {
    let Mark::Label {
        at,
        size,
        color,
        light_outline,
        words,
    } = mark
    else {
        return None;
    };
    let behind = if *light_outline {
        Color::WHITE.alpha(0.85)
    } else {
        Color::BLACK.alpha(0.6)
    };
    let font = rune::TextStyle::new(size * scale, 600.0).lh(size * scale * 1.2);
    let one = |x: f32, y: f32, color: Color| {
        text(words.as_str())
            .font(font)
            .color(color)
            .absolute(at[0] * scale + x, at[1] * scale + y)
    };
    Some(
        el().absolute(0.0, 0.0)
            .children(
                [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)].map(|(x, y)| one(x, y, behind)),
            )
            .child(one(0.0, 0.0, swatch(*color, Color::WHITE))),
    )
}

/// The picture as large as the room lets it be, with the marks, taking the pointer.
pub fn stage(look: &Look, open: &Open, drawing: &Drawing) -> El {
    let room = col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .center()
        .on_press(|_: &mut App| {})
        .on_layout(|app: &mut App, rect: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                main.drawing_area(rect[2], rect[3]);
            }
        });
    let (Some(full), Some([wide, high])) = (&open.tile().full, drawing.area) else {
        return room;
    };
    let (width, height) = full.shown.natural;
    let scale = (wide / width).min(high / height).min(1.0);
    if scale <= 0.0 {
        return room;
    }
    let color = theme(look);
    let active = drawing.active_mark([width, height], scale, color);
    let marks = drawing.marks.iter().chain(active.as_ref());
    let shape = marks
        .clone()
        .fold(Shape::new(), |shape, mark| painted(shape, mark, scale));
    let labels = marks.filter_map(|mark| written(mark, scale));
    let surface = el()
        .key("drawing-surface")
        .role("img")
        .label(format!("Draw on {}", open.entry().name))
        .size(width * scale, height * scale)
        .pixels_fit(&full.shown.pixels, SurfaceFit::Fit)
        .cursor(match drawing.tool {
            Tool::Draw | Tool::Arrow => rune::Cursor::Crosshair,
            Tool::Text => rune::Cursor::Text,
            Tool::Erase => rune::Cursor::Pointer,
        })
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                // The keyboard stays in the bar. When the pointer lets go: the press itself takes
                // it to what was pressed.
                let typed = main.drawing().is_some_and(|one| one.tool == Tool::Text);
                if drag.phase == Phase::Up && !typed {
                    tx.focus(DONE, false);
                }
                let point = [drag.x / scale, drag.y / scale];
                main.draw_pointer(drag.phase, point, scale, color);
            }
        })
        .child(
            canvas(shape)
                .absolute(0.0, 0.0)
                .size(width * scale, height * scale),
        )
        .children(labels)
        .children(input(look, drawing, scale, [width * scale, height * scale]));
    room.child(surface)
}

/// The field the words of a label are typed in, by where it was put.
fn input(look: &Look, drawing: &Drawing, scale: f32, shown: [f32; 2]) -> Option<El> {
    const WIDE: f32 = 192.0;
    let label = drawing.label.as_ref()?;
    let [x, y] = [label.at[0] * scale, label.at[1] * scale];
    let under = draw::LABEL * 1.4;
    let top = if y > shown[1] / 2.0 {
        (y - 36.0).max(0.0)
    } else {
        y + under
    };
    let field = TextInput::new(&label.input)
        .label("Text label")
        .placeholder("Text label")
        .width(None)
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.finish_label();
                tx.focus(DONE, false);
            }
        })
        .on_edit(|app: &mut App| match &mut app.screen {
            crate::app::Screen::Main(main) => match main.label_input() {
                Some(text) => text,
                None => &mut app.nowhere,
            },
            crate::app::Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key("label-input")
        .autofocus();
    Some(
        col()
            .absolute(x.min(shown[0] - WIDE).max(0.0), top)
            .w(WIDE)
            .radius(8.0)
            .fill(look.panel)
            .child(field),
    )
}

/// Escape ends the label, then the drawing; the tools have letters.
pub fn keys(main: &mut Main, event: &KeyEvent) -> bool {
    let typing = main
        .drawing()
        .is_some_and(|drawing| drawing.label.is_some());
    if event.key == Key::Escape {
        return main.escape_drawing();
    }
    if typing {
        return false;
    }
    let primary = event.mods.cmd || event.mods.ctrl;
    match &event.key {
        Key::Text(letter) if primary && letter.eq_ignore_ascii_case("z") => main.undo_drawing(),
        _ if primary || event.mods.alt || event.mods.shift => return false,
        Key::Text(letter) => match letter.to_ascii_lowercase().as_str() {
            "d" => main.drawing_tool(Tool::Draw),
            "a" => main.drawing_tool(Tool::Arrow),
            "t" => main.drawing_tool(Tool::Text),
            "e" => main.drawing_tool(Tool::Erase),
            _ => return false,
        },
        _ => return false,
    }
    true
}
