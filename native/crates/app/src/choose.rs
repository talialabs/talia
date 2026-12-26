//! What the next message runs with, under the field: model, its options and access, each with a
//! list that floats above its button. The branch is here too while the details card, which has it,
//! is not shown.

use rune::{
    Align, El, FocusGroupAxis, Icon, Key, KeyEvent, PointerEvent, ScrollSpec, Side, TextStyle, Tx,
    col, el, icon, row, text,
};
use rune_kit::{ScrollBar, ScrollBarStyle};
use talia_native_client::catalog::{MODES, Trait, chosen};
use talia_native_client::effort_button::{self, Typed};
use talia_native_client::time::Millis;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{many, preferences};
use talia_native_parts::popover;

use crate::agent_sign::Account;
use crate::app::{App, Main};
use crate::field::Menu;
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::{
    agent_sign, branch_menu_view, composer, icons, model_picker_view, pane_view, starts_view,
};

/// The words of an access mode.
fn access_words(mode: &str) -> &'static str {
    let found = MODES.iter().find(|(one, _)| *one == mode);
    found.map_or("Supervised", |(_, words)| words)
}

/// What an access mode allows, in the web app's words.
fn access_says(mode: &str) -> &'static str {
    match mode {
        "full-access" => "Allow commands and edits without prompts.",
        "auto" => "Supported providers approve routine actions; others still ask.",
        "auto-accept-edits" => "Auto-approve edits, ask before other actions.",
        _ => "Ask before commands and file changes.",
    }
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
    icon(sign, 13.0).color(look.muted)
}

