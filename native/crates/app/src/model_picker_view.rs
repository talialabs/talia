//! The open list of models: a search, the favourites and the providers in a rail beside it, and
//! the lines of the tab that is shown.

use rune::{El, Key, KeyEvent, Mods, PointerEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::model_list::{Entry, Line, Listed};
use talia_native_parts::values;

use crate::app::model_picker::{Mark, Open, Whose};
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::choose::tag;
use crate::look::{BADGE, Look, SMALL, TINY, TINY_MEDIUM};
use crate::palette_view::{keycap, keys_in_model_list};
use crate::{agent_sign, composer, icons, pane_view};

/// The key of the search field.
pub const SEARCH: &str = "model-search";
/// The list is as high whatever it holds, so that the rail does not move under the pointer.
const HEIGHT: f32 = 232.0;

/// The key of the line before the models.
const ANY: &str = "model-any";

/// The key of a model's row: as short as it was for the thread's own provider.
fn row_key(open: &Open, instance: &str, slug: &str) -> String {
    let chosen = open.chosen.as_deref();
    if chosen.is_some_and(|chosen| chosen.instance_id == instance) {
        format!("model:{slug}")
    } else {
        format!("model:{instance}:{slug}")
    }
}

/// The key of the line the keys are at.
fn key_at(open: &Open) -> Option<String> {
    let at = open.at()?;
    let lines = open.lines();
    let line = lines.iter().filter(|line| open.takes(line)).nth(at)?;
    Some(match line {
        Line::Model { entry, model, .. } => row_key(open, &entry.instance, &model.slug),
        Line::Older { key, .. } | Line::Backend { key, .. } => key.clone(),
        Line::Any { .. } => ANY.to_owned(),
    })
}

/// Gives the keyboard to a part of an open list, or to the button that opens it. A setting's
/// stands in no pane.
pub(crate) fn focus(main: &Main, whose: Whose, tx: &mut Tx, key: &str, ring: bool) {
    match whose {
        Whose::Message => pane_view::focus_now(main, tx, key, ring),
        Whose::Place => tx.focus(key, ring),
    }
}

/// Where the keyboard goes when a list closes: the message field, or the setting's button.
enum Back {
    Field,
    Button(String),
}

impl Back {
    fn of(main: &Main, whose: Whose) -> Self {
        let picking = main.picking().filter(|_| whose == Whose::Place);
        picking.map_or(Self::Field, |one| {
            Self::Button(format!("{}-trigger", one.place.key(one.part)))
        })
    }

    fn go(&self, main: &Main, tx: &mut Tx) {
        match self {
            Self::Field => composer::focus(main, tx),
            // With its ring for a person who works with the keys, as every select has it.
            Self::Button(key) => focus(main, Whose::Place, tx, key, tx.by_keys()),
        }
    }
}

fn is_open(main: &Main, whose: Whose) -> bool {
    match whose {
        Whose::Message => main.menu().is_some(),
        Whose::Place => main.picking().is_some(),
    }
}

/// Does something that may close the list, and gives the keyboard back if it did.
pub(crate) fn may_close(main: &mut Main, whose: Whose, tx: &mut Tx, act: impl FnOnce(&mut Main)) {
    let back = Back::of(main, whose);
    act(main);
    if !is_open(main, whose) {
        back.go(main, tx);
    }
}

fn shut(main: &mut Main, whose: Whose) {
    match whose {
        Whose::Message => main.close_menu(),
        Whose::Place => main.close_choice(),
    }
}

/// The keys that a list has wherever the keyboard is in it. The message field's has them as the
/// window's shortcuts.
fn list_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let back = Back::of(main, Whose::Place);
    let done = main.model_place_key(event, tx);
    if done && !is_open(main, Whose::Place) {
        back.go(main, tx);
    }
    done
}

