//! The style panel inside a marking's panel: upstream's controls, four groups that scroll.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{ColorPicker, Slider, TextInput};
use talia_native_client::browser_draw::styles::{FONTS, Field, OPACITY_STEPS, WEIGHTS};

use crate::app::browser_style::Panel;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, TINY, TINY_MEDIUM};

/// The button that unfolds the panel; none where no element is selected, as there is nothing whose
/// looks it could change.
pub fn toggle(look: &Look, main: &Main) -> Option<El> {
    let open = main.style_panel_open();
    let button = el()
        .key("browser-style-toggle")
        .role("button")
        .label("Adjust styles")
        .expanded(open)
        .focusable(true)
        .size(28.0, 26.0)
        .radius(7.0)
        .center()
        .fill(if open { look.hover } else { look.card })
        .hover_fill(look.hover)
        .child(icon(&icons::SLIDERS, 14.0).color(if open { look.text } else { look.muted }))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_style_panel();
            }
        });
    (main.marked_elements() > 0).then_some(button)
}

/// The controls; none while the panel is folded or nothing is selected.
pub fn panel(look: &Look, main: &Main) -> Option<El> {
    let panel = main.style_panel()?;
    let typography = [
        chips(look, panel, "Font", Field::Font, &FONTS),
        typed(look, panel, "Font size", Field::FontSize, "16", Some("px")),
        chips(look, panel, "Font weight", Field::Weight, &WEIGHTS),
        typed(
            look,
            panel,
            "Line height",
            Field::LineHeight,
            "normal / 1.4",
            None,
        ),
    ];
    let colours = [
        colour(look, main, panel, "Text color", Field::TextColor),
        colour(look, main, panel, "Background", Field::Background),
        opacity(look, panel),
    ];
    let borders = [
        typed(look, panel, "Radius", Field::Radius, "0", Some("px")),
        colour(look, main, panel, "Border color", Field::BorderColor),
        typed(
            look,
            panel,
            "Border width",
            Field::BorderWidth,
            "0",
            Some("px"),
        ),
    ];
    let sizing = [
        sides(look, main, panel),
        typed(look, panel, "Padding", Field::Padding, "0 0 0 0", None),
        typed(look, panel, "Margin", Field::Margin, "0 0 0 0", None),
        typed(look, panel, "Gap", Field::Gap, "0px", None),
    ];
    let section = |key: &'static str, rows: Vec<El>| {
        col()
            .key(key)
            .gap(4.0)
            .py(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .children(rows)
    };
    Some(
        col()
            .key("browser-style")
            .role("group")
            .label("Styles")
            .max_h(176.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(section("browser-style-text", typography.into()))
            .child(section("browser-style-colours", colours.into()))
            .child(section("browser-style-borders", borders.into()))
            .child(section("browser-style-sizing", sizing.into())),
    )
}

/// A name and its control beside it.
fn line(look: &Look, name: &'static str, control: El) -> El {
    row()
        .key(format!("browser-style-row-{name}"))
        .min_h(28.0)
        .gap(8.0)
        .items_center()
        .child(
            el().w(82.0)
                .child(text(name).font(TINY_MEDIUM).color(look.muted)),
        )
        // A column, so that a field takes the whole width.
        .child(col().grow(1.0).min_w(0.0).child(control))
}

/// One choice out of a few (upstream's two selects).
fn chips(
    look: &Look,
    panel: &Panel,
    name: &'static str,
    field: Field,
    all: &'static [&'static str],
) -> El {
    let current = panel.says(field);
    let chips = all.iter().map(|&value| {
        let on = value == current;
        el().key(format!("browser-style-{name}-{value}"))
            .role("button")
            .label(format!("{name} {value}"))
            .checked(on)
            .focusable(true)
            .h(22.0)
            .px(6.0)
            .center()
            .radius(6.0)
            .fill(if on { look.hover } else { look.card })
            .hover_fill(look.hover)
            .child(
                text(value)
                    .font(TINY)
                    .color(if on { look.text } else { look.muted }),
            )
            .on_press(move |app: &mut App| {
                // A choice that is already made changes nothing, as with a select.
                if let Some(main) = app.main_mut().filter(|_| !on) {
                    main.set_style(field, value);
                }
            })
    });
    line(look, name, row().flex_wrap().gap(3.0).children(chips))
}

fn field_of(app: &mut App, field: Field) -> &mut rune::TextEdit {
    let edit = match &mut app.screen {
        Screen::Main(main) => main.style_field_mut(field),
        Screen::Pairing(_) => None,
    };
    edit.unwrap_or(&mut app.nowhere)
}