fn part(look: &Look, signs: Vec<El>, words: &str) -> El {
    let words = (!words.is_empty()).then(|| {
        let words = text(words.to_owned()).font(TINY_MEDIUM).color(look.muted);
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
            // It stands with the conversation, also when what is beside that has the keyboard.
            main.with_pane(main.talk_pane(), |main| {
                pane_view::focus_now(main, tx, &key, ring);
            });
        }
        return;
    };
    match menu {
        Menu::Model => pane_view::focus(main, tx, model_picker_view::SEARCH),
        Menu::Options => {
            let key = main.menu_selection().and_then(|selection| {
                let model = main.catalog().shown(&selection).model?;
                let typed = effort_button::typed(model, &main.words_in(main.menu_of()));
                let ruled = |one: &Trait| typed.filter(|(ruled, _)| *ruled == one);
                // None of the choices of a list that is locked can have the keyboard.
                let one = { model.traits.iter() }
                    .find(|one| !matches!(ruled(one), Some((_, Typed::Body))))?;
                let set = chosen(&selection, one).filter(|_| ruled(one).is_none());
                let set = set.or_else(|| one.offered().next())?;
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
        // The card has this list while it lies over the window.
        Menu::Branch if branch_menu_view::on_card(main) => {
            pane_view::focus_card(main, tx, branch_menu_view::SEARCH);
        }
        Menu::Branch => pane_view::focus(main, tx, branch_menu_view::SEARCH),
    }
}

/// A part with its sign alone, which the names of the branch and the model are cut down to.
const SIGN: f32 = 23.0;
/// What an account's tab adds to it.
const TAB: f32 = 16.0;
/// What the badge of a model that is unavailable adds, with the gaps beside the words.
const UNAVAILABLE: f32 = 78.0;

/// A small word in a frame (`Badge`, outlined).
fn tag(look: &Look, words: &str) -> El {
    row()
        .h(16.0)
        .px(4.0)
        .radius(5.0)
        .shrink_by(0.0)
        .items_center()
        .border(1.0, look.line)
        .child(text(words.to_owned()).font(TAG).color(look.muted))
}

const TAG: TextStyle = TextStyle::new(10.0, 500.0);

/// One of several models, which has no badge of its own to say that it is unavailable.
fn named(main: &Main, one: &ModelSelection) -> String {
    let name = main.model_name(one);
    match main.catalog().shown(one).unavailable {
        true => format!("{name} (Unavailable)"),
        false => name.to_owned(),
    }
}

/// What the model button says to the pointer and the screen reader, where that is more than its
/// words: the account's whole name, or every one of several models with its account.
fn said(
    main: &Main,
    several: Option<&[ModelSelection]>,
    words: &str,
    account: Option<Account>,
) -> Option<String> {
    let Some(several) = several else {
        return account.map(|account| format!("{words}, {}", account.name));
    };
    let one = |one: &ModelSelection| {
        let name = named(main, one);
        match agent_sign::account(main, &one.instance_id) {
            Some(account) => format!("{name} ({})", account.name),
            None => name,
        }
    };
    Some(several.iter().map(one).collect::<Vec<_>>().join(", "))
}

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
    let shown = main.catalog().shown(&selection);
    let several = main.several_models().filter(|_| of.is_none());
    let names: Option<Vec<String>> =
        several.map(|several| several.iter().map(|one| named(main, one)).collect());
    let unavailable = shown.unavailable && names.is_none();
    let model_words = match &names {
        Some(names) => many::label(&names.iter().map(String::as_str).collect::<Vec<_>>()),
        None => shown.words.into_owned(),
    };
    // The effort with the speed and Ultracode; of a model that is unavailable, what was chosen.
    let option = match shown.model {
        Some(model) => {
            let as_bars = preferences::effort_bars(main.device());
            effort_button::said(model, &selection, &main.words_in(of), as_bars)
        }
        None => {
            let saved = main.catalog().saved(&selection);
            saved.map(|saved| effort_button::said_of_saved(&saved, &selection))
        }
    };
    let agent = |instance: &str| {
        let driver = agent_sign::driver(main, instance);
        agent_sign::of_agent(look, main, Some(instance), driver, 13.0)
    };
    let account = several.map_or_else(
        || agent_sign::account(main, &selection.instance_id),
        |_| None,
    );
    let ground = if of.is_some() {
        look.window
    } else {
        look.strip
    };
    // Several models: the signs of the first three, as the web app's.
    let agents: Vec<El> = match several {
        Some(several) => several
            .iter()
            .take(3)
            // Each in a place of its own, so that two of one kind are not taken for one.
            .map(|one| el().child(agent(&one.instance_id)))
            .collect(),
        // Which of two accounts it is, on the sign; several models show bare signs, as the web
        // app's do.
        None => {
            let sign = agent(&selection.instance_id);
            vec![agent_sign::beside(look, sign, account, ground)]
        }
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
            // A sign with a tab is wider, and the tab is not to be cut.
            let least = if account.is_some() { SIGN + TAB } else { SIGN };
            // The badge is left to the hint where the names are, and in a side chat, whose line has
            // the branch too and no room for it.
            let badge = unavailable && !narrow && of.is_none();
            let least = if badge { least + UNAVAILABLE } else { least };
            let part = part.shrink().min_w(least);
            let part = part.children(badge.then(|| {
                let badge = tag(look, "Unavailable").key("unavailable");
                badge.w(UNAVAILABLE - 10.0).justify_center()
            }));
            let whole = if unavailable {
                format!("{model_words} (Unavailable)")
            } else {
                model_words
            };
            let whole_said = said(main, several, &whole, account);
            match whole_said.or(unavailable.then_some(whole)) {
                // The account, or all of the models, where the words say less.
                Some(said) => part.label(format!("Model: {said}")).help(said),
                None => part,
            }
        })
        .children(option.map(|said| {
            let sign = match said.bars {
                // The bars say it; the name is left to the screen reader and the hint.
                Some(bars) => effort_bars(look, bars),
                None => drawn(look, &icons::GAUGE),
            };
            let words = if narrow {
                String::new()
            } else {
                said.words.join(" ")
            };
            let part = self::opens(
                look,
                main,
                (of, Menu::Options),
                "Effort",
                vec![sign],
                (&said.detail, &words),
            );
            let workflows = said.ultracode.then(|| drawn(look, &icons::WORKFLOW));
            let part = part.children(workflows.map(|sign| sign.key("ultracode")));
            // The hint says what the button only draws.
            if words.is_empty() || words == said.detail {
                part
            } else {
                part.help(said.detail)
            }
        }))
        .child(opens(
            Menu::Access,
            "Access",
            vec![drawn(look, access_sign(access))],
            access_words(access),
        ))
}

/// One choice of a list. `usual`: the one that counts while none is chosen, which says so.
fn item(
    look: &Look,
    main: &Main,
    key: String,
    (words, usual): (&str, bool),
    on: bool,
    choose: impl Fn(&mut Main) + 'static,
) -> El {
    let line = row()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .children(usual.then(|| tag(look, "Default")))
        .child(el().grow(1.0))
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)));
    let line = takes(look, main, line, key, words, on, choose);
    if usual {
        line.description("Default")
    } else {
        line
    }
}

