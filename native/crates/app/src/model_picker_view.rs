//! The open list of models: a search, the favourites and the providers in a rail beside it, and
//! the lines of the tab that is shown.

use rune::{El, Key, KeyEvent, Mods, PointerEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::model_list::{Entry, Line, Listed};

use crate::app::model_picker::takes;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::look::{BADGE, Look, SMALL, TINY, TINY_MEDIUM};
use crate::palette_view::{keycap, keys_in_model_list};
use crate::{agent_sign, composer, icons, pane_view};

/// The key of the search field.
pub const SEARCH: &str = "model-search";
/// The list is as high whatever it holds, so that the rail does not move under the pointer.
const HEIGHT: f32 = 232.0;

/// The key of a model's row: as short as it was for the thread's own provider.
fn row_key(main: &Main, instance: &str, slug: &str) -> String {
    let own = main
        .menu_selection()
        .is_some_and(|chosen| chosen.instance_id == instance);
    if own {
        format!("model:{slug}")
    } else {
        format!("model:{instance}:{slug}")
    }
}

/// The key of the line the keys are at.
fn key_at(main: &Main) -> Option<String> {
    let at = main.model_at()?;
    let lines = main.model_lines();
    let taken = lines.iter().filter_map(|line| match line {
        Line::Model { entry, model, .. } => Some(row_key(main, &entry.instance, &model.slug)),
        Line::Older { key, .. } => Some(key.clone()),
        Line::Backend {
            key, unavailable, ..
        } => unavailable.is_none().then(|| key.clone()),
    });
    taken.into_iter().nth(at)
}

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main().filter(|main| main.menu().is_none()) {
        composer::focus(main, tx);
    }
}

/// The arrows move over the lines, Enter takes one, Escape closes the list.
fn search_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    // Left from an empty field, or Shift+Tab, goes to the rail, which a search hides.
    let back = match event.key {
        Key::Left => event.mods.is_empty() && main.model_query().is_empty(),
        Key::Tab => event.mods.shift,
        _ => false,
    };
    if back && main.model_query().trim().is_empty() {
        let tab = tab_key(main.model_tab());
        pane_view::focus_now(main, tx, &tab, true);
        return true;
    }
    match event.key {
        Key::Up | Key::Down => {
            main.move_model(event.key == Key::Down);
            if let Some(key) = key_at(main) {
                tx.scroll_into_view(key);
            }
        }
        Key::Enter => {
            main.take_model_line(event.mods.shift);
            close(app, tx);
        }
        Key::Escape => {
            main.close_menu();
            composer::focus(main, tx);
        }
        _ => return false,
    }
    true
}

fn search(look: &Look, main: &Main) -> El {
    let pane = main.pane();
    let field = TextInput::new(&main.models.search)
        .label("Search models")
        .placeholder("Search models...")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.models_searched();
            }
        })
        .on_edit(move |app: &mut App| app.text_in(pane, |pane| Some(&mut pane.models.search)))
        .build(&look.kit)
        .key(SEARCH)
        .on_key_preview(search_key);
    col().key("model-search-box").px(8.0).pt(8.0).child(field)
}

const ADD: &str = "models-add-provider";

fn tab_key(tab: Option<&str>) -> String {
    format!("models-tab:{}", tab.unwrap_or("favorites"))
}

/// The gate of Settings' "Add provider": a session that may manage the providers, and no policy
/// that allows none.
fn may_add(main: &Main) -> bool {
    let config = main.server_config().value();
    let allowed = &config["managedPolicy"]["limits"]["providers"]["allowedDrivers"];
    !main.providers_read_only() && allowed.as_array().is_none_or(|all| !all.is_empty())
}

/// The rail's buttons, from the top.
fn rail_stops(main: &Main) -> Vec<String> {
    let providers = main.catalog().list.providers();
    let providers = providers.map(|entry| tab_key(Some(&entry.instance)));
    std::iter::once(tab_key(None))
        .chain(providers)
        .chain(may_add(main).then(|| ADD.to_owned()))
        .collect()
}

/// The button that opens this list.
const OPENER: &str = "model";

