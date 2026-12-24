//! What the next message runs with, under the field: model, its options and access, each with a
//! list that floats above its button. The branch is here too while the details card, which has it,
//! is not shown.

use rune::{Align, El, Icon, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, icon, row, text};
use talia_native_client::catalog::{MODES, bars, chosen};
use talia_native_client::{many, preferences};
use talia_native_parts::popover;

use crate::app::{App, Main};
use crate::field::Menu;
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::{
    agent_sign, branch_menu_view, composer, icons, model_picker_view, pane_view, starts_view,
};

/// The words of an access mode.
fn access_words(mode: &str) -> &'static str {
    let found = MODES.iter().find(|(one, _)| *one == mode);
    found.map_or("Supervised", |(_, words)| words)
}

/// The sign of an access mode, as the web app's.
pub(crate) fn access_sign(mode: &str) -> &'static Icon {
    match mode {
        "full-access" => &icons::SHIELD_OFF,
        "auto" => &icons::SHIELD_CHECK,
        "auto-accept-edits" => &icons::PEN_LINE,
        _ => &icons::LOCK,
    }
}

/// The sign of a part of the line, in its colour.
fn drawn(look: &Look, sign: &'static Icon) -> El {
    let claude = std::ptr::eq(sign, &icons::CLAUDE);
    let tint = if claude { look.claude } else { look.muted };
    icon(sign, 13.0).color(tint)
}

fn part(look: &Look, signs: Vec<El>, words: &str) -> El {
    let words = (!words.is_empty()).then(|| {
        let words = text(words).font(TINY_MEDIUM).color(look.muted);
        // Cut off where the line has no room for them.
        words.truncate().shrink().min_w(0.0)
    });
    row()
        .h(22.0)
        .px(5.0)
        .gap(5.0)
        .radius(6.0)
        .items_center()
        .children(signs)
        .children(words)
}

/// A part of the line that opens a list.
fn opens(
    look: &Look,
    main: &Main,
    (of, menu): (Option<&str>, Menu),
    name: &str,
    signs: Vec<El>,
    (words, shown): (&str, &str),
) -> El {
    let hint = shown.is_empty().then(|| words.to_owned());
    let prefix = if of.is_some() { "side-" } else { "" };
    let place = anchor(main, of, menu);
    let side = of.map(str::to_owned);
    let part = part(look, signs, shown);
    let part = part.child(el().key(place).absolute(0.0, 0.0).w_full().h_full());
    { hint.into_iter() }
        .fold(part, El::help)
        .key(format!("{prefix}{}", name.to_lowercase()))
        .role("button")
        .focusable(true)
        .label(format!("{name}: {words}"))
        .expanded(main.menu() == Some(menu) && main.menu_of() == of)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_menu_of(side.as_deref(), menu);
                focus_list(main, tx, false);
            }
        })
}

/// The key of the mark over the button that opens a list, which the list floats over.
fn anchor(main: &Main, of: Option<&str>, menu: Menu) -> String {
    let name = match menu {
        Menu::Model => "model",
        Menu::Options => "effort",
        Menu::Access => "access",
        Menu::Branch => "branch",
    };
    let side = of.map(|of| format!("side-{of}-")).unwrap_or_default();
    pane_view::way_back(main, &format!("{side}{name}-list"))
}

/// The key of the mark over the branch's row of the details card.
pub(crate) fn card_anchor(main: &Main) -> String {
    pane_view::way_back(main, "card-branch-list")
}

/// Rising bars on whole pixels (`EffortGlyph`), those past the level faint.
fn effort_bars(look: &Look, (count, filled): (usize, usize)) -> El {
    /// The tallest bar.
    const HIGH: f32 = 12.0;
    // One step for all, so that they rise evenly.
    let step = (HIGH / 2.0 / (count - 1).max(1) as f32).round().max(1.0);
    let bars = (0..count).map(|at| {
        let high = HIGH - (count - 1 - at) as f32 * step;
        let bar = el()
            .key(format!("bar-{at}"))
            .size(2.0, high)
            .fill(look.muted);
        if at < filled { bar } else { bar.opacity(0.4) }
    });
    row()
        .key("effort-bars")
        .h(HIGH)
        .gap(2.0)
        .items_end()
        .children(bars)
}

/// Gives the keyboard to the open list, of the field's line or of a new thread's strip: to its
/// search, else to the line that is chosen in it, where the arrows, Home, End, the first letters
/// and Return work (the web app's `Menu`). `ring`: the keyboard opened it.
pub(crate) fn focus_list(main: &Main, tx: &mut Tx, ring: bool) {
    let Some(menu) = main.menu() else {
        let strip = main.threads.menu;
        if let Some(key) = strip.and_then(|menu| starts_view::first_line(main, menu)) {
            pane_view::focus_now(main, tx, &key, ring);
        }
        return;
    };
    match menu {
        Menu::Model => pane_view::focus(main, tx, model_picker_view::SEARCH),
        Menu::Options => {
            let key = main.menu_selection().and_then(|selection| {
                let one = main.catalog().shown(selection).model?.traits.first()?;
                let set = chosen(selection, one).or_else(|| one.choices.first())?;
                Some(format!("option:{}:{}", one.id, set.label))
            });
            if let Some(key) = key {
                pane_view::focus_now(main, tx, &key, ring);
            }
        }
        Menu::Access => {
            if let Some(row) = main.menu_row() {
                let key = format!("access:{}", main.access_of(row));
                pane_view::focus_now(main, tx, &key, ring);
            }
        }
        Menu::Branch => pane_view::focus(main, tx, branch_menu_view::SEARCH),
    }
}

