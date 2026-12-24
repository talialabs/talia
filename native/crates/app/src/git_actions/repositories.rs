//! The rows of the repositories the thread changed (`ThreadRepositorySections.tsx`): each one's
//! branch and changed lines, and, where the card has the Git actions, its own list of them.

use rune::{El, Side, Tx, col, el, icon, row, text};
use talia_native_client::details_card::repositories::{
    Origin, Pinned, Repository, VISIBLE, subtitle,
};
use talia_native_client::time::Millis;

use super::{menu, outcome};
use crate::app::{App, Main};
use crate::details_card_view::more;
use crate::icons;
use crate::issues_view::scrolls;
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pane_view;

pub fn rows(look: &Look, main: &Main, now: Millis) -> Vec<El> {
    let listed = main.repositories();
    let shown = main.repositories_shown();
    let mut rows: Vec<El> = { shown.iter() }
        .map(|one| repository(look, main, one, now))
        .collect();
    if listed.len() > VISIBLE {
        let hidden = listed.len() - shown.len();
        let expanded = main.repositories_listed();
        rows.push(more(
            look,
            "repositories-more",
            hidden,
            expanded,
            Main::toggle_repositories,
        ));
    }
    if main.repositories_explained() {
        let words = if main.task_folder().is_some() {
            "This thread has no repository worktrees yet."
        } else {
            "Repositories appear here once this thread changes them."
        };
        rows.push(
            col()
                .key("repositories-none")
                .px(10.0)
                .py(6.0)
                .child(text(words).font(TINY).color(look.muted).wrap()),
        );
    }
    if main.offers_repositories() {
        rows.push(other(look, main));
    }
    rows
}

/// The key of the row under the list, which its own list opens under.
const OTHER: &str = "repositories-other";

/// "Other repositories...", which opens the list of those that can be added. While a worktree
/// is made it says so and does nothing.
fn other(look: &Look, main: &Main) -> El {
    let adding = main.adding_worktree();
    let words = adding.map_or_else(
        || "Other repositories...".to_owned(),
        |name| format!("Adding a worktree of {name}..."),
    );
    let line = row()
        .key(OTHER)
        .role("button")
        .label(words.clone())
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .radius(7.0)
        .items_center()
        .child(icon(&icons::PLUS, 14.0).color(look.muted))
        .child(
            text(words)
                .font(TINY)
                .color(look.muted)
                .min_w(0.0)
                .truncate(),
        );
    if adding.is_some() {
        return line.aria_disabled(true);
    }
    line.focusable(true)
        .opens_list(
            main.repository_picker_open(),
            "repositories-picker",
            |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_git_menus();
                }
            },
        )
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_repository_picker();
            }
        })
}

/// The list under that row, and what closes it on a press beside it.
pub(super) fn picker(look: &Look, main: &Main, layers: &mut Vec<El>) {
    if !main.repository_picker_open() {
        return;
    }
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_git_menus();
        }
    };
    let scrim = el()
        .key("repositories-scrim")
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .anchored_backdrop(OTHER)
        .on_press(close);
    let said = |words: &str| {
        col()
            .key("repositories-said")
            .role("menuitem")
            .label(words.to_owned())
            .aria_disabled(true)
            .px(8.0)
            .py(6.0)
            .child(text(words.to_owned()).font(SMALL).color(look.muted).wrap())
    };
    let all = main.pinnable_repositories();
    // Words alone are nothing for the keyboard, so the list has it itself.
    let bare = !matches!(&all, Some(Ok(all)) if !all.is_empty());
    let entries: Vec<El> = match all {
        None => vec![said("Loading repositories...")],
        Some(Err(why)) => vec![said(why)],
        Some(Ok(all)) if all.is_empty() => vec![said("No other repositories")],
        Some(Ok(all)) => all.into_iter().map(|one| offered(look, one)).collect(),
    };
    let list = col()
        .key("repositories-picker")
        .role("menu")
        .focusable(bare)
        .label("Other repositories")
        .w(250.0)
        .max_h(420.0)
        .scroll(scrolls())
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .closes(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_git_menus();
            }
        })
        .children(entries)
        .anchored(OTHER, Side::Bottom, rune::Align::Start, 4.0);
    layers.extend([scrim, list]);
}