/// The keys of the rail's button `from`: Right goes back to the search, Up and Down go round it.
/// Shift+Tab leaves the list, which closes it: the rail is one stop ahead of the search in the web
/// app, while here the search is drawn first and would send the keyboard back to the rail.
fn rail_key(from: String) -> impl Fn(&mut App, &KeyEvent, &mut Tx) -> bool + 'static {
    move |app, event, tx| {
        let Some(main) = app.main_mut() else {
            return false;
        };
        if event.key == Key::Tab && event.mods == Mods::SHIFT {
            pane_view::focus_now(main, tx, OPENER, true);
            return true;
        }
        if !event.mods.is_empty() {
            return false;
        }
        let to = match event.key {
            Key::Right => SEARCH.to_owned(),
            Key::Up | Key::Down => {
                let stops = rail_stops(main);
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
        pane_view::focus_now(main, tx, &to, ring);
        if ring {
            // The rail scrolls where there are more accounts than it is high.
            tx.scroll_into_view(to);
        }
        true
    }
}

/// One tab of the rail. `tab` is a provider's instance, none for the favourites.
fn tab(look: &Look, main: &Main, tab: Option<&str>, words: &str, sign: El) -> El {
    let on = main.model_tab() == tab;
    let key = tab_key(tab);
    let tab = tab.map(str::to_owned);
    let shown = key.clone();
    let button = col()
        .key(key.clone())
        .on_key_preview(rail_key(key))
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
                main.show_model_tab(tab.clone());
                pane_view::focus_now(main, tx, SEARCH, false);
            }
        });
    if on {
        button.fill(look.hover)
    } else {
        button.hover_fill(look.hover)
    }
}

fn rail(look: &Look, main: &Main) -> El {
    let favourites = tab(
        look,
        main,
        None,
        "Favorites",
        icon(&icons::STAR, 15.0).color(look.muted),
    );
    let providers = main.catalog().list.providers().map(|entry| {
        let sign = agent_sign::of_agent(look, main, Some(&entry.instance), &entry.driver, 20.0);
        let account = agent_sign::account(main, &entry.instance);
        let sign = agent_sign::cornered(look, sign, 20.0, account, look.strip);
        let button = tab(look, main, Some(&entry.instance), &entry.tip, sign);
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
    let add = may_add(main).then(|| {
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
            .on_key_preview(rail_key(ADD.to_owned()))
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
        .h(HEIGHT)
        .items_center()
        .border_sides([0.0, 1.0, 0.0, 0.0], look.line)
        .child(tabs)
        .children(add)
}

fn tag(look: &Look, words: &str, color: rune::Color) -> El {
    row()
        .px(5.0)
        .h(14.0)
        .radius(5.0)
        .items_center()
        .border(1.0, look.line)
        .child(text(words.to_owned()).font(BADGE).color(color))
}

fn star(look: &Look, entry: &Entry, model: &Listed, favourite: bool) -> El {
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
    row()
        .key(format!("star:{instance}:{slug}"))
        .role("button")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(words)
        .checked(favourite)
        .w(22.0)
        .h(22.0)
        .radius(6.0)
        .items_center()
        .justify_center()
        .hover_fill(look.hover)
        .child(icon(sign, 13.0).color(tint))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.mark_model(&instance, &slug);
            }
        })
}

/// One model. `second` adds the line that says whose it is.
fn model(
    look: &Look,
    main: &Main,
    entry: &Entry,
    model: &Listed,
    favourite: bool,
    second: bool,
    jump: Option<String>,
) -> El {
    let several = main.several_has(&entry.instance, &model.slug);
    let on = several.unwrap_or_else(|| {
        main.menu_selection().is_some_and(|chosen| {
            chosen.instance_id == entry.instance && chosen.model == model.slug
        })
    });
    let whose = model.backend.as_ref().unwrap_or(&entry.name);
    let mut label = model.name.clone();
    if second {
        label = format!("{label}, {whose}");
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
        .children(model.new.then(|| tag(look, "New", look.done)))
        .children(
            model
                .unavailable
                .then(|| tag(look, "Unavailable", look.failed)),
        )
        .children(on.then(|| icon(&icons::CHECK, 13.0).color(look.text)));
    let provider = second.then(|| {
        row()
            .gap(4.0)
            .items_center()
            .child(agent_sign::of_agent(
                look,
                main,
                Some(&entry.instance),
                &entry.driver,
                10.0,
            ))
            .child(text(whose.clone()).font(TINY).color(look.faint).truncate())
    });
    let (instance, slug) = (entry.instance.clone(), model.slug.clone());
    row()
        .key(row_key(main, &entry.instance, &model.slug))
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
        .child(star(look, entry, model, favourite))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                if tx.mods().shift && main.offers_several() {
                    main.toggle_model(&instance, &slug);
                    pane_view::focus_now(main, tx, SEARCH, false);
                } else {
                    main.choose_model(&instance, &slug);
                    composer::focus(main, tx);
                }
            }
        })
}

