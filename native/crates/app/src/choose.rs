//! What the next message runs with, under the field: model, its options and access, each with a
//! list that floats above its button. The branch is here too while the details card, which has it,
//! is not shown.

use rune::{
    Align, El, FocusGroupAxis, Icon, Key, KeyEvent, PointerEvent, ScrollSpec, Side, Tx, col, el,
    icon, row, text,
};
use rune_kit::{ScrollBar, ScrollBarStyle};
use talia_native_client::catalog::MODES;
use talia_native_client::time::Millis;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{many, preferences};
use talia_native_parts::badge::{Badge, Size, Tone};
use talia_native_parts::popover;

use crate::agent_sign::Account;
use crate::app::model_picker::Whose;
use crate::app::{App, Main};
use crate::field::Menu;
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::model_picker_view::may_close;
use crate::{
    agent_sign, branch_menu_view, composer, icons, model_options_view, model_picker_view,
    pane_view, spread_view, starts_view,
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
    let part = { hint.into_iter() }.fold(part, El::help);
    let key = format!("{prefix}{}", name.to_lowercase());
    let open = main.menu() == Some(menu) && main.menu_of() == of;
    button(part, key, format!("{name}: {words}"), open).on_press(
        move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_menu_of(side.as_deref(), menu);
                focus_list(main, tx, false);
            }
        },
    )
}

/// A part under the field as the button of its list.
fn button(part: El, key: String, said: String, open: bool) -> El {
    part.key(key)
        .role("button")
        .focusable(true)
        .label(said)
        .expanded(open)
}

/// The key of the mark over the button that opens a list, which the list floats over.
fn anchor(main: &Main, of: Option<&str>, menu: Menu) -> String {
    let name = match menu {
        Menu::Model => "model",
        Menu::Options => "effort",
        Menu::Access => "access",
        Menu::Branch => "branch",
        Menu::Workspace => "workspace",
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
                let words = main.words_in(main.menu_of());
                model_options_view::first_line(main.catalog(), &selection, &words)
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
        Menu::Workspace => {
            let key = workspace_line(main.chooses_new_worktree());
            pane_view::focus_now(main, tx, key, ring);
        }
    }
}

/// A part with its sign alone, which the names of the branch and the model are cut down to.
const SIGN: f32 = 23.0;
/// What an account's tab adds to it.
const TAB: f32 = 16.0;
/// What the badge of a model that is unavailable adds, with the gaps beside the words.
const UNAVAILABLE: f32 = 78.0;

/// A small word in a frame (`Badge`, outlined).
pub(crate) fn tag(look: &Look, words: &str) -> El {
    Badge::new(words)
        .tone(Tone::Outline)
        .size(Size::Small)
        .build(look.paint())
}

/// Whether the program does not have this model now, which only the server can say.
fn is_unavailable(main: &Main, one: &ModelSelection) -> bool {
    !main.draws_kept() && main.catalog().shown(one).unavailable
}

/// One of several models, which has no badge of its own to say that it is unavailable.
fn named(main: &Main, one: &ModelSelection) -> String {
    let name = main.model_name(one);
    match is_unavailable(main, one) {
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
        // What an agent may do is not to be overlooked: in a side chat it keeps its words, and the
        // model's name gives way to them.
        let keeps = menu == Menu::Model || of.is_some() && menu == Menu::Access;
        let shown = if narrow && !keeps { "" } else { words };
        opens(look, main, (of, menu), name, signs, (words, shown))
    };
    // Closer together in a narrow side chat, which says more than signs.
    let (aside, gap) = if narrow && of.is_some() {
        (4.0, 4.0)
    } else {
        (12.0, 8.0)
    };
    let line = row().h(30.0).px(aside).gap(gap);
    let line = line.items_center().justify_end();
    let row_of = match of {
        Some(side) => main.view.shell.thread(side).map(|row| &**row),
        None => main.thread_row(),
    };
    let Some(thread) = row_of else {
        return line;
    };
    let selection = main.selection_of(thread);
    let access = main.access_of(thread);
    let access = opens(
        Menu::Access,
        "Access",
        vec![drawn(look, access_sign(access))],
        access_words(access),
    );
    if main.config_to_come() {
        // The model's name, its account and its effort come together, and push nothing.
        return line.child(access);
    }
    let shown = main.drawn_catalog().shown(&selection);
    let several = main.several_models().filter(|_| of.is_none());
    let names: Option<Vec<String>> =
        several.map(|several| several.iter().map(|one| named(main, one)).collect());
    let unavailable = names.is_none() && is_unavailable(main, &selection);
    let model_words = match &names {
        Some(names) => many::label(&names.iter().map(String::as_str).collect::<Vec<_>>()),
        None => shown.words.into_owned(),
    };
    let as_bars = preferences::effort_bars(main.device());
    let option = model_options_view::said(
        main.drawn_catalog(),
        &selection,
        &main.words_in(of),
        as_bars,
    );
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
            // It is drawn from what this device kept, and its list is the server's.
            if main.draws_kept() {
                let help = format!("{}\nCan be changed once connected", said.detail);
                // With the keyboard one still comes to it, and hears why.
                return part
                    .aria_disabled(true)
                    .help(help)
                    .on_press(|_: &mut App| {});
            }
            // The hint says what the button only draws.
            if words.is_empty() || words == said.detail {
                part
            } else {
                part.help(said.detail)
            }
        }))
        .child(access)
}

