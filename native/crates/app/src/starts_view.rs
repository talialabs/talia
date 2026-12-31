//! Other ways to start a thread: without a project, from a pull request, in an earlier worktree:
//! what is drawn.

mod approval;
mod create;
mod pull;
mod repositories;

pub(crate) use create::sources;

/// A card in the middle of the window, over it.
fn over(key: &str, card: El) -> El {
    col()
        .key(key.to_owned())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .px(24.0)
        .fill(Color::BLACK.alpha(0.35))
        .hit()
        .child(card)
}

/// A switch of a form that adds a project, with its title and a line under it.
fn switch_line(
    look: &Look,
    key: &str,
    title: &str,
    said: &str,
    on: bool,
    press: fn(&mut Main),
) -> El {
    let turn = switch(look, on)
        .key(format!("{key}-switch"))
        .label(title.to_owned())
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.adding_main() {
                press(main);
            }
        });
    row()
        .key(key.to_owned())
        .gap(10.0)
        .items_center()
        .child(turn)
        .child(
            col()
                .gap(2.0)
                .min_w(0.0)
                .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
                .child(
                    text(said.to_owned())
                        .font(TINY)
                        .color(look.muted)
                        .truncate(),
                ),
        )
}

/// The dialog that checks a pull request out for the new thread that is open.
pub(crate) fn checkout(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let mut layer = Vec::new();
    pull::dialog(app, main, dark, &mut layer);
    layer
}

/// The other open dialog of a start, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, high: f32, layer: &mut Vec<El>) {
    create::dialog(app, main, dark, layer);
    approval::dialog(app, main, dark, high, layer);
}

use rune::{
    Align, Color, El, Icon, Key, KeyEvent, PointerEvent, ScrollSpec, Side, TextEdit, Tx, col, el,
    icon, row, text,
};
use rune_kit::TextInput;
use talia_native_client::starts::{self, Previous};
use talia_native_client::threads::{Mode, Ref};
use talia_native_client::time::{Millis, age};
use talia_native_parts::popover;

use crate::app::threads::{Draft, Menu};
use crate::app::{App, Main, Screen};
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::settings_page::switch;
use crate::{choose, composer, draft_heading_view, icons, pane_view};

/// The words of the branch button, and of the menu it opens.
pub(crate) fn branch_name(draft: &Draft) -> &'static str {
    if draft.chooses_base() {
        "Base branch"
    } else {
        "Branch"
    }
}

pub(crate) fn query(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.starts.search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn typed(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.starts.lit = None;
        main.search_refs();
        tx.scroll_into_view(LIST_TOP);
    }
}

/// The top of the list of refs: typing takes it back there.
const LIST_TOP: &str = "refs-top";

/// The fill of the line Return takes.
fn mark(line: El, look: &Look, lit: bool) -> El {
    if lit { line.fill(look.hover) } else { line }
}

/// Refs in their groups, narrowed to those the typed words name, as they are or as a ref's name
/// would have them (`shouldIncludeBranchPickerItem`).
pub(crate) fn narrowed<'a>(refs: &'a [Ref], typed: &str) -> Vec<(&'static str, Vec<&'a Ref>)> {
    let typed = typed.trim().to_lowercase();
    let named = starts::new_ref_name(&typed);
    let mut groups = starts::grouped(refs);
    for (_, refs) in &mut groups {
        refs.retain(|one| {
            let name = one.name.to_lowercase();
            name.contains(&typed) || !named.is_empty() && name.contains(&named)
        });
    }
    groups.retain(|(_, refs)| !refs.is_empty());
    groups
}

/// The refs the list shows: as the web app, the page it has is narrowed by what is typed, so the
/// page of what was typed before offers nothing the words do not name.
fn shown_refs(main: &Main) -> Vec<(&'static str, Vec<&Ref>)> {
    let list = main.starts.list.as_ref();
    let Some(refs) = list.and_then(|list| list.refs.as_ref()) else {
        return Vec::new();
    };
    narrowed(&refs.refs, &main.starts.search.text)
}