/// The arrows move over the lines, Enter takes one, Escape closes the list.
fn search_key(whose: Whose, app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let Some(open) = main.open_models(whose) else {
        return false;
    };
    // Left from an empty field, or Shift+Tab, goes to the rail, which a search hides.
    let back = match event.key {
        Key::Left => event.mods.is_empty() && open.query().is_empty(),
        Key::Tab => event.mods.shift,
        _ => false,
    };
    if back && open.query().trim().is_empty() {
        focus(main, whose, tx, &tab_key(open.tab()), true);
        return true;
    }
    drop(open);
    match event.key {
        Key::Up | Key::Down => {
            main.move_model(whose, event.key == Key::Down);
            if let Some(key) = main.open_models(whose).and_then(|open| key_at(&open)) {
                tx.scroll_into_view(key);
            }
        }
        Key::Enter => may_close(main, whose, tx, |main| {
            main.take_model_line(whose, event.mods.shift);
        }),
        Key::Escape => may_close(main, whose, tx, |main| shut(main, whose)),
        _ => return false,
    }
    true
}

fn search(look: &Look, main: &Main, open: &Open) -> El {
    let (pane, whose) = (main.pane(), open.whose);
    let field = TextInput::new(&open.state.search)
        .label("Search models")
        .placeholder("Search models...")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.models_searched(whose);
            }
        })
        .on_edit(move |app: &mut App| match whose {
            Whose::Message => app.text_in(pane, |pane| Some(&mut pane.models.search)),
            Whose::Place => app.field(Main::place_search),
        })
        .build(&look.kit)
        .key(SEARCH)
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            search_key(whose, app, event, tx)
        });
    col().key("model-search-box").px(8.0).pt(8.0).child(field)
}

const ADD: &str = "models-add-provider";

fn tab_key(tab: Option<&str>) -> String {
    format!("models-tab:{}", tab.unwrap_or("favorites"))
}

/// The gate of Settings' "Add provider": a session that may manage the providers, and no policy
/// that allows none. A setting's list has no such button, as in the web app.
fn may_add(main: &Main, open: &Open) -> bool {
    let config = main.server_config().value();
    let allowed = &config["managedPolicy"]["limits"]["providers"]["allowedDrivers"];
    open.whose == Whose::Message
        && !main.providers_read_only()
        && allowed.as_array().is_none_or(|all| !all.is_empty())
}

/// The rail's buttons, from the top.
fn rail_stops(main: &Main, open: &Open) -> Vec<String> {
    let providers = open.catalog.list.providers();
    let providers = providers.map(|entry| tab_key(Some(&entry.instance)));
    std::iter::once(tab_key(None))
        .chain(providers)
        .chain(may_add(main, open).then(|| ADD.to_owned()))
        .collect()
}

/// The button that opens the message field's list.
const OPENER: &str = "model";

/// The keys of the rail's button `from`: Right goes back to the search, Up and Down go round it.
/// Shift+Tab leaves the list, which closes it: the rail is one stop ahead of the search in the web
/// app, while here the search is drawn first and would send the keyboard back to the rail.
fn rail_key(whose: Whose, from: String) -> impl Fn(&mut App, &KeyEvent, &mut Tx) -> bool + 'static {
    move |app, event, tx| {
        let Some(main) = app.main_mut() else {
            return false;
        };
        if event.key == Key::Tab && event.mods == Mods::SHIFT {
            match whose {
                Whose::Message => focus(main, whose, tx, OPENER, true),
                // It holds the keyboard for as long as it is open.
                Whose::Place => may_close(main, whose, tx, |main| shut(main, whose)),
            }
            return true;
        }
        if !event.mods.is_empty() {
            return false;
        }
        let to = match event.key {
            Key::Right => SEARCH.to_owned(),
            Key::Up | Key::Down => {
                let Some(open) = main.open_models(whose) else {
                    return false;
                };
                let stops = rail_stops(main, &open);
                let here = stops.iter().position(|key| *key == from).unwrap_or(0);
                let step = if event.key == Key::Down {
                    1
                } else {
                    stops.len() - 1
                };
                stops[(here + step) % stops.len()].clone()
            }
            _ => return false,
        };
        let ring = to != SEARCH;
        focus(main, whose, tx, &to, ring);
        if ring {
            // The rail scrolls where there are more accounts than it is high.
            tx.scroll_into_view(to);
        }
        true
    }
}

