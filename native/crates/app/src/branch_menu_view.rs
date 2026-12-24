//! The list of branches under the field of a thread that has started, or in its details card:
//! what its folder has, the server's look for what is typed over it, and a new ref of those words
//! (`BranchToolbarBranchSelector`).

use rune::{El, Key, KeyEvent, PointerEvent, ScrollSpec, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_client::starts;
use talia_native_client::threads::Ref;
use talia_native_client::time::Millis;

use crate::app::starts::BLOCKED;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::{composer, icons, keys, pane_view, starts_view};

/// The keyboard starts in the search.
pub(crate) const SEARCH: &str = "ref-search";

/// The open list is that of the thread details card, over the window.
pub(crate) fn on_card(main: &Main) -> bool {
    main.card_floats() && main.card_shows("branch") && main.menu_of().is_none()
}

/// The refs of the list in their groups: what the folder has, or what the server found for the
/// typed words. None while the folder's are not there.
fn shown(main: &Main) -> Option<Vec<(&'static str, Vec<&Ref>)>> {
    let row = main.menu_row()?;
    let typed = main.starts.search.text.as_str();
    if typed.trim().is_empty() {
        let (cwd, branches) = &*main.view.branches;
        return (row.cwd == *cwd).then(|| starts_view::narrowed(branches, ""));
    }
    let list = main.starts.list.as_ref()?;
    let refs = list.refs.as_ref().filter(|_| list.cwd == row.cwd)?;
    Some(starts_view::narrowed(&refs.refs, typed))
}

/// The refs of the list one after another.
fn listed(main: &Main) -> impl Iterator<Item = &Ref> {
    let groups = shown(main).unwrap_or_default().into_iter();
    groups.flat_map(|(_, refs)| refs)
}

/// The name of the ref the list offers to make of what is typed.
fn offered(main: &Main) -> Option<String> {
    let name = starts::new_ref_name(&main.starts.search.text);
    let list = main.starts.list.as_ref()?;
    let taken = { list.refs.iter() }.any(|refs| refs.refs.iter().any(|one| one.name == name));
    (main.makes_refs() && !name.is_empty() && !taken && !list.loading).then_some(name)
}

/// The keys of the lines that can be taken, in the order shown.
fn takeable(main: &Main) -> Vec<String> {
    let row = main.menu_row();
    let open = |one: &&Ref| row.is_some_and(|row| main.takes_ref(row, one));
    let branches = listed(main).filter(open);
    let made = offered(main).map(|_| "create-ref".to_owned());
    branches
        .map(|one| format!("branch:{}", one.name))
        .chain(made)
        .collect()
}

/// The line Return takes: where the arrows stand, else the first of what the typed words leave,
/// else the branch that is checked out.
fn lit(main: &Main, lines: &[String]) -> Option<usize> {
    let at = |key: &str| lines.iter().position(|line| line == key);
    if let Some(at) = main.starts.lit.as_deref().and_then(at) {
        return Some(at);
    }
    if !main.starts.search.text.trim().is_empty() {
        return (!lines.is_empty()).then_some(0);
    }
    let checked_out = main.menu_row().and_then(|row| main.branch_of(row))?;
    at(&format!("branch:{checked_out}"))
}

fn typed(app: &mut App, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.search_branches();
    }
}

/// What a press of a line does, after which the field has the keyboard again.
fn take(app: &mut App, line: &str, tx: &mut Tx) {
    let Some(main) = app.main_mut() else {
        return;
    };
    let own = main.menu_of().is_none();
    if line == "create-ref" {
        let words = main.starts.search.text.clone();
        main.create_branch(&words);
    } else if let Some(name) = line.strip_prefix("branch:") {
        let Some(picked) = listed(main).find(|one| one.name == name).cloned() else {
            return;
        };
        main.take_ref(picked);
    }
    if own && main.menu().is_none() {
        composer::focus(main, tx);
    }
}