/// The name of the ref the list offers to make of what is typed.
fn offered_ref(main: &Main, draft: &Draft) -> Option<String> {
    let list = main.starts.list.as_ref();
    let name = starts::new_ref_name(&main.starts.search.text);
    let taken = list
        .and_then(|list| list.refs.as_ref())
        .is_some_and(|refs| refs.refs.iter().any(|one| one.name == name));
    let loading = list.is_some_and(|list| list.loading);
    let makes = !draft.chooses_base() && !main.session_denies_write();
    (makes && !name.is_empty() && !taken && !loading).then_some(name)
}

/// The keys of the lines that can be taken, in the order shown.
fn takeable(main: &Main, draft: &Draft) -> Vec<String> {
    let typed = pull::typed_key(main);
    let refs = shown_refs(main).into_iter().flat_map(|(_, refs)| refs);
    let refs = refs.filter(|one| main.draft_takes_ref(draft, one));
    let refs = refs.map(|one| format!("ref:{}", one.name));
    let pulls = main.offered_pulls().into_iter();
    let pulls = pulls.map(|one| format!("pull:{}", one.number));
    let made = offered_ref(main, draft).map(|_| "create-ref".to_owned());
    typed
        .into_iter()
        .chain(refs)
        .chain(pulls)
        .chain(made)
        .collect()
}

/// The line Return takes (`autoHighlight`): where the arrows stand, else the first of what the
/// typed words leave, else the chosen ref.
fn lit(main: &Main, draft: &Draft, lines: &[String]) -> Option<usize> {
    let at = |key: &str| lines.iter().position(|line| line == key);
    if let Some(at) = main.starts.lit.as_deref().and_then(at) {
        return Some(at);
    }
    if !main.starts.search.text.trim().is_empty() {
        return (!lines.is_empty()).then_some(0);
    }
    at(&format!("ref:{}", draft.base()?.name))
}

/// The keys of the search (`BranchPicker`).
fn list_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    if event.key == Key::Escape {
        main.threads.menu = None;
        composer::focus(main, tx);
        return true;
    }
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    if !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some(draft) = main.new_draft() else {
        return false;
    };
    let lines = takeable(main, draft);
    let at = lit(main, draft, &lines);
    if event.key == Key::Enter {
        // With nothing lit the web app's strip takes the first.
        if let Some(line) = lines.get(at.unwrap_or(0)) {
            take(app, line, tx);
        }
        return true;
    }
    let last = lines.len().saturating_sub(1);
    let next = match (event.key == Key::Down, at) {
        (true, Some(at)) if at < last => at + 1,
        (true, _) => 0,
        (false, Some(at)) if at > 0 => at - 1,
        (false, _) => last,
    };
    if let Some(line) = lines.get(next) {
        main.starts.lit = Some(line.clone());
        tx.scroll_into_view(line.clone());
    }
    true
}

/// Does what a press of the line does.
fn take(app: &mut App, line: &str, tx: &mut Tx) {
    if pull::take(app, line, tx) {
        return;
    }
    let Some(main) = app.main_mut() else {
        return;
    };
    if line == "create-ref" {
        let typed = main.starts.search.text.clone();
        main.create_ref(&typed);
    } else {
        let mut refs = shown_refs(main).into_iter().flat_map(|(_, refs)| refs);
        let name = line.strip_prefix("ref:");
        let Some(picked) = refs.find(|one| name == Some(one.name.as_str())) else {
            return;
        };
        let picked = picked.clone();
        main.pick_ref(picked);
    }
    composer::focus(main, tx);
}

/// Where an open list of a new thread stands, and what it was opened with.
pub(crate) struct Stands {
    pub side: Side,
    pub align: Align,
    pub width: f32,
    /// The key of its button, which has the keyboard again when Tab leaves the list.
    pub opener: &'static str,
}

/// The name of the mark over the button of a list, which the list floats over.
pub(crate) fn mark_of(menu: Menu) -> &'static str {
    match menu {
        Menu::Mode => "draft-mode-list",
        Menu::Base => "draft-base-list",
        Menu::Repositories => "draft-repositories-list",
        Menu::Machine => "draft-machine-list",
        Menu::Project => "draft-project-list",
    }
}

