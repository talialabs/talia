//! A thread that is being written: the projects it can be in, the message field, and where it will
//! work. The web app's `DraftHeroHeadline` above its composer.

use rune::text::MiddleTruncate;
use rune::{El, Key, KeyEvent, Mods, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::middle;
use talia_native_client::quotes::chips;
use talia_native_client::thread_groups;
use talia_native_client::threads::Mode;

use crate::app::threads::{Draft, Menu, Stage};
use crate::app::{App, Main};
use crate::look::{COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pill_view;
use crate::{choose, composer, icons, pane_view, project_setup_view, starts_view, tabs_view};

/// The widest the list of projects is.
const PROJECTS: f32 = 440.0;

pub(crate) fn view(
    app: &App,
    cx: &pill_view::Frame,
    main: &Main,
    draft: &Draft,
    dark: bool,
    narrow: bool,
) -> El {
    let look = app.look(dark);
    let above = match &draft.stage {
        Stage::Sending(words) => sending(look, message(app, main, dark, words), "Starting…"),
        Stage::Asked(words) => sending(
            look,
            said(look, words),
            "Waiting for the server to say whether this was started.",
        ),
        _ => projects(look, main, draft),
    };
    let pill = main.pill_face(app.now).is_some();
    col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .child(tabs_view::top(app, main, dark))
        .child(
            col()
                .key("panel")
                .role("main")
                .grow(1.0)
                .min_h(0.0)
                .corners(tabs_view::corners(main))
                .fill(look.panel)
                .clip_rounded(12.0)
                .child(pane_view::room(main))
                .child(
                    col()
                        .key("above")
                        .grow(1.0)
                        .min_h(0.0)
                        .justify_end()
                        .child(above),
                )
                // The pill has its own room here: the projects are not behind it.
                .child(el().h(if pill { pill_view::ROOM } else { 0.0 }))
                .child(pill_view::view(app, cx, main, dark))
                .child(composer::view(app, main, dark, true, narrow).key("writing"))
                .child(strip(app, look, main, draft).key("strip"))
                .child(col().key("below").grow(1.0)),
        )
}

/// The first message as its row shows it, with its pictures and chips.
fn message(app: &App, main: &Main, dark: bool, words: &str) -> El {
    if main.rows.is_empty() {
        return said(app.look(dark), words);
    }
    let rows = (0..main.rows.len()).map(|at| {
        let row = crate::thread::row_at(app, main, dark, at, None);
        col().key(main.rows[at].row.key().to_owned()).child(row)
    });
    col().key("sent-message").children(rows)
}

/// Only its words, each chip as what it says: what was asked for before the app was closed.
fn said(look: &Look, words: &str) -> El {
    let (mut out, mut at) = (String::new(), 0);
    for (range, name) in chips(words) {
        out.push_str(&words[at..range.start]);
        out.push_str(&name);
        at = range.end;
    }
    out.push_str(&words[at..]);
    row().justify_end().child(
        col()
            .key("sent-message")
            .max_w(look.column * 0.8)
            .px(14.0)
            .py(9.0)
            .radius(14.0)
            .fill(look.raised)
            .box_shadow(look.raised_shadow)
            .child(text(out).font(SMALL).color(look.text).wrap()),
    )
}

/// The first message, until the server has the thread.
fn sending(look: &Look, message: El, status: &'static str) -> El {
    col().items_center().px(COLUMN_PAD).child(
        col()
            .w_full()
            .max_w(look.column)
            .gap(8.0)
            .pb(8.0)
            .child(message)
            .child(
                text(status)
                    .key("starting")
                    .role("status")
                    .font(TINY)
                    .color(look.muted),
            ),
    )
}

/// The home folder as `~` (`formatProjectRootForDisplay`).
fn short(root: &str) -> String {
    let rest = ["/Users/", "/home/"]
        .iter()
        .find_map(|home| root.strip_prefix(home));
    match rest {
        Some(rest) => match rest.split_once('/') {
            Some((_, path)) => format!("~/{path}"),
            None => "~".to_owned(),
        },
        None => root.to_owned(),
    }
}

/// Where a project is, cut in the middle, so that its folder's name stays.
pub(crate) fn folder(look: &Look, root: &str) -> El {
    let path = short(root);
    let words = text(path.clone()).font(TINY).color(look.muted);
    match middle::tail(&path) {
        Some(tail) => words.truncate_middle_with(MiddleTruncate {
            tail_graphemes: Some(tail),
            ..MiddleTruncate::default()
        }),
        None => words.truncate(),
    }
    .help_when_truncated(path)
}

/// The rows of the list of projects by their keys, as they stand.
fn lines(main: &Main) -> Vec<String> {
    let projects = starts_view::listed(main).map(|project| format!("project:{}", project.id));
    let none = main.scratch_root().map(|_| starts_view::NO_PROJECT.into());
    projects
        .chain(none)
        .chain([starts_view::ADD_PROJECT.into()])
        .collect()
}

/// Gives the keyboard to a row, which comes into sight.
fn stand(main: &Main, line: &str, tx: &mut Tx) {
    pane_view::focus_now(main, tx, line, true);
    tx.scroll_into_view_in(main.pane_key(), line);
}

/// The row an arrow goes to from `at`, round the ends (the web app's `moveLauncherFocus`).
pub(crate) fn next(at: Option<usize>, down: bool, count: usize) -> usize {
    match (at, down) {
        (Some(at), true) => (at + 1) % count,
        (Some(at), false) => (at + count - 1) % count,
        (None, true) => 0,
        (None, false) => count - 1,
    }
}

/// Up and Down in the message field go to the list over it, from the chosen project on. The web
/// app's screen has this only without a message field (`NewTabLauncher`), so a field that holds
/// anything keeps its arrows.
pub(crate) fn field_key(main: &Main, event: &KeyEvent, tx: &mut Tx) -> bool {
    let writing = { main.new_draft() }.filter(|draft| draft.stage == Stage::Writing);
    let arrow = matches!(event.key, Key::Up | Key::Down) && event.mods == Mods::default();
    // Nor is one empty that shows the words of a dictation.
    let empty = main.draft.text.is_empty() && !main.dictation_under_way();
    let Some(draft) = writing.filter(|_| arrow && empty) else {
        return false;
    };
    let lines = lines(main);
    let chosen = if main.draft_is_scratch() {
        starts_view::NO_PROJECT.to_owned()
    } else {
        format!("project:{}", draft.row.project_id)
    };
    let at = lines.iter().position(|line| *line == chosen);
    stand(
        main,
        &lines[next(at, event.key == Key::Down, lines.len())],
        tx,
    );
    true
}

/// The keys of the list while one of its rows has the keyboard. Return is the row's own.
fn list_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main().filter(|_| event.mods == Mods::default()) else {
        return false;
    };
    if event.key == Key::Escape {
        composer::focus(main, tx);
        return true;
    }
    let lines = lines(main);
    let at = lines.iter().position(|line| Some(&**line) == tx.focused());
    let to = match event.key {
        Key::Up | Key::Down => next(at, event.key == Key::Down, lines.len()),
        Key::Home => 0,
        Key::End => lines.len() - 1,
        _ => return false,
    };
    stand(main, &lines[to], tx);
    true
}

fn projects(look: &Look, main: &Main, draft: &Draft) -> El {
    let rows = starts_view::listed(main).map(|project| {
        let chosen = project.id == draft.row.project_id;
        let id = project.id.clone();
        row()
            .key(format!("project:{}", project.id))
            .role("listitem")
            .focusable(true)
            .press_on_return()
            .label(project.title.clone())
            .focus_ring(2.0, -2.0, look.kit.c.border_focus)
            .focus_selected(chosen)
            .h(34.0)
            .px(10.0)
            .gap(10.0)
            .items_center()
            .radius(8.0)
            .fill(starts_view::chosen_fill(look, chosen))
            .hover_fill(look.hover)
            .child(project_setup_view::icon::of(look, main, &project.id, 16.0))
            .child(
                text(project.title.clone())
                    .font(SMALL_MEDIUM)
                    .color(if chosen { look.title } else { look.text })
                    .truncate(),
            )
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .justify_end()
                    .child(folder(look, &project.workspace_root)),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.choose_project(&id);
                    composer::focus(main, tx);
                }
            })
    });
    let list = col()
        .key("projects")
        .role("list")
        .label("Projects")
        .w_full()
        .max_w(PROJECTS)
        .max_h(260.0)
        // In a low window the list is as high as what is over the field, and scrolls.
        .shrink()
        .min_h(0.0)
        .gap(2.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .children(starts_view::no_project(look, main))
        .children([starts_view::add_project(look)])
        .on_key_preview(list_key);
    // Where the groups are off the thread starts in none.
    let on = thread_groups::enabled(main.server_config().value());
    let group = draft.row.group.as_ref().filter(|_| on).map(|member| {
        row()
            .key("in-group")
            .max_w(PROJECTS)
            .pt(8.0)
            .gap(6.0)
            .items_center()
            .justify_center()
            .child(icon(&icons::LIST_TREE, 16.0).color(look.muted))
            .child(
                text(format!("In group {}", member.group.name))
                    .font(TINY)
                    .color(look.muted)
                    .truncate(),
            )
    });
    col()
        .shrink()
        .min_h(0.0)
        .items_center()
        .px(COLUMN_PAD)
        .pb(16.0)
        .child(list)
        .children(group)
}

