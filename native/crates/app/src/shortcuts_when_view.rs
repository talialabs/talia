//! The menus of a binding's "when" condition, under its field (`WhenExpressionBuilder`): what is
//! drawn. The field's text is the condition; see `talia_native_client::shortcuts::when`.

use rune::{El, Key, KeyEvent, Tx, col, icon, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::shortcuts::When;
use talia_native_client::shortcuts::page;
use talia_native_client::shortcuts::when::{self, Change, Join, Part};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use crate::app::shortcuts::settings::Edit;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, TINY};

/// The field has the keyboard again when what was pressed is gone.
const FIELD: &str = "keybinding-when";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn press(app: &mut App, path: &[usize], change: &Change) {
    act(app, |main| {
        main.change_condition(|node| node.and_then(|node| when::changed(node, path, change)));
    });
}

fn button(look: &Look, words: &str, variant: Variant) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Micro)
        .build(look.paint())
}

fn adds(look: &Look, words: &str) -> El {
    Button::new(words)
        .variant(Variant::Outline)
        .size(Size::Micro)
        .icon(&icons::PLUS)
        .build(look.paint())
}

/// "Condition" and "Group", then the parts of what the field says. A field that cannot be read
/// has to be put right first.
pub(crate) fn menus(look: &Look, layer: &mut Vec<El>, edit: &Edit) -> El {
    let all = col().key("when-menus").gap(6.0);
    let Ok(node) = edit.condition() else {
        let words = "Fix the expression above to continue editing visually.";
        return all.child(text(words).font(TINY).color(look.muted).wrap());
    };
    let add = |key: &'static str, words: &str, group: bool| {
        adds(look, words)
            .key(key)
            .press_on_return()
            .on_press(move |app: &mut App| {
                act(app, |main| {
                    main.change_condition(|node| Some(when::added(node, group)));
                });
            })
    };
    let above = row()
        .gap(6.0)
        .flex_wrap()
        .child(add("when-add-condition", "Condition", false))
        .child(add("when-add-group", "Group", true));
    let parts = node.map(|node| part(look, layer, edit, &node, Vec::new(), false));
    let refused = edit.menus_refused().then(|| {
        let words = "Too many conditions for the menus.";
        text(words)
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    all.child(above)
        .children(refused)
        .children(parts)
        // Escape leaves the line, as in the field.
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let open = (app.main_mut())
                .and_then(|main| main.binding_edit())
                .is_some_and(|edit| edit.list.is_some());
            if event.key != Key::Escape || open {
                return false;
            }
            act(app, Main::cancel_binding);
            true
        })
}