/// The same over the rows of the details card.
pub(crate) fn card_mark_of(menu: Menu) -> &'static str {
    match menu {
        Menu::Mode => "card-mode-list",
        Menu::Base => "card-base-list",
        _ => "card-machine-list",
    }
}

/// How wide the short lists stand, the one of refs (`w-80`) and one with a line for a worktree.
const NARROW: f32 = 208.0;
const WIDE: f32 = 320.0;
const LONG: f32 = 336.0;

fn stands(main: &Main, draft: &Draft, menu: Menu) -> Stands {
    let (align, width, opener) = match menu {
        Menu::Mode if main.previous_worktree().is_some() => (Align::Start, LONG, "env-mode"),
        Menu::Mode => (Align::Start, NARROW, "env-mode"),
        Menu::Base if draft.chooses_base() => (Align::End, WIDE, "base-branch"),
        Menu::Base => (Align::End, WIDE, "branch"),
        Menu::Repositories => (Align::Start, WIDE, "repositories"),
        // Room for "Auto balance unavailable" beside what "Auto balance" does.
        Menu::Machine => (Align::Start, LONG, "run-on"),
        Menu::Project => (Align::Start, 260.0, "run-on"),
    };
    let stands = Stands {
        side: Side::Top,
        align,
        width,
        opener,
    };
    if !main.draft_menu_on_card() {
        return stands;
    }
    Stands {
        side: Side::Bottom,
        align: Align::End,
        width,
        opener: match menu {
            Menu::Mode => "card-workspace",
            Menu::Base => "card-branch",
            _ => "card-machine",
        },
    }
}

/// A list of a new thread, floating at its button: nothing on the page moves for it.
pub(crate) fn float(
    look: &Look,
    main: &Main,
    menu: Menu,
    name: &str,
    stands: Stands,
    fill: impl FnOnce(El) -> El,
) -> [El; 2] {
    let mark = if main.draft_menu_on_card() {
        card_mark_of(menu)
    } else {
        mark_of(menu)
    };
    let at = popover::At {
        anchor: pane_view::way_back(main, mark).into(),
        side: stands.side,
        align: stands.align,
    };
    let panel = popover::popover::<App>(look.paint(), at, "menu")
        .key("draft-menu")
        .label(name.to_owned())
        .w(stands.width)
        .px(6.0)
        .py(6.0)
        .returns_when_left(
            |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.threads.menu = None;
                }
            },
            Some(stands.opener.to_owned()),
        );
    let room = pane_view::way_back(main, "room");
    let mut over: Vec<El> = popover::beyond("draft-menu", &room, dismiss).into();
    over.push(fill(panel));
    [
        popover::scrim("draft-menu-scrim", room, dismiss),
        popover::float("menu-over", over),
    ]
}

/// Closes the open list; the keyboard goes back to the message field.
fn dismiss(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.threads.menu = None;
        composer::focus(main, tx);
    }
}

pub(crate) fn heading(look: &Look, key: String, words: &str) -> El {
    row()
        .key(key)
        .h(22.0)
        .px(8.0)
        .items_center()
        .child(text(words.to_owned()).font(TINY_MEDIUM).color(look.muted))
}

/// A line of one of the lists; `on` is whether it has a check.
pub(crate) fn line(look: &Look, main: &Main, key: String, label: String, on: Option<bool>) -> El {
    taken_along(plain_line(key.clone(), label, on), look, main, key)
}

/// A line without a mark: how one is marked is its list's to say.
fn plain_line(key: String, label: String, on: Option<bool>) -> El {
    let line = row()
        .key(key)
        .role(if on.is_some() {
            "menuitemradio"
        } else {
            "menuitem"
        })
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(label)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center();
    match on {
        Some(on) => line.checked(on),
        None => line,
    }
}