/// Where the thread will work: the folder or a new worktree, and the branch.
fn strip(app: &App, look: &Look, main: &Main, draft: &Draft) -> El {
    let mode = draft.mode();
    let open = main.threads.menu;
    let button = |key: &str, menu: Menu, name: &str, words: String| {
        row()
            .key(key.to_owned())
            .role("button")
            .focusable(true)
            .label(format!("{name}: {words}"))
            .expanded(open == Some(menu))
            .h(22.0)
            .px(5.0)
            .gap(5.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .child(
                text(words.clone())
                    .font(TINY_MEDIUM)
                    .color(look.muted)
                    .truncate()
                    .help_when_truncated(words),
            )
            .child(icon(&icons::CHEVRON_DOWN, 11.0).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.open_draft_menu(menu);
                    // Rune moves the focus into a new list by itself only in a modal.
                    choose::focus_list(main, tx, false);
                }
            })
    };
    // Without git there is only the folder, and nothing to choose; a thread without a project
    // never has it.
    let own = !draft.has_no_project();
    let git = draft.offers_worktree();
    // Several models each get a worktree of their own: there is nothing to choose.
    let several = main.several_models().is_some();
    let env = git.then(|| {
        if several {
            return row()
                .key("env-mode")
                .label("Work in: New worktree")
                .h(22.0)
                .px(5.0)
                .items_center()
                .child(
                    text(Mode::Worktree.words())
                        .font(TINY_MEDIUM)
                        .color(look.muted),
                );
        }
        let words = match draft.held() {
            Some(_) => "Current worktree",
            None => mode.words(),
        };
        button("env-mode", Menu::Mode, "Work in", words.to_owned())
    });
    let repositories = main.repository_choices().map(|(_, selection)| {
        let words = selection.label;
        let chip = button(
            "repositories",
            Menu::Repositories,
            "Repositories in the new worktree",
            words.clone(),
        );
        // A plain folder has no branch picker of its own, so the control says where they start.
        let chip = match &draft.row.project_id {
            project if !draft.is_repo() => {
                let base = main.repository_base(project);
                chip.help(if base.is_empty() {
                    "Each repository starts from its own default branch".to_owned()
                } else {
                    format!("Repositories start from {base} where they have it")
                })
            }
            _ => chip,
        };
        if selection.needs_choice {
            chip.border(1.0, look.waiting)
        } else {
            chip
        }
    });
    let branch = (own && draft.is_repo()).then(|| {
        let name = starts_view::branch_name(draft);
        let chosen = draft.base().map(|base| base.name.as_str());
        let copies = crate::small_menu_view::branch(chosen.unwrap_or_default());
        match mode {
            Mode::Worktree => button("base-branch", Menu::Base, name, draft.branch_words()),
            Mode::Checkout => button("branch", Menu::Base, name, draft.branch_words()),
        }
        .on_secondary_press(copies)
        // Of all that stands here only a branch can be long, so it gives way.
        .shrink()
        .min_w(0.0)
    });
    let line = row()
        .key("strip-line")
        .h(26.0)
        .gap(8.0)
        .items_center()
        .children(crate::spread_view::chip(app, look, main))
        .children(env)
        .children(repositories)
        .child(el().grow(1.0))
        .children(branch);
    col().items_center().pl(COLUMN_PAD).pr(COLUMN_PAD).child(
        col()
            .w_full()
            .max_w(look.column)
            .px(8.0)
            .children(starts_view::menu(app, look, main, draft))
            .child(line),
    )
}

#[cfg(test)]
mod tests {
    use super::{Look, folder};

    /// How many letters of the end stay in sight.
    fn stays(root: &str) -> Option<usize> {
        let path = folder(&Look::new(false), root);
        let cold = path.text.as_ref().expect("a text").cold.get()?;
        cold.middle_truncate.as_ref()?.tail_graphemes
    }

    #[test]
    fn a_projects_folder_keeps_its_name() {
        let root = "/home/keeper/work/checkouts/september/harbour-map";
        assert_eq!(stays(root), Some("harbour-map".len()));
        assert_eq!(stays("/home/keeper/work"), None);
    }
}
