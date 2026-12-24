//! The list of branches under the field of a thread that has started, or in its details card:
//! what its folder has, the server's look for what is typed over it, and a new ref of those words
//! (`BranchToolbarBranchSelector`).

use rune::{El, Key, KeyEvent, PointerEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::starts;

use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::{composer, icons, pane_view, starts_view};

/// The keyboard starts in the search.
pub(crate) const SEARCH: &str = "ref-search";

/// A branch of the list: its name, and whether the folder has it checked out.
fn shown(main: &Main) -> Option<Vec<(String, bool)>> {
    let row = main.menu_row()?;
    let typed = main.starts.search.text.trim().to_lowercase();
    if typed.is_empty() {
        let (cwd, branches) = &*main.view.branches;
        // One that is checked out elsewhere is not offered.
        let free = branches.iter().filter(|branch| !branch.taken);
        return (row.cwd == *cwd)
            .then(|| free.map(|one| (one.name.clone(), one.current)).collect());
    }
    let list = main.starts.list.as_ref()?;
    let refs = list.refs.as_ref().filter(|_| list.cwd == row.cwd)?;
    let free = refs.refs.iter().filter(|one| {
        !one.remote
            && (one.current || one.worktree.is_none())
            && one.name.to_lowercase().contains(&typed)
    });
    Some(free.map(|one| (one.name.clone(), one.current)).collect())
}

/// The name of the ref the list offers to make of what is typed.
fn offered(main: &Main) -> Option<String> {
    let name = starts::new_ref_name(&main.starts.search.text);
    let list = main.starts.list.as_ref()?;
    let taken = { list.refs.iter() }.any(|refs| refs.refs.iter().any(|one| one.name == name));
    (!name.is_empty() && !taken && !list.loading).then_some(name)
}

/// The keys of the lines that can be taken, in the order shown.
fn takeable(main: &Main) -> Vec<String> {
    let branches = shown(main).unwrap_or_default().into_iter();
    let made = offered(main).map(|_| "create-ref".to_owned());
    branches
        .map(|(name, _)| format!("branch:{name}"))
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
        main.choose_branch(name);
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
    let (pointed, focused) = (key.clone(), key.clone());
    let line = row()
        .key(key)
        // The search keeps the keyboard: a pointer that moves takes the lit line along, and so
        // does Tab, so that the line marked is the one Return takes.
        .on_pointer_move_local(move |app: &mut App, _: PointerEvent, _: &mut Tx| {
            light(app, &pointed);
        })
        .on_focus_change(move |app: &mut App, on: bool, _: &mut Tx| {
            if on {
                light(app, &focused);
            }
        })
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
        .on_press(move |app: &mut App, tx: &mut Tx| take(app, &taken, tx));
    if lit { line.fill(look.hover) } else { line }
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

/// The open list.
pub(crate) fn view(look: &Look, main: &Main) -> El {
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
    let mut lines: Vec<El> = branches
        .iter()
        .flatten()
        .map(|(name, current)| {
            let key = format!("branch:{name}");
            let lit = lit == Some(key.as_str());
            line(look, key, name, lit, false)
                .checked(*current)
                .children(current.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
                .on_secondary_press(crate::small_menu_view::branch(name))
        })
        .collect();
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
                    pane_view::focus_now(main, tx, SEARCH, false);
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
