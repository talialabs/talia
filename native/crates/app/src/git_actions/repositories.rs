//! The rows of the repositories the thread changed (`ThreadRepositorySections.tsx`): each one's
//! branch and changed lines, and, where the card has the Git actions, its own list of them.

use rune::{El, col, icon, row, text};
use talia_native_client::details_card::repositories::{Repository, VISIBLE, subtitle};
use talia_native_client::time::Millis;

use super::{menu, outcome};
use crate::app::{App, Main};
use crate::details_card_view::more;
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};

pub fn rows(look: &Look, main: &Main, now: Millis) -> Vec<El> {
    let listed = main.repositories();
    if listed.is_empty() {
        let words = "Repositories appear here once this thread changes them.";
        let why = row()
            .key("repositories-none")
            .px(10.0)
            .py(6.0)
            .child(text(words).font(TINY).color(look.muted).wrap());
        return main
            .repositories_explained()
            .then_some(why)
            .into_iter()
            .collect();
    }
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
    rows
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
    if main.card_shows("gitActions") && repository.is_some() {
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
        .filter(|_| open)
        .map(|status| menu(look, main, status, cwd));
    col()
        .key(key(&one.path))
        .role("group")
        .label(format!("Repository {}", one.name))
        .child(head)
        .children(outcome)
        .children(actions)
}