/// One tab of the rail. `tab` is a provider's instance, none for the favourites.
fn tab(look: &Look, open: &Open, tab: Option<&str>, words: &str, sign: El) -> El {
    let whose = open.whose;
    let on = open.tab() == tab;
    let key = tab_key(tab);
    let tab = tab.map(str::to_owned);
    let shown = key.clone();
    let button = col()
        .key(key.clone())
        .on_key_preview(rail_key(whose, key))
        .role("tab")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(words.to_owned())
        .help(words.to_owned())
        .checked(on)
        .w(32.0)
        .h(34.0)
        .radius(8.0)
        .items_center()
        .justify_center()
        .child(sign)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            // One that only half shows comes into view.
            tx.scroll_into_view(shown.clone());
            if let Some(main) = app.main_mut() {
                main.show_model_tab(whose, tab.clone());
                focus(main, whose, tx, SEARCH, false);
            }
        });
    if on {
        button.fill(look.hover)
    } else {
        button.hover_fill(look.hover)
    }
}

fn rail(look: &Look, main: &Main, open: &Open) -> El {
    let favourites = tab(
        look,
        open,
        None,
        "Favorites",
        icon(&icons::STAR, 15.0).color(look.muted),
    );
    let providers = open.catalog.list.providers().map(|entry| {
        let (sign, account) = agent_sign::of_entry(look, main, entry, 20.0);
        let sign = agent_sign::cornered(look, sign, 20.0, account, look.strip);
        let button = tab(look, open, Some(&entry.instance), &entry.tip, sign);
        // Its list says what is wrong with it.
        if entry.ready {
            button
        } else {
            button.opacity(0.4)
        }
    });
    let tabs = col()
        .key("model-tabs")
        .role("tablist")
        .label("Providers")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .items_center()
        // As high as whole buttons, so that the last is never cut off.
        .py(4.0)
        .gap(4.0)
        .child(favourites)
        .children(providers);
    // Pinned under the list, which scrolls.
    let add = may_add(main, open).then(|| {
        col()
            .key(ADD)
            .role("button")
            .focusable(true)
            .preserve_focus_on_press(true)
            .label("Add provider")
            .help("Add provider")
            .w(32.0)
            .h(34.0)
            .mb(4.0)
            .radius(8.0)
            .items_center()
            .justify_center()
            .hover_fill(look.hover)
            .child(icon(&icons::PLUS, 17.0).color(look.muted))
            .on_key_preview(rail_key(Whose::Message, ADD.to_owned()))
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_settings(Page::Providers);
                    main.open_add_provider();
                }
            })
    });
    col()
        .key("model-rail")
        .w(40.0)
        .min_h(0.0)
        .items_center()
        .border_sides([0.0, 1.0, 0.0, 0.0], look.line)
        .child(tabs)
        .children(add)
}

/// The word at a model that came lately, a sign of its own in the web app too.
fn new_tag(look: &Look) -> El {
    row()
        .px(5.0)
        .h(14.0)
        .radius(values::MODEL_TAG)
        .items_center()
        .border(1.0, look.line)
        .child(text("New").font(BADGE).color(look.done))
}