fn input(panel: &Panel, name: &'static str, field: Field, hint: &str) -> TextInput {
    let number = matches!(
        field,
        Field::FontSize | Field::Radius | Field::BorderWidth | Field::Width | Field::Height
    );
    let input = TextInput::new(panel.edit(field))
        .label(name)
        .placeholder(hint)
        .width(None)
        .height(26.0)
        .text_style(TINY)
        .on_edit(move |app: &mut App| field_of(app, field))
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            match event.key {
                // As everywhere in the marking: it ends, and the page is as it was.
                Key::Escape => main.end_element_pick(),
                Key::Up if number => main.step_style(field, 1.0),
                Key::Down if number => main.step_style(field, -1.0),
                _ => return false,
            }
            true
        });
    let set = move |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.set_typed_style(field);
        }
    };
    // A number acts while it is typed; words when Return is pressed or the field is left.
    if number {
        input.on_change(set)
    } else {
        input.on_submit(set).on_blur(set)
    }
}

fn typed(
    look: &Look,
    panel: &Panel,
    name: &'static str,
    field: Field,
    hint: &str,
    unit: Option<&'static str>,
) -> El {
    let mut input = input(panel, name, field, hint);
    if let Some(unit) = unit {
        input = input.trailing(text(unit).font(TINY).color(look.muted));
    }
    let key = format!("browser-style-{name}");
    line(look, name, input.build(&look.kit).key(key))
}

/// A swatch that opens a picker, and the colour in words.
fn colour(look: &Look, main: &Main, panel: &Panel, name: &'static str, field: Field) -> El {
    let chosen = main.style_swatch(field);
    let open = main.style_picker() == Some(field);
    let swatch = el()
        .key(format!("browser-style-swatch-{name}"))
        .role("button")
        .label(format!("{name} picker"))
        .expanded(open)
        .focusable(true)
        .size(20.0, 20.0)
        .radius(5.0)
        .fill(chosen.to_color())
        .border(1.0, look.edge)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_style_picker(field);
            }
        });
    let words = input(panel, name, field, "")
        .build(&look.kit)
        .key(format!("browser-style-{name}"));
    let beside = row()
        .gap(6.0)
        .items_center()
        .child(swatch)
        .child(col().grow(1.0).min_w(0.0).child(words));
    let picker = open.then(|| {
        let pick = move |app: &mut App, colour, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pick_style_colour(field, colour);
            }
        };
        ColorPicker::new(chosen)
            .label(name)
            .size(220.0, 90.0)
            .on_change(pick)
            .on_commit(pick)
            .build(&look.kit)
            .key(format!("browser-style-picker-{name}"))
    });
    col()
        .key(format!("browser-style-colour-{name}"))
        .gap(4.0)
        .child(line(look, name, beside))
        .children(picker)
}

fn opacity(look: &Look, panel: &Panel) -> El {
    let steps = f32::from(OPACITY_STEPS);
    let value = panel.says(Field::Opacity).parse::<f32>().unwrap_or(1.0);
    let slider = Slider::new("browser-style-opacity", value.clamp(0.0, 1.0))
        .range(0.0..=1.0)
        .step(1.0 / steps)
        .label("Opacity")
        .hide_label()
        .width(200.0)
        .value_text(panel.says(Field::Opacity).to_owned())
        .on_change(move |app: &mut App, value: f32, _| {
            let step = (value * steps).round().clamp(0.0, steps);
            let value = f64::from(step) / f64::from(OPACITY_STEPS);
            if let Some(main) = app.main_mut() {
                main.set_style(Field::Opacity, &value.to_string());
            }
        })
        .build(&look.kit);
    line(look, "Opacity", slider)
}

/// Width and height, with the button that holds their ratio.
fn sides(look: &Look, main: &Main, panel: &Panel) -> El {
    let locked = main.style_ratio_locked();
    let lock = el()
        .key("browser-style-ratio")
        .role("button")
        .label("Lock aspect ratio")
        .help("Lock aspect ratio")
        .checked(locked)
        .focusable(true)
        .size(20.0, 40.0)
        .radius(5.0)
        .center()
        .fill(if locked { look.hover } else { look.card })
        .hover_fill(look.hover)
        .child(
            icon(if locked { &icons::LINK } else { &icons::UNLINK }, 13.0).color(if locked {
                look.text
            } else {
                look.muted
            }),
        )
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_style_ratio();
            }
        });
    col()
        .key("browser-style-sides")
        .gap(3.0)
        .child(typed(
            look,
            panel,
            "Width",
            Field::Width,
            "auto",
            Some("px"),
        ))
        .child(typed(
            look,
            panel,
            "Height",
            Field::Height,
            "auto",
            Some("px"),
        ))
        .child(row().justify_end().child(lock))
}