/// One access mode of the strip: its sign alone, in the web app's order.
fn segment(look: &Look, main: &Main, mode: &'static str, words: &str, on: bool) -> El {
    let ink = if on { look.text } else { look.muted };
    let sign = row()
        .h(24.0)
        .grow(1.0)
        .center()
        .radius(6.0)
        .child(icon(access_sign(mode), 14.0).color(ink));
    let sign = if on { sign.fill(look.hover) } else { sign };
    // The mark of the pointer and the arrows is the outer one, so that it shows on the chosen too.
    let line = row().grow(1.0).radius(6.0).child(sign);
    let line = takes(look, main, line, format!("access:{mode}"), words, on, {
        move |main| main.choose_access(mode)
    });
    line.description(access_says(mode))
}

/// `line` as what a list chooses from, by the pointer and the keys.
fn takes(
    look: &Look,
    main: &Main,
    line: El,
    key: String,
    words: &str,
    on: bool,
    choose: impl Fn(&mut Main) + 'static,
) -> El {
    // By which line has the keyboard, not by its ring: a list a press opened shows none.
    let marked = main.line_focused() == Some(key.as_str());
    let line = line.key(key.clone());
    let line = keyboard_follows(line, key.clone())
        .on_focus_change(move |app: &mut App, on: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.line_focus(&key, on);
            }
        })
        .role("menuitemradio")
        .focusable(true)
        .label(words.to_owned())
        .checked(on)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let own = main.menu_of().is_none();
                choose(main);
                // The list is gone; the keyboard goes back to the message field.
                if own && main.menu().is_none() {
                    composer::focus(main, tx);
                }
            }
        });
    if marked { line.fill(look.hover) } else { line }
}

/// A line of one of the lists, which takes the keyboard from a pointer that moves over it, as the
/// web app's menu: the line marked is the one Return takes. A pointer that only rests does nothing.
pub(crate) fn keyboard_follows(line: El, key: String) -> El {
    line.on_pointer_move_local(move |app: &mut App, _: PointerEvent, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            give_keyboard(main, tx, &key);
        }
    })
}

/// The keyboard to the line of an open list, but not out of a text that is being typed.
pub(crate) fn give_keyboard(main: &Main, tx: &mut Tx, key: &str) {
    if !tx.text_focused() {
        pane_view::focus(main, tx, key);
    }
}

/// Under the strip: the name of the mode the keyboard or the pointer is on, else of the chosen
/// one, and what it allows (`ComposerPermissionsSection`).
fn says(look: &Look, mode: &str, chosen: bool) -> [El; 2] {
    let ink = if chosen { look.text } else { look.muted };
    let name = text(access_words(mode)).font(SMALL).color(ink);
    [
        row().key("access-name").px(8.0).pt(6.0).child(name),
        // Room for two lines, so that nothing moves while the arrows go through the strip.
        col().key("access-says").px(8.0).pt(2.0).min_h(36.0).child(
            text(access_says(mode))
                .font(TINY)
                .color(look.muted)
                .wrap()
                .min_w(0.0),
        ),
    ]
}