fn star(look: &Look, open: &Open, entry: &Entry, model: &Listed, favourite: bool) -> El {
    let whose = open.whose;
    let (instance, slug) = (entry.instance.clone(), model.slug.clone());
    let words = if favourite {
        "Remove from favorites"
    } else {
        "Add to favorites"
    };
    let (sign, tint) = if favourite {
        (&icons::STAR_ON, look.waiting)
    } else {
        (&icons::STAR, look.faint)
    };
    let star = row()
        .key(format!("star:{instance}:{slug}"))
        .role("button")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(words)
        .help(words)
        .checked(favourite)
        .w(22.0)
        .h(22.0)
        .radius(6.0)
        .items_center()
        .justify_center()
        .hover_fill(look.hover)
        .child(icon(sign, 13.0).color(tint));
    if open.why_not(&entry.instance, &model.slug).is_some() {
        return star.disabled(true);
    }
    star.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.mark_model(whose, &instance, &slug);
        }
    })
}

/// One model. `second` adds the line that says whose it is.
fn model(
    look: &Look,
    main: &Main,
    open: &Open,
    (entry, model): (&Entry, &Listed),
    favourite: bool,
    second: bool,
    jump: Option<String>,
) -> El {
    let whose = open.whose;
    let several =
        { main.several_has(&entry.instance, &model.slug) }.filter(|_| whose == Whose::Message);
    let on = several.unwrap_or_else(|| open.is_chosen(&entry.instance, &model.slug));
    let why_not = open.why_not(&entry.instance, &model.slug);
    let owner = model.backend.as_ref().unwrap_or(&entry.name);
    let mut label = model.name.clone();
    if second {
        label = format!("{label}, {owner}");
    }
    if model.new {
        label.push_str(", new");
    }
    if model.unavailable {
        label.push_str(", unavailable");
    }
    let name = row()
        .gap(6.0)
        .items_center()
        .child(
            text(model.name.clone())
                .font(TINY_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .children(model.new.then(|| new_tag(look)))
        .children(model.unavailable.then(|| tag(look, "Unavailable")))
        .children(on.then(|| icon(&icons::CHECK, 13.0).color(look.text)));
    let provider = second.then(|| {
        row()
            .gap(4.0)
            .items_center()
            .child(agent_sign::of_entry(look, main, entry, 10.0).0)
            .child(text(owner.clone()).font(TINY).color(look.faint).truncate())
    });
    let (instance, slug) = (entry.instance.clone(), model.slug.clone());
    let line = row()
        .key(row_key(open, &entry.instance, &model.slug))
        .role(if several.is_some() {
            "menuitemcheckbox"
        } else {
            "menuitemradio"
        })
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(label)
        .checked(on)
        .min_h(28.0)
        .pl(8.0)
        .pr(4.0)
        .py(3.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(name).children(provider))
        // The keys that take it.
        .children(jump.map(|keys| {
            let slug = &model.slug;
            keycap(look, &keys).key(format!("model-jump:{slug}"))
        }))
        .child(star(look, open, entry, model, favourite));
    if let Some(why) = why_not {
        // It is told, to the pointer and to a screen reader, and cannot be taken.
        return line
            .help(why.clone())
            .description(why)
            .aria_disabled(true)
            .opacity(0.5);
    }
    line.on_press(move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            if tx.mods().shift && main.adds_models(whose) {
                main.toggle_model(&instance, &slug);
                focus(main, whose, tx, SEARCH, false);
            } else {
                may_close(main, whose, tx, |main| {
                    main.take_model(whose, &instance, &slug);
                });
            }
        }
    })
}

/// The line before the models, which stands for none of them.
fn any(look: &Look, open: &Open, words: &str) -> El {
    let (whose, on) = (open.whose, open.chosen.is_none());
    row()
        .key(ANY)
        .role("menuitemradio")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(words.to_owned())
        .checked(on)
        .min_h(28.0)
        .px(8.0)
        .py(3.0)
        .gap(6.0)
        .radius(7.0)
        .items_center()
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .children(on.then(|| icon(&icons::CHECK, 13.0).color(look.text)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                may_close(main, whose, tx, Main::take_none);
            }
        })
}