/// The mark of the lists of a new thread: the lit line, which the pointer takes along.
fn taken_along(line: El, look: &Look, main: &Main, key: String) -> El {
    // By which line has the keyboard, not by its ring: a list a press opened shows none.
    let lit = main.starts.lit.as_deref() == Some(key.as_str());
    let line = mark(marked_by_pointer(line, key), look, lit);
    // While the keyboard is in a field (the filter of many repositories, "Base branch") no line
    // has it, and the pointer does not take it from there: what it is over lights up by itself.
    // The list of refs has its own lit line, which the pointer moves.
    let bare = !keeps_search(main) && main.starts.lit.is_none();
    if bare {
        line.hover_fill(look.hover)
    } else {
        line
    }
}

/// A pointer that moves over a line takes the mark along (`choose::keyboard_follows`). The list of
/// refs keeps the keyboard in its search, so there the lit line moves instead; "Load more" is not
/// a line Return takes, and leaves it where it was.
fn marked_by_pointer(line: El, key: String) -> El {
    let focused = key.clone();
    line.on_pointer_move_local(move |app: &mut App, _: PointerEvent, tx: &mut Tx| {
        let Some(main) = app.main_mut() else {
            return;
        };
        if keeps_search(main) {
            light(main, &key);
        } else {
            choose::give_keyboard(main, tx, &key);
        }
    })
    // The line the keyboard is on is the lit one, however it came there.
    .on_focus_change(move |app: &mut App, on: bool, _: &mut Tx| {
        let Some(main) = app.main_mut() else {
            return;
        };
        if on {
            light(main, &focused);
        } else if !keeps_search(main) && main.starts.lit.as_deref() == Some(focused.as_str()) {
            main.starts.lit = None;
        }
    })
}

/// The keyboard stays in the open list's search, and the lit line moves without it.
fn keeps_search(main: &Main) -> bool {
    matches!(main.threads.menu, Some(Menu::Base | Menu::Project))
}

fn light(main: &mut Main, key: &str) {
    if key != MORE_REFS && main.starts.lit.as_deref() != Some(key) {
        main.starts.lit = Some(key.to_owned());
    }
}

/// The line that asks for the next page of refs.
const MORE_REFS: &str = "more-refs";

pub(crate) fn words(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .font(TINY_MEDIUM)
        .color(look.text)
        .grow(1.0)
        .min_w(0.0)
        .truncate()
}

pub(crate) fn dim(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(TINY).color(look.muted)
}

/// "2h ago" and what the folder has changed.
fn about(main: &Main, previous: &Previous, now: Millis) -> String {
    let age = match age(previous.updated, now).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    };
    let changed = main.starts.folders.get(&previous.path);
    let changed = changed.and_then(|folder| folder.changed);
    match changed {
        Some(changed) => format!("{age} · {}", starts::changed_words(changed)),
        None => age,
    }
}

/// The line of an open list of the strip that takes the keyboard. The machines' is
/// `spread_view`'s.
pub(crate) fn first_line(main: &Main, menu: Menu) -> Option<String> {
    let draft = main.new_draft()?;
    match menu {
        Menu::Mode => Some(format!("mode:{}", draft.mode().words())),
        Menu::Base => Some("ref-search".to_owned()),
        Menu::Repositories => repositories::first_line(main),
        Menu::Project => Some(draft_heading_view::SEARCH.to_owned()),
        Menu::Machine => None,
    }
}

fn close_on_escape(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let escape = event.key == Key::Escape;
    if escape && let Some(main) = app.main_mut() {
        main.threads.menu = None;
        composer::focus(main, tx);
    }
    escape
}

/// The folder a thread works in where it gets no new one, and its sign.
pub(crate) fn here(draft: &Draft) -> (&'static str, &'static Icon) {
    if draft.held().is_some() {
        ("Current worktree", &icons::FOLDER_GIT)
    } else {
        (Mode::Checkout.words(), &icons::FOLDER)
    }
}