/// One choice of a list that cannot be taken now.
fn off(look: &Look, key: String, words: &str) -> El {
    row()
        .key(key)
        .role("menuitemradio")
        .label(words.to_owned())
        .checked(false)
        .disabled(true)
        .h(28.0)
        .px(8.0)
        .items_center()
        .opacity(0.5)
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .grow(1.0),
        )
}

const ULTRATHINK_IN_TEXT: &str =
    "Your prompt contains \"ultrathink\" in the text. Remove it to change this option.";

/// Why the choices under a heading cannot be taken.
fn note(look: &Look, words: &str) -> El {
    col().px(8.0).pb(6.0).child(
        text(words.to_owned())
            .font(TINY)
            .color(look.muted)
            .wrap()
            .min_w(0.0),
    )
}

fn heading(look: &Look, words: &str) -> El {
    row()
        .h(24.0)
        .px(8.0)
        .items_center()
        .child(text(words.to_owned()).font(TINY).color(look.muted))
}

/// The branches' list on the thread details card, where it opens under the branch's row.
pub(crate) fn card_branches(look: &Look, main: &Main, now: Millis) -> El {
    col()
        .key("menu")
        .role("menu")
        .label("Branch")
        .focus_group()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(branch_menu_view::view(look, main, now))
}

/// The open list of the message field, if there is one, and what closes it on a press beside it.
/// It floats over the button that opened it. A press on what is drawn after these two, such as the
/// buttons of the line, is that thing's own; `before` is the key of something drawn before them.
/// `details`: the card stands beside the conversation, so the field's line has no branch button.
pub fn menu(
    look: &Look,
    main: &Main,
    now: Millis,
    before: String,
    details: bool,
) -> Option<[El; 2]> {
    let menu = main.menu()?;
    let selection = main.menu_selection()?;
    let provider = main.catalog().provider(&selection.instance_id);
    let mut rows = Vec::new();
    let (name, body) = match menu {
        Menu::Model => ("Model", Some(model_picker_view::view(look, main))),
        Menu::Options => {
            let shown = main.catalog().shown(&selection);
            let traits = shown.model.map_or(&[][..], |model| &model.traits);
            let words = main.words_in(main.menu_of());
            let typed = { shown.model }.and_then(|model| effort_button::typed(model, &words));
            // What was chosen for a model that is unavailable is only told.
            let saved = main.catalog().saved(&selection);
            for one in saved.iter().flat_map(|model| &model.traits) {
                rows.push(heading(look, &one.label));
                let choice = chosen(&selection, one);
                rows.extend(choice.map(|choice| {
                    note(look, &choice.label)
                        .key(format!("saved:{}", one.id))
                        .role("menuitemradio")
                        .label(choice.label.clone())
                        .checked(true)
                        .disabled(true)
                }));
            }
            for one in traits {
                rows.push(heading(look, &one.label));
                let typed = typed.filter(|(ruled, _)| *ruled == one);
                let locked = typed.is_some_and(|(_, place)| place == Typed::Body);
                if locked {
                    rows.push(note(look, ULTRATHINK_IN_TEXT));
                }
                let set = chosen(&selection, one).filter(|_| typed.is_none());
                for choice in one.offered() {
                    let (id, value) = (one.id.clone(), choice.value.clone());
                    let on = set.is_some_and(|set| set.value == choice.value);
                    let key = format!("option:{id}:{}", choice.label);
                    if locked {
                        rows.push(off(look, key, &choice.label));
                        continue;
                    }
                    // A switch has no usual side (`TraitsMenuContent`).
                    let usual = one.select && choice.is_default;
                    let words = (choice.label.as_str(), usual);
                    rows.push(item(look, main, key, words, on, move |main| {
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
            rows.push(heading(look, "Access"));
            let mut strip = Vec::new();
            for (mode, words) in MODES {
                let taken = match &any {
                    Some(modes) => modes.contains(&mode),
                    None => provider.is_none_or(|provider| provider.modes.contains(&mode)),
                };
                if !taken {
                    continue;
                }
                strip.push(segment(look, main, mode, words, access == Some(mode)));
            }
            let strip = row()
                .key("access-strip")
                .padding(2.0)
                .radius(8.0)
                .fill(look.hover)
                .children(strip);
            rows.push(col().px(8.0).child(strip));
            // Of the line the keyboard is on, else of the chosen one.
            let under = main
                .line_focused()
                .and_then(|key| key.strip_prefix("access:"));
            if let Some(mode) = under.or(access) {
                rows.extend(says(look, mode, access == Some(mode)));
            }
            ("Access", None)
        }
        Menu::Branch => ("Branch", Some(branch_menu_view::view(look, main, now))),
    };
    let width = match menu {
        Menu::Model | Menu::Branch => WIDE,
        Menu::Options => EFFORT,
        Menu::Access => ACCESS,
    };
    let body = body.unwrap_or_else(|| {
        // As long as the window has room for (`max-h-(--available-height)`).
        col()
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            // What is hidden under an edge is seen to go on there, also where a line ends at it.
            .scroll_edge_fade(FADE)
            .scroll_margin(FADE)
            .px(8.0)
            .py(6.0)
            .children(rows)
            // Last: it gives back a box around the one that scrolls.
            .scroll_bar_styled(
                ScrollBarStyle::native(look.muted, look.text)
                    .inside()
                    .always_visible(),
            )
            .shrink()
            .min_h(0.0)
    });
    // As the web app places them: above the button, at its left edge. The branches stand at the
    // composer's left edge (`BranchToolbarBranchSelector.tsx:1150`).
    let anchor = match menu {
        Menu::Branch if main.menu_of().is_none() => pane_view::way_back(main, "written"),
        _ => anchor(main, main.menu_of(), menu),
    };
    let at = popover::At {
        anchor,
        side: Side::Top,
        align: Align::Start,
    };
    let prefix = if main.menu_of().is_some() {
        "side-"
    } else {
        ""
    };
    // Without a button, the branches' list was opened by the keys.
    let button = menu != Menu::Branch || main.menu_of().is_some() || !details;
    let opener = button.then(|| format!("{prefix}{}", name.to_lowercase()));
    let panel = popover::popover::<App>(look.paint(), at, "menu")
        .key("menu")
        .label(name)
        .w(width)
        .returns_when_left(close, opener)
        .child(body);
    // The arrows move among a list's lines and Return takes one, which Rune does for a group that
    // says it is a menu. The model picker's search keeps the keys to itself.
    let panel = match menu {
        Menu::Model => panel,
        Menu::Options | Menu::Branch => panel.focus_group(),
        // The strip lies along, and up and down go on in it as in any menu.
        Menu::Access => panel.focus_group().focus_group_axis(FocusGroupAxis::Both),
    };
    let mut over = Vec::new();
    // The pane cuts the scrim; a press on the rest of the window closes the list too. A side chat
    // stands beside the pane.
    if main.menu_of().is_none() {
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
/// `ModelPickerContent.tsx:979`), the options (`w-60`, `ComposerModelEffort.tsx`) and the access
/// modes (`w-72` and the popup's own edge, `ComposerFooterControls.tsx`).
const WIDE: f32 = 360.0;
const EFFORT: f32 = 240.0;
const ACCESS: f32 = 296.0;
/// How far a list fades at an edge that hides more of it.
const FADE: f32 = 24.0;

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

/// Closes the open list, and leaves the keyboard where it is.
pub(crate) fn close(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.close_menu();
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