/// A line that opens or closes a group.
fn group(
    look: &Look,
    whose: Whose,
    key: &str,
    words: &str,
    more: Option<&str>,
    open: Option<bool>,
) -> El {
    let turned = open.map(|open| {
        let sign = if open {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON
        };
        icon(sign, 13.0).color(look.muted)
    });
    let mut label = words.to_owned();
    if let Some(more) = more {
        label = format!("{label}, {more}");
    }
    let line = row()
        .key(key.to_owned())
        .label(label)
        .min_h(28.0)
        .px(8.0)
        .py(2.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(words.to_owned()).font(TINY_MEDIUM).color(look.muted))
                // Why a backend cannot be used is read to its end.
                .children(more.map(|more| {
                    text(more.to_owned())
                        .font(TINY)
                        .color(look.faint)
                        .wrap_anywhere()
                })),
        )
        .children(turned);
    let Some(open) = open else {
        return line.role("status");
    };
    let key = key.to_owned();
    line.role("button")
        .focusable(true)
        .preserve_focus_on_press(true)
        .expanded(open)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_model_group(whose, &key);
            }
        })
}

fn note(look: &Look, words: &str) -> El {
    row()
        .key("no-models")
        .role("status")
        .px(10.0)
        .py(12.0)
        .child(
            text(words.to_owned())
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere()
                .shrink()
                .min_w(0.0),
        )
}

fn lines(look: &Look, main: &Main, shown: &Open) -> El {
    let whose = shown.whose;
    let searching = !shown.query().trim().is_empty();
    // Within a provider's tab the second line would say the rail's choice on every row.
    let mixed = searching || shown.tab().is_none();
    let at = key_at(shown);
    let mut rows = Vec::new();
    // The models are numbered from the top, as `jump_model` counts them.
    let mut number = 0;
    let mut empty = true;
    for line in shown.lines() {
        let taken = shown.takes(&line);
        let here = taken.then(|| Mark::of(&line));
        empty &= matches!(line, Line::Any { .. });
        let (key, el) = match line {
            Line::Any { words } => (ANY.to_owned(), any(look, shown, words)),
            Line::Model {
                entry,
                model: found,
                favourite,
            } => {
                let key = row_key(shown, &entry.instance, &found.slug);
                let second = mixed || found.backend.is_some();
                number += usize::from(taken);
                let jump = (taken && number <= 9)
                    .then(|| keys_in_model_list(main, &format!("modelPicker.jump.{number}")))
                    .flatten();
                (
                    key,
                    model(look, main, shown, (entry, &found), favourite, second, jump),
                )
            }
            Line::Older { key, open } => {
                let words = if open { "Show less" } else { "Show more" };
                (
                    key.clone(),
                    group(look, whose, &key, words, None, Some(open)),
                )
            }
            Line::Backend {
                key,
                name,
                models,
                unavailable,
                open,
            } => {
                let count = match models {
                    1 => "1 model".to_owned(),
                    models => format!("{models} models"),
                };
                let (words, open) = match unavailable {
                    Some(why) => (format!("Unavailable: {why}"), None),
                    None => (count, Some(open)),
                };
                (
                    key.clone(),
                    group(look, whose, &key, name, Some(&words), open),
                )
            }
        };
        // The pointer marks what it moves over, so that the line that is lit is the one Return
        // takes.
        let el = el.on_pointer_move_local(move |app: &mut App, _: PointerEvent, _: &mut Tx| {
            if let Some(main) = app.main_mut().filter(|_| here.is_some()) {
                main.point_model(whose, here.clone());
            }
        });
        rows.push(if at.as_ref() == Some(&key) {
            el.fill(look.hover)
        } else {
            el
        });
    }
    if empty && setups(shown).is_empty() {
        let tab = shown.tab().filter(|_| !searching);
        let entry = tab.and_then(|tab| shown.catalog.list.provider(tab));
        let words = match entry {
            Some(entry) if !entry.ready => entry.tip.as_str(),
            _ if tab.is_none() && !searching => "No favorites yet",
            _ => "No models found",
        };
        rows.push(note(look, words));
    }
    col()
        .key("model-lines")
        .on_hover_change(move |app: &mut App, inside: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut().filter(|_| !inside) {
                main.point_model(whose, None);
            }
        })
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(6.0)
        .py(4.0)
        .gap(1.0)
        .children(rows)
}

