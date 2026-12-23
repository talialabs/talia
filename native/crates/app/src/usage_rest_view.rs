//! The dialog "Custom model prices" (`UsagePriceOverrides.tsx`).

use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{ButtonVariant, Menu, MenuItem, TextInput};
use talia_native_client::usage::prices::{self, FIELDS, Target};

use crate::app::usage_rest::{Editor, Part, Row, Said, Table};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::sign_in_view::{alert, button, over_window};

const MODEL: f32 = 210.0;
const ALIAS: f32 = 160.0;
const RATE: f32 = 100.0;
const ACT: f32 = 28.0;

pub fn dialog(app: &App, look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let names = Names {
        all: app.usage_model_names(),
    };
    let mut layer = Vec::new();
    let editor = main.prices_editor()?;
    let table = main.price_table()?;
    let content = col()
        .key("prices-content")
        .gap(12.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Custom model prices")
                        .role("heading")
                        .font(TITLE)
                        .color(look.title),
                )
                .child(
                    text("Prices and mappings apply to all past and future usage on the environments you select.")
                        .font(SMALL)
                        .color(look.muted)
                        .wrap(),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(text("Apply to").font(SMALL_MEDIUM).color(look.text))
                .child(text(main.environment.as_str()).font(SMALL).color(look.muted).truncate())
                .children(table.targets.iter().filter_map(|one| {
                    let why = one.unavailable.as_deref()?;
                    Some(text(why).key("prices-unavailable").font(TINY).color(look.failed))
                }))
                .child(el().grow(1.0))
                .child(text("USD / million tokens").font(TINY).color(look.muted)),
        )
        .child(grid(look, editor, &table, &names, window, &mut layer))
        .child(
            text("Blank cache rates use the input price. Enter 0 for free tokens. A mapped model’s usage counts as the model it maps to.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        .children(said(look, main, editor))
        .child(footer(look, main, editor, &table))
        .children(layer);
    let width = 920.0_f32.min(window.0 - 32.0);
    Some(over_window(
        look,
        "usage-prices",
        width,
        Main::close_prices,
        content,
    ))
}

/// The model names the fields offer (the `datalist`s of `UsagePriceOverrides.tsx`).
struct Names {
    /// Every model the chosen machines know.
    all: Vec<String>,
}

/// At most so many are listed; typing narrows them.
const LISTED: usize = 12;

impl Names {
    /// The names for one field, narrowed by what it holds: a new row's model is one without a
    /// row, and a model is mapped to one that is not mapped itself.
    fn of(&self, targets: &[Target], part: Part, typed: &str) -> Vec<&str> {
        let custom = |model: &str| targets.iter().any(|one| one.models().contains(model));
        let aliased = |model: &str| {
            !targets.is_empty() && { targets.iter() }
                .all(|one| { one.aliases.as_ref() }.is_some_and(|all| all.get(model).is_some()))
        };
        let typed = typed.trim().to_lowercase();
        { self.all.iter() }
            .map(String::as_str)
            .filter(|&name| match part {
                Part::Model => !custom(name),
                _ => !aliased(name),
            })
            .filter(|name| {
                let name = name.to_lowercase();
                name != typed && name.contains(&typed)
            })
            .take(LISTED)
            .collect()
    }
}

/// A field with the list of names beside it, when there are any.
fn offering(
    look: &Look,
    editor: &Editor,
    one: &Row,
    part: Part,
    names: Vec<&str>,
    field: El,
    layer: &mut Vec<El>,
) -> El {
    // The field stands at the same place in the tree with a list and without one.
    let cell = row()
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(field));
    if names.is_empty() {
        return cell;
    }
    let id = one.id.clone();
    let key = format!("price-{id}-{part:?}-names");
    let words = if part == Part::Model {
        "Model names"
    } else {
        "Models to map to"
    };
    let trigger = el()
        .key(format!("{key}-trigger"))
        .size(20.0, ACT)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .label(words)
        .help(words)
        .hover_fill(look.hover)
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.faint));
    let open = editor.suggesting(&id, part);
    let mut menu = Menu::new(key.clone())
        .label(words)
        .trigger(trigger)
        .open(open);
    for name in names {
        let (id, taken) = (id.clone(), name.to_owned());
        menu = menu.item(MenuItem::new(name).key(format!("{key}-{name}")).on_select(
            move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.take_price_name(&id, part, &taken);
                }
            },
        ));
    }
    let toggled = id.clone();
    let trigger = menu
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                let open = { main.prices_editor() }
                    .is_some_and(|editor| editor.suggesting(&toggled, part));
                main.suggest_price_names((!open).then_some((toggled.as_str(), part)));
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.suggest_price_names(None);
            }
        })
        .build(&look.kit, layer);
    cell.child(trigger)
}

