//! The style panel inside a marking's panel: upstream's controls, four groups that scroll, and the
//! lists of its two selects, which are drawn over everything.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{
    ColorPicker, ScrollBar, ScrollBarStyle, Select, SelectAppearance, SelectOption, Slider,
    TextInput,
};
use talia_native_client::browser_draw::CHANGES_MAX;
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
        .help("Adjust styles")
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

/// What does not go along, said whether the controls are unfolded or not.
pub fn too_many(look: &Look, main: &Main) -> Option<El> {
    main.too_many_style_changes().then(|| {
        let words = format!("Only the first {CHANGES_MAX} style changes go with the message.");
        el().key("browser-style-too-many")
            .role("status")
            .label(words.clone())
            .child(text(words).font(TINY).color(look.muted).wrap())
    })
}

/// The controls; none while the panel is folded or nothing is selected.
pub fn panel(look: &Look, main: &Main) -> Option<El> {
    let panel = main.style_panel()?;
    let typography = [
        choice(look, main, panel, "Font", Field::Font),
        typed(look, panel, "Font size", Field::FontSize, "16", Some("px")),
        choice(look, main, panel, "Font weight", Field::Weight),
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
    // A line between two groups only: one above the first reads as a row that is cut off.
    let section = |key: &'static str, rows: Vec<El>| {
        let line = if key == "browser-style-text" {
            0.0
        } else {
            1.0
        };
        col()
            .key(key)
            .gap(4.0)
            .py(8.0)
            .border_sides([line, 0.0, 0.0, 0.0], look.line)
            .children(rows)
    };
    Some(
        col()
            .key("browser-style")
            .role("group")
            .label("Styles")
            .max_h(176.0)
            .shrink()
            .min_h(0.0)
            .pr(12.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(section("browser-style-text", typography.into()))
            .child(section("browser-style-colours", colours.into()))
            .child(section("browser-style-borders", borders.into()))
            .child(section("browser-style-sizing", sizing.into()))
            // There for as long as something is out of sight, whatever the system is set to.
            .scroll_bar_styled(
                ScrollBarStyle::native(look.muted, look.text)
                    .inside()
                    .always_visible(),
            ),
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

/// One of upstream's two selects.
fn select(main: &Main, panel: &Panel, name: &'static str, field: Field) -> Select {
    let (key, all): (_, &[&str]) = match field {
        Field::Font => ("browser-style-font", &FONTS),
        _ => ("browser-style-weight", &WEIGHTS),
    };
    let options = all.iter().map(|&value| SelectOption::new(value, value));
    Select::options(key, options)
        .label(name)
        .appearance(SelectAppearance::Field)
        .fill()
        .current(Some(panel.says(field)))
        .open(main.style_list() == Some(field))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_style_list(field);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_style_list();
            }
        })
        .on_choose(move |app: &mut App, value, _| {
            let Some(main) = app.main_mut() else { return };
            main.close_style_list();
            // A choice that is already made changes nothing.
            if (main.style_panel()).is_some_and(|panel| panel.says(field) != value) {
                main.set_style(field, value);
            }
        })
}

fn choice(look: &Look, main: &Main, panel: &Panel, name: &'static str, field: Field) -> El {
    line(
        look,
        name,
        select(main, panel, name, field).build_trigger(&look.kit),
    )
}

/// The lists of the selects, over everything.
pub fn menus(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    // This is asked for every pane, and the panel is the window's: only the pane that is marked
    // has its lists, and none has them once the marking has ended.
    if !main.mark_selects() {
        return;
    }
    let Some(panel) = main.style_panel() else {
        return;
    };
    let look = app.look(dark);
    select(main, panel, "Font", Field::Font).build_overlay(&look.kit, layer);
    select(main, panel, "Font weight", Field::Weight).build_overlay(&look.kit, layer);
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
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            match event.key {
                // As everywhere in the marking: it ends, and the page is as it was.
                Key::Escape => {
                    main.end_element_pick();
                    crate::browser_mark_view::keys_back(main, tx);
                }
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
    #[expect(clippy::cast_possible_truncation, reason = "between none and all")]
    let alpha = main.style_alpha(field).map(|alpha| alpha as f32);
    let open = main.style_picker() == Some(field);
    let swatch = el()
        .key(format!("browser-style-swatch-{name}"))
        .role("button")
        .label(format!("{name} picker"))
        .help(format!("{name} picker"))
        .expanded(open)
        .focusable(true)
        .size(20.0, 20.0)
        .radius(5.0)
        .fill(chosen.to_color().alpha(alpha.unwrap_or(0.0)))
        .border(1.0, look.edge)
        .center()
        // A colour that is not there, and one that cannot be shown, do not pass for white.
        .children(match alpha {
            None => Some(text("?").font(TINY).color(look.muted)),
            Some(0.0) => Some(icon(&icons::CIRCLE_SLASH, 14.0).color(look.muted)),
            Some(_) => None,
        })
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
        let keep = move |app: &mut App, colour, tx: &mut Tx| {
            pick(app, colour, tx);
            if let Some(main) = app.main_mut() {
                main.keep_style_colour();
            }
        };
        let cancel = move |app: &mut App, _, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.cancel_style_colour(field);
            }
        };
        ColorPicker::new(chosen)
            .label(name)
            .size(220.0, 90.0)
            .on_change(pick)
            .on_commit(keep)
            .on_cancel(cancel)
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