/// The workspaces, and the worktree of the project's last thread.
fn modes(app: &App, look: &Look, main: &Main, draft: &Draft, frame: El) -> El {
    let choice = |mode: Mode, name: &'static str, sign: &'static Icon| {
        let on = draft.mode() == mode;
        line(
            look,
            main,
            format!("mode:{}", mode.words()),
            name.into(),
            Some(on),
        )
        .child(icon(sign, 14.0).color(look.muted))
        .child(words(look, name))
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.choose_mode(mode);
                composer::focus(main, tx);
            }
        })
    };
    let (here, sign) = here(draft);
    let previous = main.previous_worktree().map(|previous| {
        let name = previous.name().to_owned();
        let meta = about(main, &previous, app.time());
        let label = format!("Previous worktree: {name}, {meta}");
        col()
            .key("previous")
            .child(heading(look, "heading".into(), "Previous worktree"))
            .child(
                line(look, main, "previous-worktree".into(), label, None)
                    .child(icon(&icons::BRANCH, 12.0).color(look.muted))
                    .child(words(look, &name))
                    .child(dim(look, &meta))
                    .on_press(|app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            main.use_previous_worktree();
                            composer::focus(main, tx);
                        }
                    }),
            )
    });
    frame
        .focus_group()
        .on_key_preview(close_on_escape)
        .child(heading(look, "workspace-head".into(), "Work in"))
        .child(choice(Mode::Checkout, here, sign))
        .child(choice(
            Mode::Worktree,
            Mode::Worktree.words(),
            &icons::FOLDER_GIT,
        ))
        .children(previous)
}

/// A ref's line in the list of a new thread or of a started one (`BranchPickerRefItem`); `root`
/// is the project's folder.
pub(crate) fn ref_row(
    look: &Look,
    key: String,
    one: &Ref,
    root: &str,
    chosen: bool,
    now: Millis,
) -> El {
    let name = one.name.clone();
    let badge = starts::badge(one, root);
    let default = one.is_default.then_some("default");
    let when = one.committed.filter(|_| !chosen).map(|seconds| {
        let age = age(seconds.saturating_mul(1000), now);
        dim(look, &age)
    });
    let label = { [Some(name.as_str()), badge, default].into_iter() }
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    let sign = if one.remote {
        &icons::CLOUD
    } else {
        &icons::BRANCH
    };
    plain_line(key, label, Some(chosen))
        .on_secondary_press(crate::small_menu_view::branch(&name))
        .child(icon(sign, 12.0).color(look.muted))
        .child(words(look, &name))
        .children(badge.map(|badge| dim(look, badge)))
        .children(default.map(|default| dim(look, default)))
        .children(chosen.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .children(when)
}

fn ref_line(
    look: &Look,
    main: &Main,
    draft: &Draft,
    one: &Ref,
    lit: Option<&str>,
    now: Millis,
) -> El {
    let chosen = draft.base().is_some_and(|base| base.name == one.name);
    let picked = one.clone();
    let key = format!("ref:{}", one.name);
    let lit = lit == Some(key.as_str());
    let still = main.starts.busy || !main.draft_takes_ref(draft, one);
    let line = ref_row(look, key.clone(), one, &draft.row.root, chosen, now);
    // A line that cannot be taken does not draw the mark to itself.
    let line = if still {
        line
    } else {
        taken_along(line, look, main, key)
    };
    mark(line, look, lit)
        .disabled(still)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pick_ref(picked.clone());
                composer::focus(main, tx);
            }
        })
}

