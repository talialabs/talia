//! A thread that is being written: the projects it can be in, the message field, and where it will
//! work. The web app's `DraftHeroHeadline` above its composer.

use rune::text::MiddleTruncate;
use rune::{El, Icon, Tx, col, el, icon, row, text};
use talia_native_client::middle;
use talia_native_client::quotes::chips;
use talia_native_client::starts;
use talia_native_client::threads::Mode;

use crate::app::threads::{Draft, Menu, Stage};
use crate::app::{App, Main};
use crate::look::{COLUMN_PAD, Look, SMALL, TINY, TINY_MEDIUM};
use crate::{choose, composer, draft_heading_view, icons, pane_view, starts_view, tabs_view};
use crate::{navigate_view, pill_view};

/// The least room a branch is read in beside what else stands under the field.
const BRANCH: f32 = 110.0;

/// `room`: how wide the pane is.
pub(crate) fn view(
    app: &App,
    cx: &pill_view::Frame,
    main: &Main,
    draft: &Draft,
    dark: bool,
    narrow: bool,
    room: f32,
) -> El {
    let look = app.look(dark);
    let above = if let Stage::Asked(words) = &draft.stage {
        let status = "Waiting for the server to say whether this was started.";
        asked(look, said(look, words), status)
    } else {
        draft_heading_view::view(app, look, main, draft, room)
    };
    // Over the heading, where it moves neither that nor the field. In a low pane there is no room.
    let over = pill_view::above_heading(app, cx, main, dark);
    let between = over.is_none().then(|| pill_view::view(app, cx, main, dark));
    let pill = between.is_some() && main.pill_face(app.now).is_some();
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
                        // The opened pill keeps within it.
                        .on_layout(navigate_view::laid_out)
                        .children(over)
                        .child(
                            col()
                                .key(pill_view::heading_key(main))
                                .shrink_by(0.0)
                                .child(above),
                        ),
                )
                // The pill has its own room here: the projects are not behind it.
                .child({
                    // In a low pane the rest gives way.
                    let room = if pill { pill_view::ROOM } else { 0.0 };
                    el().h(room).min_h(room)
                })
                .children(between)
                .child(composer::view(app, main, dark, true, narrow).key("writing"))
                .child(strip(app, look, main, draft).key("strip"))
                .child(col().key("below").grow(1.0))
                .children(
                    draft_heading_view::list(app, look, main, draft)
                        .into_iter()
                        .flatten(),
                ),
        )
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

/// What was asked for, until the server says whether it has the thread.
fn asked(look: &Look, message: El, status: &'static str) -> El {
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

/// The row an arrow goes to from `at`, round the ends (the web app's `moveLauncherFocus`).
pub(crate) fn next(at: Option<usize>, down: bool, count: usize) -> usize {
    match (at, down) {
        (Some(at), true) => (at + 1) % count,
        (Some(at), false) => (at + count - 1) % count,
        (None, true) => 0,
        (None, false) => count - 1,
    }
}

/// Where the thread will work: the folder or a new worktree, and the branch.
fn strip(app: &App, look: &Look, main: &Main, draft: &Draft) -> El {
    let mode = draft.mode();
    let open = main.draft_menu();
    let button = |key: &str, menu: Menu, name: &str, sign: &'static Icon, words: String| {
        let button = row()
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
            .child(icon(sign, 13.0).color(look.muted))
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
            });
        pane_view::opens(main, starts_view::mark_of(menu), button)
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
                .gap(5.0)
                .items_center()
                .child(icon(&icons::FOLDER_GIT, 13.0).color(look.muted))
                .child(
                    text(Mode::Worktree.words())
                        .font(TINY_MEDIUM)
                        .color(look.muted),
                );
        }
        let (words, sign) = match mode {
            Mode::Checkout => starts_view::here(draft),
            Mode::Worktree => (mode.words(), &icons::FOLDER_GIT),
        };
        button("env-mode", Menu::Mode, "Work in", sign, words.to_owned())
    });
    let repositories = main.repository_choices().map(|(_, selection)| {
        let words = selection.label;
        let chip = button(
            "repositories",
            Menu::Repositories,
            "Repositories in the new worktree",
            &icons::FOLDER_TREE,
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
        let key = match mode {
            Mode::Worktree => "base-branch",
            Mode::Checkout => "branch",
        };
        button(key, Menu::Base, name, &icons::BRANCH, draft.branch_words())
            .on_secondary_press(copies)
            // Of all that stands here only a branch can be long, so it gives way.
            .shrink()
            .min_w(0.0)
    });
    // With too little left to read it, it goes under the others.
    let least = branch.as_ref().map_or(0.0, |_| BRANCH);
    let end = row()
        .key("strip-end")
        .grow(1.0)
        .shrink()
        .flex_basis(least)
        .min_w(0.0);
    let end = end.justify_end().children(branch);
    let without = draft.has_no_project().then(|| {
        row()
            .key("strip-no-project")
            .role("group")
            .label(starts::NO_PROJECT)
            .help(draft.folder().to_owned())
            .h(22.0)
            .px(5.0)
            .gap(5.0)
            .items_center()
            .child(icon(&icons::SQUARE_DASHED, 13.0).color(look.muted))
            .child(text(starts::NO_PROJECT).font(TINY_MEDIUM).color(look.muted))
    });
    let line = row()
        .key("strip-line")
        .min_h(26.0)
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .children(crate::spread_view::chip(app, look, main))
        .children(env)
        .children(without)
        .children(repositories)
        .child(end);
    col().items_center().pl(COLUMN_PAD).pr(COLUMN_PAD).child(
        col()
            .w_full()
            .max_w(look.column)
            .px(8.0)
            .children(
                starts_view::menu(app, look, main, draft)
                    .into_iter()
                    .flatten(),
            )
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