const CONTEXT_BRANCH: &str = "context-branch";
const CONTEXT_WORKSPACE: &str = "context-workspace";
const CARD_WORKSPACE: &str = "card-started-workspace";

fn workspace_line(worktree: bool) -> &'static str {
    if worktree {
        "workspace:worktree"
    } else {
        "workspace:checkout"
    }
}

/// The button of a started thread that can still be moved to a new worktree.
pub(crate) fn started_workspace(look: &Look, main: &Main, card: bool) -> El {
    let (words, sign) = if main.chooses_new_worktree() {
        ("New worktree", &icons::FOLDER_GIT)
    } else {
        ("Current checkout", &icons::FOLDER)
    };
    // On the card it is a row as the others there, with the arrow of one that opens a list
    // (`ThreadDetailsControl part="select"`); under the field it has none, as in the web app.
    let (key, part) = if card {
        let words = text(words).font(SMALL_MEDIUM).color(look.title).truncate();
        let row = row().h(28.0).px(10.0).gap(10.0).items_center().radius(6.0);
        let row = row
            .hover_fill(look.hover)
            .child(icon(sign, 16.0).color(look.muted))
            .child(words.grow(1.0).min_w(0.0))
            .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted));
        (CARD_WORKSPACE, row)
    } else {
        let signs = vec![drawn(look, sign)];
        (CONTEXT_WORKSPACE, part(look, signs, words))
    };
    let open = main.menu() == Some(Menu::Workspace);
    let said = format!("Work in: {words}");
    button(part, key.to_owned(), said, open).on_press(|app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_menu(Menu::Workspace);
            focus_list(main, tx, false);
        }
    })
}

/// The strip that stays under the field of a started thread (`BranchToolbar.tsx`): the machine
/// where there are several, the checkout, and the branch with its list.
pub(crate) fn context(
    look: &Look,
    app: &App,
    main: &Main,
    details: bool,
    narrow: bool,
) -> Option<El> {
    let thread = main.thread_row().filter(|_| main.keeps_context())?;
    let machine = app.only_machine(main);
    let repository = !thread.cwd.is_empty()
        && !main.git_is_not_ours()
        && main.git().is_none_or(|status| status.is_repo);
    if machine.is_none() && !repository {
        return None;
    }
    let offers = main.offers_workspace_choice();
    let checkout = repository.then(|| {
        if offers {
            return started_workspace(look, main, false);
        }
        let words = main.checkout_words(thread);
        row()
            .key("context-checkout")
            .label(words.to_owned())
            .min_w(0.0)
            .child(
                text(words.to_owned())
                    .font(TINY_MEDIUM)
                    .color(look.muted)
                    .truncate(),
            )
    });
    // Whether the details card has the list that is open, or would get it by a key.
    let on_card = (details || main.card_floats()) && main.card_shows("branch");
    let branch = main.branch_of(thread).filter(|_| repository).map(|words| {
        let shown = if narrow { "" } else { words };
        let part = part(look, vec![drawn(look, &icons::BRANCH)], shown);
        let listed = main.menu() == Some(Menu::Branch) && main.menu_of().is_none();
        let open = listed && (main.menu_under || !on_card);
        let said = format!("Branch: {words}");
        let part = button(part, CONTEXT_BRANCH.to_owned(), said, open)
            .shrink()
            .min_w(SIGN);
        if let Some(why) = main.branch_waits() {
            return part.focusable(false).aria_disabled(true).help(why);
        }
        part.on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                // The card's list is another one: it closes, and this one opens at once.
                let card = on_card && !main.menu_under && main.menu_of().is_none();
                if card && main.menu() == Some(Menu::Branch) {
                    main.close_menu();
                }
                main.open_menu(Menu::Branch);
                main.menu_under = true;
                focus_list(main, tx, false);
            }
        })
    });
    let strip = row()
        .key("context")
        .h(28.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .children(machine.map(|(name, connected)| spread_view::only(look, name, connected)))
        .children(checkout)
        .child(el().grow(1.0))
        .children(branch);
    Some(strip)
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
    let line = takes(
        look,
        main,
        Whose::Message,
        line,
        (format!("access:{mode}"), words),
        on,
        move |main| main.choose_access(mode),
    );
    line.description(access_says(mode))
}