/// A line that opens or closes a group.
fn group(look: &Look, key: &str, words: &str, more: Option<&str>, open: Option<bool>) -> El {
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
                main.toggle_model_group(&key);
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

fn lines(look: &Look, main: &Main) -> El {
    let searching = !main.model_query().trim().is_empty();
    // Within a provider's tab the second line would say the rail's choice on every row.
    let mixed = searching || main.model_tab().is_none();
    let at = key_at(main);
    let mut rows = Vec::new();
    // The models are numbered from the top, as `jump_model` counts them.
    let mut number = 0;
    let mut place = 0;
    for line in main.model_lines() {
        let here = takes(&line).then_some(place);
        place += usize::from(here.is_some());
        let (key, el) = match line {
            Line::Model {
                entry,
                model: found,
                favourite,
            } => {
                let key = row_key(main, &entry.instance, &found.slug);
                let second = mixed || found.backend.is_some();
                number += 1;
                let jump = (number <= 9)
                    .then(|| keys_in_model_list(main, &format!("modelPicker.jump.{number}")))
                    .flatten();
                (
                    key,
                    model(look, main, entry, &found, favourite, second, jump),
                )
            }
            Line::Older { key, open } => {
                let words = if open { "Show less" } else { "Show more" };
                (key.clone(), group(look, &key, words, None, Some(open)))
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
                (key.clone(), group(look, &key, name, Some(&words), open))
            }
        };
        // The pointer marks what it moves over, so that the line that is lit is the one Return
        // takes.
        let el = el.on_pointer_move_local(move |app: &mut App, _: PointerEvent, _: &mut Tx| {
            if let Some(main) = app.main_mut().filter(|_| here.is_some()) {
                main.point_model(here);
            }
        });
        rows.push(if at.as_ref() == Some(&key) {
            el.fill(look.hover)
        } else {
            el
        });
    }
    if rows.is_empty() && setups(main).is_empty() {
        let tab = main.model_tab().filter(|_| !searching);
        let entry = tab.and_then(|tab| main.catalog().list.provider(tab));
        let words = match entry {
            Some(entry) if !entry.ready => entry.tip.as_str(),
            _ if tab.is_none() && !searching => "No favorites yet",
            _ => "No models found",
        };
        rows.push(note(look, words));
    }
    col()
        .key("model-lines")
        .on_hover_change(|app: &mut App, inside: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut().filter(|_| !inside) {
                main.point_model(None);
            }
        })
        .grow(1.0)
        .min_w(0.0)
        .h(HEIGHT)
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
fn setups(main: &Main) -> Vec<&Entry> {
    if !main.model_query().trim().is_empty() {
        return Vec::new();
    }
    let tab = main.model_tab();
    if tab.is_none() && !main.model_lines().is_empty() {
        return Vec::new();
    }
    let all = main.catalog().list.providers();
    all.filter(|one| one.setup.is_some() && tab.is_none_or(|tab| tab == one.instance))
        .collect()
}

fn setup(look: &Look, main: &Main) -> Option<El> {
    let offered = setups(main);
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
fn notices(look: &Look, main: &Main) -> Vec<El> {
    let tab = main.model_tab();
    let said = main.catalog().list.notices(tab, main.model_query());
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

pub fn view(look: &Look, main: &Main) -> El {
    let searching = !main.model_query().trim().is_empty();
    col()
        // A press on a row leaves the caret in the search field.
        .preserve_focus_on_press(true)
        .child(search(look, main))
        .child(
            row()
                .key("model-columns")
                .children((!searching).then(|| rail(look, main)))
                .child(lines(look, main)),
        )
        .children(setup(look, main))
        .children(notices(look, main))
}