/// A repository that can be added.
fn offered(look: &Look, one: Pinned) -> El {
    let name = one.name.clone();
    let row_key = key(&one.path);
    row()
        .key(format!("add-{row_key}"))
        .role("menuitem")
        .focusable(true)
        .label(name.clone())
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(&icons::FOLDER, 14.0).color(look.muted))
        .child(
            text(name)
                .font(SMALL)
                .color(look.text)
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pick_repository(one.clone());
                // A row that is there at once is where the eyes and the keys go next.
                if main.task_folder().is_none() {
                    pane_view::focus(main, tx, &format!("{row_key}/repository-head"));
                }
            }
        })
}

/// The key of a repository's row: a path has slashes, which a key is divided by.
#[must_use]
pub fn key(path: &str) -> String {
    format!("repository:{}", path.replace('/', "|"))
}

fn repository(look: &Look, main: &Main, one: &Repository, now: Millis) -> El {
    let cwd = one.cwd.as_str();
    let status = main.git_of(cwd);
    let second = subtitle(status, main.git_error_in(cwd));
    let repository = status.filter(|status| status.is_repo);
    let changed = repository.filter(|status| status.changed_files > 0);
    let request = repository.and_then(|status| status.request_number);
    let mut said = vec![one.name.clone()];
    said.extend(Some(second.clone()).filter(|words| !words.is_empty()));
    said.extend(request.map(|number| format!("#{number}")));
    said.extend(changed.map(|status| {
        let (added, removed) = (status.insertions, status.deletions);
        format!("{added} additions, {removed} deletions")
    }));
    let lines = changed.map(|status| {
        let count = |sign: &str, lines: u64, color| {
            let color = if lines > 0 { color } else { look.muted };
            text(format!("{sign}{lines}"))
                .font(TINY.mono())
                .color(color)
        };
        row()
            .gap(6.0)
            .child(count("+", status.insertions, look.added))
            .child(count("-", status.deletions, look.removed))
    });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(
                    text(one.name.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .grow(1.0)
                        .truncate(),
                )
                .children(lines),
        )
        .child(
            row()
                .gap(6.0)
                .child(
                    text(second)
                        .font(TINY)
                        .color(look.muted)
                        .grow(1.0)
                        .truncate(),
                )
                .children(
                    request.map(|number| text(format!("#{number}")).font(TINY).color(look.muted)),
                ),
        );
    let open = main.repository_menu() == Some(cwd);
    let mut head = row()
        .key("repository-head")
        .label(said.join(", "))
        .min_h(36.0)
        .px(10.0)
        .py(3.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .child(icon(&icons::FOLDER, 16.0).color(look.muted))
        .child(words);
    let git = main.card_shows("gitActions") && repository.is_some();
    let removable = one.origin == Origin::Pinned;
    if git || removable {
        let folder = cwd.to_owned();
        head = head
            .role("button")
            .focusable(true)
            .expanded(open)
            .hover_fill(look.hover)
            .help(format!("Git actions for {}", one.name))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_repository_menu(&folder);
                }
            });
    }
    let progress = main.git_progress_in(cwd);
    let outcome = outcome(look, progress, main.git_success_in(cwd), now);
    let actions = repository
        .filter(|_| open && git)
        .map(|status| menu(look, main, status, cwd));
    let remove = (open && removable).then(|| remove_row(look, &one.path, git));
    col()
        .key(key(&one.path))
        .role("group")
        .label(format!("Repository {}", one.name))
        .child(head)
        .children(outcome)
        .children(actions)
        .children(remove)
}

/// The last row of the list of one that was added by hand.
fn remove_row(look: &Look, path: &str, under_actions: bool) -> El {
    let words = "Remove from this thread";
    let path = path.to_owned();
    let line = row()
        .key("repository-remove")
        .role("menuitem")
        .focusable(true)
        .label(words)
        .h(28.0)
        .mx(8.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(&icons::PIN_OFF, 14.0).color(look.muted))
        .child(text(words).font(TINY_MEDIUM).color(look.text).grow(1.0))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.unpin_repository(&path);
            }
        });
    let rule = under_actions.then(|| el().h(1.0).w_full().fill(look.line));
    col().key("repository-footer").children(rule).child(line)
}