/// A part with its sign alone, which the names of the branch and the model are cut down to.
const SIGN: f32 = 23.0;

/// `narrow`: the names of the choices are left to the screen reader and the hint.
/// `of`: the side chat under whose field the line stands, else the thread's own.
pub fn line(look: &Look, main: &Main, of: Option<&str>, details: bool, narrow: bool) -> El {
    let opens = |menu, name: &str, signs: Vec<El>, words: &str| {
        let shown = if narrow && menu != Menu::Model {
            ""
        } else {
            words
        };
        opens(look, main, (of, menu), name, signs, (words, shown))
    };
    let line = row().h(30.0).px(12.0).gap(8.0).items_center().justify_end();
    let row_of = match of {
        Some(side) => main.view.shell.thread(side).map(|row| &**row),
        None => main.thread_row(),
    };
    let Some(thread) = row_of else {
        return line;
    };
    let selection = main.selection_of(thread);
    let access = main.access_of(thread);
    let shown = main.catalog().shown(selection);
    let several = main.several_models().filter(|_| of.is_none());
    let names: Option<Vec<&str>> =
        several.map(|several| several.iter().map(|one| main.model_name(one)).collect());
    let model_words = match &names {
        Some(names) => many::label(names),
        None => shown.words.into_owned(),
    };
    // The effort, or what comes first.
    let option = shown.model.and_then(|model| {
        let effort = model
            .traits
            .iter()
            .find(|one| one.id.to_lowercase().contains("effort"));
        let one = effort.or(model.traits.first())?;
        let choice = chosen(selection, one)?;
        let bars = preferences::effort_bars(main.device())
            .then(|| bars(one, &choice.value))
            .flatten();
        Some((choice.label.as_str(), bars))
    });
    let agent = |instance: &str| {
        let listed = main.catalog().list.provider(instance);
        let sign = if listed.map_or(instance, |one| one.driver.as_str()) == "claudeAgent" {
            &icons::CLAUDE
        } else {
            &icons::AGENT
        };
        agent_sign::of(look, main, instance, 13.0, look.muted).unwrap_or_else(|| drawn(look, sign))
    };
    // Several models: the signs of the first three, as the web app's.
    let agents: Vec<El> = match several {
        Some(several) => several
            .iter()
            .take(3)
            .map(|one| agent(&one.instance_id))
            .collect(),
        None => vec![agent(&selection.instance_id)],
    };
    // The details card has the pane's branch, but a side chat's stands under its field.
    let here = (of.is_some() || !details) && !thread.cwd.is_empty();
    let branch = main.branch_of(thread).filter(|_| here).map(|words| {
        let part = opens(
            Menu::Branch,
            "Branch",
            vec![drawn(look, &icons::BRANCH)],
            words,
        );
        part.shrink().min_w(SIGN)
    });
    line.children(branch)
        .child({
            let part = opens(Menu::Model, "Model", agents, &model_words);
            let part = part.shrink().min_w(SIGN);
            match &names {
                // All of them, where the words say "2 more".
                Some(names) => part.label(format!("Model: {}", names.join(", "))),
                None => part,
            }
        })
        .children(option.map(|(words, bars)| match bars {
            // The bars say it; the name is left to the screen reader and the hint.
            Some(bars) => {
                let signs = vec![effort_bars(look, bars)];
                self::opens(
                    look,
                    main,
                    (of, Menu::Options),
                    "Effort",
                    signs,
                    (words, ""),
                )
            }
            None => opens(
                Menu::Options,
                "Effort",
                vec![drawn(look, &icons::GAUGE)],
                words,
            ),
        }))
        .child(opens(
            Menu::Access,
            "Access",
            vec![drawn(look, access_sign(access))],
            access_words(access),
        ))
}

/// One choice of a list.
fn item(
    look: &Look,
    key: String,
    words: &str,
    on: bool,
    choose: impl Fn(&mut Main) + 'static,
) -> El {
    row()
        .key(key)
        .role("menuitemradio")
        .focusable(true)
        .label(words.to_owned())
        .checked(on)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .grow(1.0),
        )
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let own = main.menu_of().is_none();
                choose(main);
                // The list is gone; the keyboard goes back to the message field.
                if own && main.menu().is_none() {
                    composer::focus(main, tx);
                }
            }
        })
}

