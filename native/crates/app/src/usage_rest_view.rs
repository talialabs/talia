//! The dialog "Custom model prices" (`UsagePriceOverrides.tsx`).

use rune::{El, ScrollFade, Tx, col, el, row, text};
use rune_kit::{Menu, MenuItem, ScrollBar, ScrollBarStyle, TextInput};
use talia_native_client::usage::prices::{self, FIELDS, Target};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values::DIALOG_FADE;

use crate::app::usage_rest::{Editor, Outcome, Part, Row, Table};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::opened::opened;
use crate::sign_in_view::{alert, button, over_window};

const WIDE: f32 = 920.0;
const MODEL: f32 = 210.0;
const ALIAS: f32 = 160.0;
const RATE: f32 = 100.0;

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
                .child(apply_to(look, main, editor, &table, &mut layer))
                .child(el().grow(1.0))
                .child(text("USD / million tokens").font(TINY).color(look.muted)),
        )
        .child(grid(look, editor, &table, &names, window, &mut layer))
        .children((table.targets.len() > 1).then(|| {
            text("Mixed cells keep each environment’s rate until you edit them.")
                .font(TINY)
                .color(look.muted)
                .wrap()
        }))
        .children(table.targets.is_empty().then(|| {
            text("Select an environment to see and change its model prices.")
                .font(SMALL)
                .color(look.muted)
                .wrap()
        }))
        .child(
            text("Blank cache rates use the input price. Enter 0 for free tokens. A mapped model’s usage counts as the model it maps to.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        .children(said(look, editor))
        .child(footer(look, main, editor, &table));
    // In a narrow window "Add model price", which would have the keyboard, is out of sight.
    let first = { editor.rows().iter() }.find(|one| is_narrow(window) && !one.removed);
    let content = match first {
        Some(one) => {
            let part = if one.is_new { Part::Model } else { Part::Alias };
            let key = format!("price-{}-{part:?}", one.id);
            opened(content, key)
        }
        None => content,
    };
    let width = WIDE.min(window.0 - 32.0);
    let over = over_window(look, "usage-prices", width, Main::close_prices, content);
    // The lists lie over it: what scrolls in it would cut them.
    Some(over.children(layer))
}

/// The columns of the prices go on at the right, out of sight.
fn is_narrow(window: (f32, f32)) -> bool {
    window.0 < WIDE + 32.0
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
    let trigger = IconButton::new(&icons::CHEVRON_DOWN, words)
        .size(Square::Micro)
        .icon_size(12.0)
        .help(words)
        .build(look.paint())
        .key(format!("{key}-trigger"));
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

/// What each machine of the last save came to.
fn said(look: &Look, editor: &Editor) -> Option<El> {
    let all = editor.destinations();
    let line = |label: &str, outcome: &Outcome| {
        let words = if all.len() > 1 || outcome.failed() {
            format!("{label}: {}", outcome.words())
        } else {
            outcome.words().to_owned()
        };
        if outcome.failed() {
            alert(look, &words)
        } else {
            el().role("status")
                .label(words.clone())
                .child(text(words).font(TINY).color(look.muted))
        }
    };
    match all {
        [] => None,
        [one] => Some(line(&one.label, &one.outcome).key("prices-said").role(
            if one.outcome.failed() {
                "alert"
            } else {
                "status"
            },
        )),
        _ => Some(
            col()
                .key("prices-said")
                .role("status")
                .gap(2.0)
                .children(all.iter().map(|one| {
                    line(&one.label, &one.outcome).key(format!("prices-result:{}", one.id))
                })),
        ),
    }
}

/// "3 environments", or the one machine's name.
fn destination(editor: &Editor, main: &Main) -> String {
    let chosen: Vec<&str> = { editor.places().iter() }
        .filter(|one| editor.chosen(&one.id))
        .map(|one| one.target.label.as_str())
        .collect();
    match chosen.as_slice() {
        [] if editor.places().is_empty() => main.environment.clone(),
        [one] => (*one).to_owned(),
        all => format!("{} environments", all.len()),
    }
}

/// "Apply to": which machines the edits are written to. None when there is only one.
fn apply_to(look: &Look, main: &Main, editor: &Editor, table: &Table, layer: &mut Vec<El>) -> El {
    let all = editor.places();
    if all.len() < 2 {
        let why = table
            .targets
            .first()
            .and_then(|one| one.unavailable.clone());
        return row()
            .gap(8.0)
            .items_center()
            .child(text(main.environment.clone()).font(SMALL).color(look.muted))
            .children(why.map(|why| {
                text(why)
                    .key("prices-unavailable")
                    .font(TINY)
                    .color(look.failed)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0)
            }));
    }
    let every = all.iter().all(|one| editor.chosen(&one.id));
    let words = if every {
        "All environments".to_owned()
    } else {
        destination(editor, main)
    };
    let bound = editor.bound(&table.targets);
    let trigger = Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .disabled(bound)
        .help("Apply to")
        .build(look.paint())
        .key("prices-apply-trigger");
    let mut menu = Menu::new("prices-apply")
        .label("Apply to")
        .trigger(trigger)
        .open(editor.applying() && !bound)
        .item(
            MenuItem::new("All environments")
                .key("prices-apply-all")
                .checked(every)
                .on_select(move |app: &mut App| app.apply_prices_to_all(!every)),
        );
    for place in all {
        let id = place.id.clone();
        let mut item = MenuItem::new(place.target.label.clone())
            .key(format!("prices-apply-{id}"))
            .checked(editor.chosen(&id))
            .on_select(move |app: &mut App| app.toggle_price_place(&id));
        if let Some(why) = &place.target.unavailable {
            item = item.shortcut(why.clone());
        }
        menu = menu.item(item);
    }
    let shown = editor.applying();
    menu.on_toggle(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.show_price_places(!shown);
        }
    })
    .on_close(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.show_price_places(false);
        }
    })
    .build(&look.kit, layer)
}

