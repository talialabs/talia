//! The list of a project of several: which repositories a new worktree takes
//! (`WorktreeRepositoriesControl.tsx`).

use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, icon};
use rune_kit::TextInput;
use talia_native_client::starts::repositories::DEFAULT_MAX;

use super::{dim, heading, line, query, words};
use crate::app::threads::Draft;
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL};
use crate::{composer, icons, pane_view};

fn base(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.starts.base,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn base_typed(app: &mut App, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.base_typed();
    }
}

fn field(look: &Look, input: TextInput, key: &str) -> El {
    input.build(&look.kit).key(key.to_owned()).radius(7.0)
}

/// The filter of a long list, else its first repository.
pub(super) fn first_line(main: &Main) -> Option<String> {
    let (choices, _) = main.repository_choices()?;
    if choices.len() > DEFAULT_MAX {
        return Some("repository-filter".to_owned());
    }
    let first = choices.first()?;
    Some(format!("repository:{}", first.path))
}

/// Down from the filter goes into the list it narrows.
fn into_list(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut().filter(|_| event.key == Key::Down) else {
        return false;
    };
    let typed = main.starts.search.text.trim().to_lowercase();
    let first = main.repository_choices().and_then(|(choices, _)| {
        let mut found = choices.iter().filter(|one| {
            let place = one.inside.as_deref().unwrap_or(&one.path);
            one.name.to_lowercase().contains(&typed) || place.to_lowercase().contains(&typed)
        });
        found.next().map(|one| format!("repository:{}", one.path))
    });
    if let Some(first) = first {
        pane_view::focus_now(main, tx, &first, true);
    }
    true
}

pub(super) fn menu(look: &Look, main: &Main, draft: &Draft, frame: El) -> El {
    let shown = main.repository_choices();
    let mut menu = frame.on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
        let escape = event.key == Key::Escape;
        if escape && let Some(main) = app.main_mut() {
            main.threads.menu = None;
            composer::focus(main, tx);
        }
        escape
    });
    menu = menu.focus_group();
    let Some((choices, selection)) = shown else {
        return menu.child(dim(look, "Reading the folders…"));
    };
    let filtered = choices.len() > DEFAULT_MAX;
    if filtered {
        let input = TextInput::new(&main.starts.search)
            .label("Filter repositories")
            .placeholder("Filter repositories")
            .width(None)
            .height(28.0)
            .text_style(SMALL)
            .on_edit(query);
        menu = menu.child(field(look, input, "repository-filter").on_key_preview(into_list));
    }
    let typed = main.starts.search.text.trim().to_lowercase();
    let typed = if filtered { typed } else { String::new() };
    let lines: Vec<El> = { choices.iter() }
        .filter(|one| {
            let place = one.inside.as_deref().unwrap_or(&one.path);
            one.name.to_lowercase().contains(&typed) || place.to_lowercase().contains(&typed)
        })
        .map(|one| {
            let on = selection.selected.contains(&one.path);
            let path = one.path.clone();
            let inside = one.inside.as_ref().filter(|inside| **inside != one.name);
            line(
                look,
                main,
                format!("repository:{}", one.path),
                one.name.clone(),
                Some(on),
            )
            .role("menuitemcheckbox")
            .child(words(look, &one.name))
            // A long folder leaves the name and the tick their room.
            .children(inside.map(|inside| dim(look, inside).max_w(140.0).truncate()))
            .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
            .on_press(move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.toggle_repository(&path);
                }
            })
        })
        .collect();
    let said = if selection.needs_choice {
        "Choose the repositories this thread works on"
    } else {
        "Each gets its own worktree on the thread's branch"
    };
    let none = lines.is_empty().then(|| dim(look, "No repositories match"));
    let list = col()
        .key("repository-lines")
        .role("list")
        .label("Repositories")
        .max_h(224.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(lines);
    // A folder that is no repository has no list of branches: the branch is named here.
    let plain = (!draft.is_repo()).then(|| {
        let input = TextInput::new(&main.starts.base)
            .label("Base branch")
            .placeholder("Each repository's default branch")
            .width(None)
            .height(28.0)
            .text_style(SMALL)
            .on_edit(base)
            .on_change(base_typed);
        col()
            .key("repository-plain")
            .child(heading(
                look,
                "heading".into(),
                "Start from this branch where a repository has it",
            ))
            .child(field(look, input, "repository-base"))
    });
    let every = |key: &str, name: &'static str, all: bool, done: bool| {
        line(look, main, key.to_owned(), name.into(), None)
            .child(words(look, name))
            .disabled(done)
            .on_press(move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.select_repositories(all);
                }
            })
    };
    let all = selection.selected.len() == choices.len();
    let none_chosen = selection.send.is_some() && selection.selected.is_empty();
    menu.child(heading(look, "heading".into(), said))
        .child(list)
        .children(none)
        .children(plain)
        .child(every("repository-all", "Select all", true, all))
        .child(every("repository-none", "Select none", false, none_chosen))
}