/// The providers whose setup is offered under the list: the shown one, or all of them where no
/// model is listed.
fn setups<'a>(open: &'a Open) -> Vec<&'a Entry> {
    let leads = open.place.is_none_or(|place| place.sets_up);
    if !leads || !open.query().trim().is_empty() {
        return Vec::new();
    }
    let tab = open.tab();
    if tab.is_none() && !open.lines().is_empty() {
        return Vec::new();
    }
    let all = open.catalog.list.providers();
    all.filter(|one| one.setup.is_some() && tab.is_none_or(|tab| tab == one.instance))
        .collect()
}

fn setup(look: &Look, open: &Open) -> Option<El> {
    let offered = setups(open);
    let several = offered.len() > 1;
    let blocks: Vec<El> = offered
        .into_iter()
        .map(|entry| {
            let words = entry.setup.clone().unwrap_or_default();
            let press = if several {
                format!("Set up {}", entry.name)
            } else {
                "Open provider setup".to_owned()
            };
            let instance = entry.instance.clone();
            let button = row()
                .key(format!("model-setup-open:{instance}"))
                .role("button")
                .focusable(true)
                .label(press.clone())
                .child(text(press).font(TINY_MEDIUM).color(look.text))
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.open_settings(Page::Providers);
                        main.show_provider(&instance);
                    }
                });
            col()
                .key(format!("model-setup:{}", entry.instance))
                .role("status")
                .label(words.clone())
                .py(6.0)
                .gap(2.0)
                .items_start()
                .child(text(words).font(TINY).color(look.muted).wrap_anywhere())
                .child(button)
        })
        .collect();
    (!blocks.is_empty()).then(|| {
        col()
            .key("model-setups")
            .max_h(176.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .px(12.0)
            .py(2.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .children(blocks)
    })
}

/// What the list says under itself of models that need an update.
fn notices(look: &Look, open: &Open) -> Vec<El> {
    let said = open.catalog.list.notices(open.tab(), open.query());
    said.into_iter()
        .map(|(instance, notice)| {
            let words = text(notice.words.clone())
                .font(TINY)
                .color(look.muted)
                .wrap();
            // The settings help where the provider's own update gets there.
            let settings = notice.settings.then(|| {
                row()
                    .key(format!("model-settings:{instance}"))
                    .role("button")
                    .focusable(true)
                    .label("Provider settings")
                    .child(text("Provider settings").font(TINY_MEDIUM).color(look.text))
                    .on_press(|app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.open_settings(Page::Providers);
                        }
                    })
            });
            col()
                .key(format!("model-update:{instance}"))
                .role("status")
                .label(notice.words)
                .px(12.0)
                .py(8.0)
                .gap(2.0)
                .items_start()
                .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                .child(words)
                .children(settings)
        })
        .collect()
}

/// The list itself, for whatever it floats in. As high as [`HEIGHT`] and what stands around it,
/// and lower where the window has less room.
pub(crate) fn view(look: &Look, main: &Main, whose: Whose) -> El {
    let Some(open) = main.open_models(whose) else {
        return col();
    };
    let searching = !open.query().trim().is_empty();
    let list = col();
    let list = match whose {
        Whose::Message => list,
        Whose::Place => list.on_key_preview(list_key),
    };
    // A press on a row leaves the caret in the search field.
    list.preserve_focus_on_press(true)
        .shrink()
        .min_h(0.0)
        .child(search(look, main, &open))
        .child(
            row()
                .key("model-columns")
                .h(HEIGHT)
                .shrink()
                .min_h(0.0)
                .items_stretch()
                .children((!searching).then(|| rail(look, main, &open)))
                .child(lines(look, main, &open)),
        )
        .children(setup(look, &open))
        .children(notices(look, &open))
}