/// One condition, "Not" or group, with what it holds under it. What stands alone under "Not"
/// cannot be taken away from it.
fn part(
    look: &Look,
    layer: &mut Vec<El>,
    edit: &Edit,
    node: &When,
    path: Vec<usize>,
    under_not: bool,
) -> El {
    let key = match path.last() {
        Some(at) => format!("when-node-{at}"),
        None => "when-node".to_owned(),
    };
    let at = path.iter().map(usize::to_string).collect::<Vec<_>>();
    let at = match at.as_slice() {
        [] => "top".to_owned(),
        steps => steps.join("-"),
    };
    let remove = (!under_not).then(|| remove_button(look, node, path.clone()));
    let whole = col().key(key).gap(4.0);
    let line = row().gap(6.0).items_center().flex_wrap();
    match when::part(node) {
        Part::Condition { name, negated } => {
            let label = format!("Negate {name}");
            let not = not_button(look, negated, label, path.clone());
            let id = format!("when-name-{at}");
            let trigger = button(look, name, Variant::Outline)
                .key("when-name")
                .label(format!("Condition: {name}"));
            let mut names = page::variables();
            if !names.iter().any(|one| one == name) {
                names.insert(0, name.to_owned());
            }
            let items = names.into_iter().map(|one| {
                let change = Change::Name(one.clone());
                choice(one.clone(), one == name, path.clone(), change)
            });
            let menu = list(look, layer, edit, id, "Condition", trigger, items.collect());
            whole.child(line.child(not).child(menu).children(remove))
        }
        Part::Not(inner) => {
            let not = not_button(look, true, "Negate group".to_owned(), path.clone());
            let mut under = path.clone();
            under.push(0);
            let inner = part(look, layer, edit, inner, under, true);
            whole
                .child(line.child(not).children(remove))
                .child(col().pl(16.0).child(inner))
        }
        Part::Group(join, held) => {
            let id = format!("when-join-{at}");
            let trigger = button(look, join.word(), Variant::Outline)
                .key("when-join")
                .label(format!("Join with {}", join.word()));
            let items = [Join::And, Join::Or].into_iter().map(|one| {
                let words = one.word().to_owned();
                choice(words, one == join, path.clone(), Change::Join(one))
            });
            let menu = list(look, layer, edit, id, "Join with", trigger, items.collect());
            let add = |key: &'static str, words: &str, change: Change| {
                let path = path.clone();
                adds(look, words)
                    .key(key)
                    .press_on_return()
                    .on_press(move |app: &mut App| press(app, &path, &change))
            };
            let condition = add("when-condition", "Condition", Change::AddCondition);
            let group = add("when-group", "Group", Change::AddGroup);
            let held: Vec<El> = (held.into_iter().enumerate())
                .map(|(number, node)| {
                    let mut under = path.clone();
                    under.push(number);
                    part(look, layer, edit, node, under, false)
                })
                .collect();
            let head = (line.child(menu).child(condition).child(group)).children(remove);
            whole
                .child(head)
                .child(col().pl(16.0).gap(4.0).children(held))
        }
    }
}

/// An entry of a list. The one that is chosen already writes nothing: the field stays as typed.
fn choice(words: String, chosen: bool, path: Vec<usize>, change: Change) -> MenuItem {
    MenuItem::new(words)
        .radio(chosen)
        .on_select(move |app: &mut App| {
            if chosen {
                act(app, Main::close_condition_list);
            } else {
                press(app, &path, &change);
            }
        })
}

fn not_button(look: &Look, on: bool, label: String, path: Vec<usize>) -> El {
    let variant = if on {
        Variant::Default
    } else {
        Variant::Outline
    };
    button(look, "Not", variant)
        .key("when-not")
        .checked(on)
        .label(label)
        .press_on_return()
        .on_press(move |app: &mut App| press(app, &path, &Change::Negate))
}

fn remove_button(look: &Look, node: &When, path: Vec<usize>) -> El {
    let label = if path.is_empty() {
        "Clear all conditions"
    } else if matches!(when::part(node), Part::Condition { .. }) {
        "Remove condition"
    } else {
        "Remove group and its conditions"
    };
    IconButton::new(&icons::MINUS, label)
        .size(Square::Xs)
        .icon_size(14.0)
        .build(look.paint())
        .key("when-remove")
        .press_on_return()
        .on_press(move |app: &mut App, tx: &mut Tx| {
            press(app, &path, &Change::Remove);
            tx.focus(FIELD, false);
        })
}

fn list(
    look: &Look,
    layer: &mut Vec<El>,
    edit: &Edit,
    id: String,
    label: &str,
    trigger: El,
    items: Vec<MenuItem>,
) -> El {
    let trigger = trigger.child(icon(&icons::CHEVRON_DOWN, 10.0).color(look.faint));
    let toggled = id.clone();
    let mut menu = Menu::new(id.clone())
        .label(label)
        .trigger(trigger)
        .open(edit.list.as_deref() == Some(id.as_str()))
        .on_toggle(move |app: &mut App| act(app, |main| main.toggle_condition_list(&toggled)))
        .on_close(|app: &mut App| act(app, Main::close_condition_list));
    for item in items {
        menu = menu.item(item);
    }
    menu.build(&look.kit, layer)
}