fn said(look: &Look, main: &Main, editor: &Editor) -> Option<El> {
    let words = match editor.said() {
        _ if editor.saving() => text("Saving…").font(TINY).color(look.muted),
        Some(Said::Saved) => text("Saved").font(TINY).color(look.muted),
        Some(Said::Failed(why)) => {
            return Some(alert(look, &format!("{}: {why}", main.environment)).key("prices-said"));
        }
        None => return None,
    };
    Some(words.key("prices-said").role("status"))
}

fn footer(look: &Look, main: &Main, editor: &Editor, table: &Table) -> El {
    let saving = editor.saving();
    let changes = table
        .changed
        .then(|| format!("Changes apply to {}", main.environment));
    row()
        // By key: what is said above it must not move its buttons.
        .key("prices-buttons")
        .gap(8.0)
        .items_center()
        .children(changes.map(|words| text(words).font(TINY).color(look.muted)))
        .child(el().grow(1.0))
        .child(button(
            look,
            "prices-close",
            "Close",
            ButtonVariant::Ghost,
            saving,
            Main::close_prices,
        ))
        .children(table.changed.then(|| {
            button(
                look,
                "prices-discard",
                "Discard changes",
                ButtonVariant::Neutral,
                saving,
                Main::discard_prices,
            )
        }))
        .child(
            rune_kit::Button::new(if saving { "Saving…" } else { "Save changes" })
                .variant(ButtonVariant::Contrast)
                .disabled(!table.may_save)
                .on_press(|app: &mut App| {
                    let now = app.time();
                    if let Some(main) = app.main_mut() {
                        main.save_prices(now);
                    }
                })
                .build(&look.kit)
                .key("prices-save"),
        )
}

fn heading(look: &Look, words: &str, width: f32) -> El {
    el().w(width)
        .child(text(words).font(TINY).color(look.muted))
}