/// `line` as what a list chooses from, by the pointer and the keys.
pub(crate) fn takes(
    look: &Look,
    main: &Main,
    whose: Whose,
    line: El,
    (key, words): (String, &str),
    on: bool,
    choose: impl Fn(&mut Main) + 'static,
) -> El {
    // By which line has the keyboard, not by its ring: a list a press opened shows none.
    let marked = main.line_focused() == Some(key.as_str());
    let line = line.key(key.clone());
    let line = keyboard_follows(line, whose, key.clone())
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
                if whose == Whose::Message && main.menu_of().is_some() {
                    choose(main);
                } else {
                    // The list is gone; the keyboard goes back to where it was opened from.
                    may_close(main, whose, tx, &choose);
                }
            }
        });
    if marked { line.fill(look.hover) } else { line }
}

/// A line of one of the lists, which takes the keyboard from a pointer that moves over it, as the
/// web app's menu: the line marked is the one Return takes. A pointer that only rests does nothing.
fn keyboard_follows(line: El, whose: Whose, key: String) -> El {
    line.on_pointer_move_local(move |app: &mut App, _: PointerEvent, tx: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        match whose {
            Whose::Message => give_keyboard(main, tx, &key),
            Whose::Place if tx.text_focused() => {}
            Whose::Place => model_picker_view::focus(main, whose, tx, &key, false),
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

pub(crate) fn heading(look: &Look, words: &str) -> El {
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

/// The rows of a list, which scroll where the window has no room for them all
/// (`max-h-(--available-height)`).
pub(crate) fn scrolled(look: &Look, rows: Vec<El>) -> El {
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
        Menu::Model => (
            "Model",
            Some(model_picker_view::view(look, main, Whose::Message)),
        ),
        Menu::Options => {
            let words = main.words_in(main.menu_of());
            rows.extend(model_options_view::rows(
                look,
                main,
                Whose::Message,
                main.catalog(),
                &selection,
                &words,
            ));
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
        Menu::Workspace => {
            let chosen = main.chooses_new_worktree();
            for (worktree, words) in [(false, "Current checkout"), (true, "New worktree")] {
                let key = workspace_line(worktree).to_owned();
                let line =
                    starts_view::line(look, main, key, words.to_owned(), Some(chosen == worktree))
                        .child(text(words).font(SMALL).color(look.text))
                        .on_press(move |app: &mut App, _: &mut Tx| {
                            if let Some(main) = app.main_mut() {
                                main.choose_started_workspace(worktree);
                            }
                        });
                rows.push(line);
            }
            ("Work in", None)
        }
    };
    let width = match menu {
        Menu::Model | Menu::Branch => WIDE,
        Menu::Options => EFFORT,
        Menu::Access | Menu::Workspace => ACCESS,
    };
    let body = body.unwrap_or_else(|| scrolled(look, rows));
    // As the web app places them: above the button, at its left edge. The branches stand at the
    // composer's left edge (`BranchToolbarBranchSelector.tsx:1150`).
    let anchor = match menu {
        Menu::Branch | Menu::Workspace if main.menu_of().is_none() => {
            pane_view::way_back(main, "written")
        }
        _ => anchor(main, main.menu_of(), menu),
    };
    let at = popover::At {
        anchor: anchor.into(),
        side: Side::Top,
        align: Align::Start,
    };
    let prefix = if main.menu_of().is_some() {
        "side-"
    } else {
        ""
    };
    // Without a button, the branches' list was opened by the keys.
    let own_branch = menu == Menu::Branch && main.menu_of().is_none();
    let button = !own_branch || !details || main.keeps_context();
    let opener = button.then(|| match own_branch && main.keeps_context() {
        true => CONTEXT_BRANCH.to_owned(),
        false => format!("{prefix}{}", name.to_lowercase()),
    });
    let opener = match menu {
        Menu::Workspace if main.keeps_context() => Some(CONTEXT_WORKSPACE.to_owned()),
        Menu::Workspace => Some(CARD_WORKSPACE.to_owned()),
        _ => opener,
    };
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
        Menu::Options | Menu::Branch | Menu::Workspace => panel.focus_group(),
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
pub(crate) const WIDE: f32 = 360.0;
pub(crate) const EFFORT: f32 = 240.0;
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