/// The list of refs, with its search (`BranchPicker`).
fn branches(app: &App, look: &Look, main: &Main, draft: &Draft, frame: El) -> El {
    let field = TextInput::new(&main.starts.search)
        .label("Search refs")
        .placeholder("Search refs...")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(query)
        .on_change(typed)
        .build(&look.kit)
        .key("ref-search")
        .radius(7.0)
        .on_key_preview(list_key);
    let list = main.starts.list.as_ref();
    let refs = list.and_then(|list| list.refs.as_ref());
    let loading = list.is_some_and(|list| list.loading);
    let now = app.time();
    let root = &draft.row.root;
    let keys = takeable(main, draft);
    let lit = lit(main, draft, &keys).and_then(|at| keys.get(at));
    let lit = lit.map(String::as_str);
    let mut lines = Vec::new();
    lines.extend(pull::typed_line(look, main, root, lit));
    for (group, refs) in shown_refs(main) {
        lines.push(heading(look, format!("group:{group}"), group));
        lines.extend(
            refs.into_iter()
                .map(|one| ref_line(look, main, draft, one, lit, now)),
        );
    }
    lines.extend(pull::open_lines(look, main, root, lit));
    let typed = &main.starts.search.text;
    if let Some(name) = offered_ref(main, draft) {
        let words_of = format!("Create new ref \"{name}\"");
        let typed = typed.clone();
        let made = line(look, main, "create-ref".into(), words_of.clone(), None);
        lines.push(
            mark(made, look, lit == Some("create-ref"))
                .child(words(look, &words_of))
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.create_ref(&typed);
                        composer::focus(main, tx);
                    }
                }),
        );
    }
    let status = |key: &str, words: &str| {
        row()
            .key(key.to_owned())
            .role("status")
            .label(words.to_owned())
            .h(24.0)
            .px(8.0)
            .items_center()
            .child(dim(look, words))
    };
    if lines.is_empty() {
        let none = if loading {
            "Loading refs..."
        } else {
            "No refs found."
        };
        lines.push(status("none", none));
    } else if let Some(refs) = refs.filter(|refs| refs.next_cursor.is_some()) {
        let shown = format!("Showing {} of {} refs", refs.refs.len(), refs.total);
        if loading {
            lines.push(status("more", "Loading more refs..."));
        } else {
            lines.push(
                line(
                    look,
                    main,
                    MORE_REFS.into(),
                    format!("{shown}. Load more"),
                    None,
                )
                // No line Return takes, so the lit mark never comes here: its own, under the
                // pointer and when Tab does.
                .hover_fill(look.hover)
                .focus_fill(look.hover)
                .child(dim(look, &shown))
                .child(el().grow(1.0))
                .child(dim(look, "Load more"))
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.more_refs();
                    }
                }),
            );
        }
    }
    let origin = draft.chooses_base().then(|| {
        row()
            .key("from-origin")
            .role("button")
            .focusable(true)
            .label("Start worktree from remote")
            .checked(draft.from_origin())
            .h(30.0)
            .px(8.0)
            .mt(4.0)
            .gap(8.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            // The row is the switch that a reader is told of.
            .child(
                switch(look, draft.from_origin())
                    .focusable(false)
                    .a11y_hidden(),
            )
            .child(words(look, "Start from remote"))
            .child(dim(look, "fetches first"))
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.toggle_from_origin();
                    // The search keeps the keyboard, as in the web app.
                    pane_view::focus_now(main, tx, "ref-search", false);
                }
            })
    });
    let scroller = col()
        .key("refs")
        .role("list")
        .label("Refs")
        .max_h(224.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(el().key(LIST_TOP).w_full().h(0.0))
        .children(lines);
    frame.child(field).child(scroller).children(origin)
}

/// The open list of the strip. That of the projects is the heading's.
pub(crate) fn menu(app: &App, look: &Look, main: &Main, draft: &Draft) -> Option<[El; 2]> {
    let menu = main.draft_menu().filter(|menu| *menu != Menu::Project)?;
    let name = match menu {
        Menu::Mode => "Work in",
        Menu::Base => branch_name(draft),
        Menu::Repositories => "Repositories in the new worktree",
        Menu::Machine | Menu::Project => "Run on",
    };
    let fill = |frame: El| match menu {
        Menu::Mode => modes(app, look, main, draft, frame),
        Menu::Base => branches(app, look, main, draft, frame),
        Menu::Repositories => repositories::menu(look, main, draft, frame),
        Menu::Machine | Menu::Project => crate::spread_view::menu(app, look, main, frame),
    };
    let stands = stands(main, draft, menu);
    Some(float(look, main, menu, name, stands, fill))
}