fn grid(
    look: &Look,
    editor: &Editor,
    table: &Table,
    names: &Names,
    window: (f32, f32),
    layer: &mut Vec<El>,
) -> El {
    let saving = editor.saving();
    let add = el()
        .key("prices-add")
        .size(ACT, ACT)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Add model price")
        .help("Add model price")
        .hover_fill(look.hover)
        .child(icon(&icons::PLUS, 14.0).color(look.muted));
    let add = if saving {
        add.aria_disabled(true).opacity(0.4)
    } else {
        add.on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.add_price_row();
            }
        })
    };
    let head = row()
        .gap(8.0)
        .items_center()
        .child(heading(look, "Model ID", MODEL))
        .child(heading(look, "Map to", ALIAS))
        .children(FIELDS.iter().map(|field| heading(look, field.1, RATE)))
        .child(add);
    let empty = editor.rows().is_empty().then(|| {
        let words = if table.targets.iter().any(|one| one.prices.is_none()) {
            "Some environment prices are unavailable."
        } else {
            "No custom prices or mappings. Add a row to set one."
        };
        el().py(20.0)
            .center()
            .child(text(words).font(SMALL).color(look.muted))
    });
    let rows: Vec<El> = editor
        .rows()
        .iter()
        .map(|one| line(look, editor, one, table, names, layer))
        .collect();
    col()
        .key("prices-table")
        .role("table")
        .label("Custom model prices")
        .gap(6.0)
        // The last row's fields have their shadow inside what is scrolled.
        .pb(4.0)
        .max_h((window.1 - 340.0).max(120.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(head)
        .children(empty)
        .children(rows)
}

fn field(
    look: &Look,
    one: &Row,
    part: Part,
    label: String,
    placeholder: &str,
    read_only: bool,
) -> El {
    let id = one.id.clone();
    let typed = one.id.clone();
    TextInput::new(one.field(part))
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .read_only(read_only)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.price_typed(&typed, part);
            }
        })
        .on_edit(move |app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.price_field(&id, part) {
                Some(text) => text,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key(format!("price-{}-{part:?}", one.id))
}

fn line(
    look: &Look,
    editor: &Editor,
    one: &Row,
    table: &Table,
    names: &Names,
    layer: &mut Vec<El>,
) -> El {
    let saving = editor.saving();
    let model = one.model();
    let named = if model.is_empty() { "new model" } else { model };
    let targets: &[Target] = &table.targets;
    let model_cell = if one.is_new {
        let input = field(
            look,
            one,
            Part::Model,
            "New model ID".to_owned(),
            "Model ID",
            saving,
        );
        let offered = if saving {
            Vec::new()
        } else {
            names.of(targets, Part::Model, &one.field(Part::Model).text)
        };
        offering(look, editor, one, Part::Model, offered, input, layer)
    } else {
        text(model)
            .font(SMALL)
            .color(if one.removed { look.faint } else { look.text })
            .wrap()
    };
    let cells = row()
        .gap(8.0)
        .items_center()
        .child(el().w(MODEL).child(model_cell));
    let cells = if one.removed {
        cells.child(
            el().w(ALIAS + 4.0 * RATE + 4.0 * 8.0).child(
                text("Automatic pricing after saving")
                    .font(SMALL)
                    .color(look.muted),
            ),
        )
    } else {
        let alias_cell = prices::alias_cell(targets, model);
        let placeholder = if one.is_new {
            "Optional"
        } else {
            alias_cell.placeholder
        };
        let unmapped = alias_cell.placeholder == "Unavailable";
        let alias = field(
            look,
            one,
            Part::Alias,
            format!("Map {named} to model"),
            placeholder,
            saving || unmapped,
        );
        let offered = if saving || unmapped {
            Vec::new()
        } else {
            names.of(targets, Part::Alias, &one.field(Part::Alias).text)
        };
        let alias = offering(look, editor, one, Part::Alias, offered, alias, layer);
        let cells = cells.child(el().w(ALIAS).child(alias));
        let mapped = one.field(Part::Alias).text.trim();
        if mapped.is_empty() {
            cells.children((0..4).map(|at| {
                let cell = prices::cell(targets, model, at);
                let placeholder = match (one.is_new, FIELDS[at].2) {
                    (true, true) => "Input rate",
                    (true, false) => "0.00",
                    (false, _) => cell.placeholder,
                };
                let label = format!("{} price for {named}", FIELDS[at].1);
                el().w(RATE)
                    .child(field(look, one, Part::Rate(at), label, placeholder, saving))
            }))
        } else {
            cells.child(
                el().w(4.0 * RATE + 3.0 * 8.0).child(
                    text(format!("Counted as {mapped}"))
                        .font(SMALL)
                        .color(look.muted)
                        .truncate(),
                ),
            )
        }
    };
    let (words, sign) = if one.is_new {
        ("Remove new model".to_owned(), &icons::CLOSE)
    } else if one.removed {
        (format!("Undo reset for {named}"), &icons::UNDO)
    } else {
        (
            format!("Reset price for {named} to automatic"),
            &icons::RESET,
        )
    };
    let act = el()
        .key(format!("price-{}-act", one.id))
        .size(ACT, ACT)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label(words.as_str())
        .help(words.as_str())
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted));
    let act = if saving {
        act.aria_disabled(true).opacity(0.4)
    } else {
        let id = one.id.clone();
        act.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.remove_price_row(&id);
            }
        })
    };
    let error = table.errors.get(&one.id).map(|error| {
        let color = if error.incomplete {
            look.muted
        } else {
            look.failed
        };
        text(error.message.as_str())
            .role("alert")
            .font(TINY)
            .color(color)
            .wrap()
    });
    col()
        .key(format!("price-row-{}", one.id))
        .gap(2.0)
        .child(cells.child(act))
        .children(error)
}