fn footer(look: &Look, main: &Main, editor: &Editor, table: &Table) -> El {
    let saving = editor.saving();
    let failed = editor.failed();
    let changes = table
        .changed
        .then(|| format!("Changes apply to {}", destination(editor, main)));
    let buttons = row()
        .key("prices-acts")
        .max_w_full()
        .flex_wrap()
        .justify_end()
        .gap(8.0)
        .items_center()
        .child(button(
            look,
            "prices-close",
            "Close",
            Variant::Ghost,
            saving,
            Main::close_prices,
        ))
        .children(table.changed.then(|| {
            button(
                look,
                "prices-discard",
                if failed {
                    "Discard pending changes"
                } else {
                    "Discard changes"
                },
                Variant::Secondary,
                saving,
                Main::discard_prices,
            )
        }))
        .child(
            Button::new(if saving {
                "Saving…"
            } else if failed {
                "Retry failed saves"
            } else {
                "Save changes"
            })
            .variant(Variant::Default)
            .size(Size::Compact)
            .disabled(!(failed || table.may_save))
            .busy(saving)
            .build(look.paint())
            .on_press(App::save_prices)
            .key("prices-save"),
        );
    row()
        // By key: what is said above it must not move its buttons.
        .key("prices-buttons")
        .flex_wrap()
        .justify_end()
        .gap(8.0)
        .items_center()
        .children(changes.map(|words| {
            text(words)
                .font(TINY)
                .color(look.muted)
                .wrap()
                .grow(1.0)
                .shrink()
                // The buttons go under it before it is cut: it names the machine they save on.
                .flex_basis(160.0)
                .min_w(0.0)
        }))
        .child(buttons)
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
    let saving = editor.locked();
    let add = IconButton::new(&icons::PLUS, "Add model price")
        .icon_size(14.0)
        .help("Add model price")
        .unavailable(saving)
        .build(look.paint())
        .key("prices-add");
    let add = if saving {
        add
    } else {
        add.on_press(|app: &mut App, tx: &mut Tx| {
            // The new row's model is what is typed next.
            if let Some(id) = app.main_mut().and_then(Main::add_price_row) {
                tx.focus_when_shown(format!("price-{id}-{:?}", Part::Model), false);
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
            .child(text(words).font(SMALL).color(look.muted).wrap())
    });
    let rows: Vec<El> = editor
        .rows()
        .iter()
        .map(|one| line(look, editor, one, table, names, layer))
        .collect();
    let bar = ScrollBarStyle::native(look.muted, look.text);
    let bar = bar.inside().always_visible();
    // The bar of the columns lies under the last row, not on it.
    let under = if is_narrow(window) { 12.0 } else { 4.0 };
    let table = col()
        .key("prices-table")
        .role("table")
        .label("Custom model prices")
        .gap(6.0)
        // The last row's fields have their shadow inside what is scrolled.
        .pb(under)
        // In a very low window so much less that the buttons under it are in sight.
        .max_h((window.1 - 340.0).max((window.1 - 276.0).clamp(60.0, 120.0)))
        // In a narrow window the columns go on at the right: they fade there, and a bar says so.
        .scroll_xy()
        .scroll_fade(ScrollFade::feather(DIALOG_FADE))
        .scroll_margin(8.0)
        .child(head)
        .children(rows)
        .scroll_bars_xy_styled(bar, bar.horizontal());
    // Not among the columns: in a narrow window its middle would be out of sight.
    col().child(table).children(empty)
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
    let saving = editor.locked();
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
    let act = IconButton::new(sign, words.as_str())
        .icon_size(14.0)
        .help(words.as_str())
        .unavailable(saving)
        .build(look.paint())
        .key(format!("price-{}-act", one.id));
    let act = if saving {
        act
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
            .max_w(MODEL + ALIAS + 4.0 * RATE)
    });
    col()
        .key(format!("price-row-{}", one.id))
        .gap(2.0)
        .child(cells.child(act))
        .children(error)
}