fn heading(look: &Look, words: &str) -> El {
    row()
        .h(24.0)
        .px(8.0)
        .items_center()
        .child(text(words.to_owned()).font(TINY).color(look.muted))
}

/// The open list, if there is one, and what closes it on a press beside it. It floats beside what
/// opened it: a button of the line, or the branch's row of the details card (`on_card`). A press on what
/// is drawn after these two, such as the buttons of the line, is that thing's own; `before` is the
/// key of something drawn before them.
pub fn menu(look: &Look, main: &Main, on_card: bool, before: String) -> Option<[El; 2]> {
    let menu = main.menu()?;
    let selection = main.menu_selection()?;
    let provider = main.catalog().provider(&selection.instance_id);
    let mut rows = Vec::new();
    let (name, body) = match menu {
        Menu::Model => ("Model", Some(model_picker_view::view(look, main))),
        Menu::Options => {
            let shown = main.catalog().shown(selection);
            let traits = shown.model.map_or(&[][..], |model| &model.traits);
            for one in traits {
                rows.push(heading(look, &one.label));
                let set = chosen(selection, one);
                for choice in &one.choices {
                    let (id, value) = (one.id.clone(), choice.value.clone());
                    let on = set.is_some_and(|set| set.value == choice.value);
                    let key = format!("option:{id}:{}", choice.label);
                    rows.push(item(look, key, &choice.label, on, move |main| {
                        main.choose_option(&id, value.clone());
                    }));
                }
            }
            ("Effort", None)
        }
        Menu::Access => {
            let access = main.menu_row().map(|row| main.access_of(row));
            // Of several models the list offers what any of them takes.
            let several = main.several_models().filter(|_| main.menu_of().is_none());
            let any = several.zip(access).map(|(several, access)| {
                many::access(main.server_config().value(), several, access).0
            });
            for (mode, words) in MODES {
                let taken = match &any {
                    Some(modes) => modes.contains(&mode),
                    None => provider.is_none_or(|provider| provider.modes.contains(&mode)),
                };
                if !taken {
                    continue;
                }
                let on = access == Some(mode);
                rows.push(item(
                    look,
                    format!("access:{mode}"),
                    words,
                    on,
                    move |main| {
                        main.choose_access(mode);
                    },
                ));
            }
            ("Access", None)
        }
        Menu::Branch => ("Branch", Some(branch_menu_view::view(look, main))),
    };
    let width = match menu {
        Menu::Model | Menu::Branch => WIDE,
        Menu::Options | Menu::Access => NARROW,
    };
    let body = body.unwrap_or_else(|| {
        col()
            .max_h(232.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .px(8.0)
            .py(6.0)
            .children(rows)
    });
    // As the web app places them: above the button, at its left edge. The branches stand at the
    // composer's left edge (`BranchToolbarBranchSelector.tsx:1150`), and from the details card
    // beside its row, on the side that has room (`:1156`).
    let (anchor, side) = match menu {
        _ if on_card => (card_anchor(main), Side::Right),
        Menu::Branch if main.menu_of().is_none() => {
            (pane_view::way_back(main, "written"), Side::Top)
        }
        _ => (anchor(main, main.menu_of(), menu), Side::Top),
    };
    let at = popover::At {
        anchor,
        side,
        align: Align::Start,
    };
    let panel = popover::popover::<App>(look.paint(), at, "menu")
        .key("menu")
        .label(name)
        .w(width)
        .child(body);
    // The arrows move among a list's lines and Return takes one, which Rune does for a group that
    // says it is a menu. The model picker's search keeps the keys to itself.
    let panel = match menu {
        Menu::Model => panel,
        Menu::Options | Menu::Access | Menu::Branch => panel.focus_group(),
    };
    let mut over = Vec::new();
    // The pane cuts the scrim; a press on the rest of the window closes the list too. A side chat
    // stands beside the pane. A floating card lies over the pane's scrim, so under its list one
    // cover takes the whole window.
    if on_card && main.card_floats() {
        over.push(popover::scrim(
            "menu-over-scrim",
            card_anchor(main),
            dismiss,
        ));
    } else if main.menu_of().is_none() {
        let room = pane_view::way_back(main, "room");
        over.extend(popover::beyond("menu", &room, dismiss));
    }
    over.push(panel);
    Some([
        popover::scrim("menu-scrim", before, dismiss),
        popover::float("menu-over", over),
    ])
}

/// How wide the lists with a search stand (`w-90`, `BranchToolbarBranchSelector.tsx:1162` and
/// `ModelPickerContent.tsx:979`), and the two short ones (`min-w`, `ui/menu.tsx`).
const WIDE: f32 = 360.0;
const NARROW: f32 = 208.0;

/// Closes the open list; the keyboard goes back to the message field.
fn dismiss(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        let own = main.menu_of().is_none();
        main.close_menu();
        if own {
            composer::focus(main, tx);
        }
    }
}

/// Escape closes the open list.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let open = app.main().is_some_and(|main| main.menu().is_some());
    if !open || event.key != Key::Escape {
        return false;
    }
    dismiss(app, tx);
    true
}