/// The keys of the search.
fn list_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        return crate::choose::key(app, event, tx);
    }
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    if !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    let lines = takeable(main);
    let at = lit(main, &lines);
    if event.key == Key::Enter {
        // With nothing lit, nobody has chosen a branch.
        if let Some(line) = at.and_then(|at| lines.get(at)) {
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

/// One line of the list.
fn line(look: &Look, key: String, words: &str, lit: bool, busy: bool) -> El {
    let taken = key.clone();
    let line = takes_the_mark(row().key(key.clone()), key)
        .role("menuitemradio")
        .focusable(true)
        .label(words.to_owned())
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .disabled(busy)
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .grow(1.0),
        )
        .on_press(keys::meant(move |app, tx| take(app, &taken, tx)));
    if lit { line.fill(look.hover) } else { line }
}

/// The search keeps the keyboard: a pointer that moves takes the lit line along, and so does Tab,
/// so that the line marked is the one Return takes.
fn takes_the_mark(line: El, key: String) -> El {
    let focused = key.clone();
    line.on_pointer_move_local(move |app: &mut App, _: PointerEvent, _: &mut Tx| {
        light(app, &key);
    })
    .on_focus_change(move |app: &mut App, on: bool, _: &mut Tx| {
        if on {
            light(app, &focused);
        }
    })
}

fn light(app: &mut App, key: &str) {
    if let Some(main) = app.main_mut()
        && main.starts.lit.as_deref() != Some(key)
    {
        main.starts.lit = Some(key.to_owned());
    }
}

fn status(look: &Look, words: &str) -> El {
    row()
        .key("refs-status")
        .role("status")
        .label(words.to_owned())
        .h(24.0)
        .px(8.0)
        .items_center()
        .child(text(words.to_owned()).font(TINY).color(look.muted))
}

/// The line of one ref of the list.
fn ref_line(look: &Look, main: &Main, one: &Ref, lit: Option<&str>, now: Millis) -> El {
    let key = format!("branch:{}", one.name);
    let lit = lit == Some(key.as_str());
    let row = main.menu_row();
    let root = row.map_or("", |row| row.root.as_str());
    let off = row.is_some_and(|row| !main.takes_ref(row, one));
    let taken = key.clone();
    let still = main.starts.busy || off;
    let line = starts_view::ref_row(look, key.clone(), one, root, one.current, now);
    let line = if still {
        line
    } else {
        takes_the_mark(line, key)
    };
    let line = line
        .disabled(still)
        .on_press(keys::meant(move |app, tx| take(app, &taken, tx)));
    if lit { line.fill(look.hover) } else { line }
}

/// The open list.
pub(crate) fn view(look: &Look, main: &Main, now: Millis) -> El {
    let field = TextInput::new(&main.starts.search)
        .label("Search refs")
        .placeholder("Search refs...")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(starts_view::query)
        .on_change(typed)
        .build(&look.kit)
        .key(SEARCH)
        .radius(7.0)
        .on_key_preview(list_key);
    let keys = takeable(main);
    let lit = lit(main, &keys).and_then(|at| keys.get(at));
    let lit = lit.map(String::as_str);
    let busy = main.starts.busy;
    let searching = !main.starts.search.text.trim().is_empty();
    let list = main.starts.list.as_ref().filter(|_| searching);
    let loading = list.is_some_and(|list| list.loading);
    let branches = shown(main);
    let mut lines = Vec::new();
    for (group, refs) in branches.iter().flatten() {
        let key = format!("refs-group:{group}");
        lines.push(starts_view::heading(look, key, group));
        lines.extend(refs.iter().map(|one| ref_line(look, main, one, lit, now)));
    }
    let blocked = |one: &Ref| {
        let row = main.menu_row();
        row.is_some_and(|row| main.ref_blocked(row, one))
    };
    if listed(main).any(blocked) {
        lines.push(starts_view::dim(look, BLOCKED).key("refs-blocked").px(8.0));
    }
    if searching && let Some(name) = offered(main) {
        let words = format!("Create new ref \"{name}\"");
        let lit = lit == Some("create-ref");
        lines.push(line(look, "create-ref".into(), &words, lit, busy));
    }
    let more = list.and_then(|list| list.refs.as_ref());
    if lines.is_empty() {
        lines.push(status(
            look,
            match (searching, loading, branches) {
                (true, true, _) => "Loading refs...",
                (true, false, _) => "No refs found.",
                (false, _, Some(_)) => "No other branch",
                (false, _, None) => "Loading…",
            },
        ));
    } else if loading {
        lines.push(status(look, "Loading more refs..."));
    } else if let Some(refs) = more.filter(|refs| refs.next_cursor.is_some()) {
        let shown = format!("Showing {} of {} refs", refs.refs.len(), refs.total);
        let more = row()
            .key("more-refs")
            .role("button")
            .focusable(true)
            .label(format!("{shown}. Load more"))
            .h(28.0)
            .px(8.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .child(text(shown).font(TINY).color(look.muted).grow(1.0))
            .child(text("Load more").font(TINY).color(look.muted))
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.more_refs();
                    // The row goes while the page is asked for.
                    if on_card(main) {
                        pane_view::focus_card_now(main, tx, SEARCH, false);
                    } else {
                        pane_view::focus_now(main, tx, SEARCH, false);
                    }
                }
            });
        lines.push(more);
    }
    col()
        .key("menu")
        .role("menu")
        .label("Branch")
        .focus_group()
        .px(8.0)
        .py(6.0)
        .gap(4.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(field)
        .child(
            col()
                .key("refs")
                .role("list")
                .label("Refs")
                .max_h(196.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(lines),
        )
}
