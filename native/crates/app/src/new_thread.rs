//! A thread that is being written: the projects it can be in, the message field, and where it will
//! work. The web app's `DraftHeroHeadline` above its composer.

use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::threads::Mode;

use crate::app::threads::{Draft, Menu, Stage};
use crate::app::{App, Main};
use crate::look::{COLUMN, COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::{composer, icons, sidebar};

/// The widest the list of projects is.
const PROJECTS: f32 = 440.0;

pub fn view(app: &App, main: &Main, draft: &Draft, dark: bool) -> El {
    let look = app.look(dark);
    let tab = row()
        .key("tab")
        .role("heading")
        .h(36.0)
        .px(10.0)
        .gap(7.0)
        .items_center()
        .corners([9.0, 9.0, 0.0, 0.0])
        .fill(look.panel)
        .child(sidebar::badge(look, &draft.row.project))
        .child(text("New thread").font(SMALL_MEDIUM).color(look.text));
    let above = match &draft.stage {
        Stage::Sending(words) => sending(look, words),
        _ => projects(look, main, draft),
    };
    col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .child(row().h(44.0).items_end().window_drag().child(tab))
        .child(
            col()
                .key("panel")
                .role("main")
                .grow(1.0)
                .min_h(0.0)
                .corners([0.0, 12.0, 12.0, 12.0])
                .fill(look.panel)
                .clip_rounded(12.0)
                .child(
                    col()
                        .key("above")
                        .grow(1.0)
                        .min_h(0.0)
                        .justify_end()
                        .child(above),
                )
                .child(composer::view(app, main, dark, true).key("writing"))
                .child(strip(look, main, draft).key("strip"))
                .child(col().key("below").grow(1.0)),
        )
}

/// The first message, until the server has the thread.
fn sending(look: &Look, words: &str) -> El {
    let message = row().justify_end().child(
        col()
            .key("sent-message")
            .max_w(COLUMN * 0.8)
            .px(14.0)
            .py(9.0)
            .radius(14.0)
            .fill(look.raised)
            .box_shadow(look.raised_shadow)
            .child(text(words.to_owned()).font(SMALL).color(look.text).wrap()),
    );
    col().items_center().px(COLUMN_PAD).child(
        col()
            .w_full()
            .max_w(COLUMN)
            .gap(8.0)
            .pb(8.0)
            .child(message)
            .child(
                text("Starting…")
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

fn projects(look: &Look, main: &Main, draft: &Draft) -> El {
    let rows = main.view.shell.projects.iter().map(|project| {
        let chosen = project.id == draft.row.project_id;
        let id = project.id.clone();
        row()
            .key(format!("project:{}", project.id))
            .role("listitem")
            .focusable(true)
            .label(project.title.clone())
            .focus_selected(chosen)
            .h(34.0)
            .px(10.0)
            .gap(10.0)
            .items_center()
            .radius(8.0)
            .fill(if chosen {
                look.card
            } else {
                look.card.alpha(0.0)
            })
            .hover_fill(look.hover)
            .child(sidebar::badge(look, &project.title))
            .child(
                text(project.title.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .truncate(),
            )
            .child(
                row().grow(1.0).min_w(0.0).justify_end().child(
                    text(short(&project.workspace_root))
                        .font(TINY)
                        .color(look.muted)
                        .truncate(),
                ),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.choose_project(&id);
                    composer::focus(tx);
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
        .gap(2.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows);
    col().items_center().px(COLUMN_PAD).pb(16.0).child(list)
}

/// Where the thread will work: the folder or a new worktree, and the branch.
fn strip(look: &Look, main: &Main, draft: &Draft) -> El {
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
            .child(text(words).font(TINY_MEDIUM).color(look.muted))
            .child(icon(&icons::CHEVRON_DOWN, 11.0).color(look.muted))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_draft_menu(menu);
                }
            })
    };
    // Without git there is only the folder, and nothing to choose.
    let env = draft
        .is_repo()
        .then(|| button("env-mode", Menu::Mode, "Work in", mode.words().to_owned()));
    let branch = draft.is_repo().then(|| match mode {
        Mode::Worktree => button(
            "base-branch",
            Menu::Base,
            "Base branch",
            draft.branch_words(),
        ),
        Mode::Checkout => row()
            .key("branch")
            .h(22.0)
            .px(5.0)
            .items_center()
            .child(icon(&icons::BRANCH, 12.0).color(look.muted))
            .child(
                text(draft.base().map_or("", |one| one.name.as_str()).to_owned())
                    .font(TINY_MEDIUM)
                    .color(look.muted)
                    .px(5.0),
            ),
    });
    let line = row()
        .key("line")
        .h(26.0)
        .gap(8.0)
        .items_center()
        .children(env)
        .child(el().grow(1.0))
        .children(branch);
    col().items_center().pl(COLUMN_PAD).pr(COLUMN_PAD).child(
        col()
            .w_full()
            .max_w(COLUMN)
            .px(8.0)
            .children(menu(look, main, draft))
            .child(line),
    )
}

/// One choice of a list.
fn item(
    look: &Look,
    key: String,
    words: &str,
    on: bool,
    choose: impl Fn(&mut Main) + 'static,
) -> El {
    row()
        .key(key)
        .role("menuitemradio")
        .focusable(true)
        .label(words.to_owned())
        .checked(on)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .grow(1.0),
        )
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                choose(main);
                // As the web app does after its lists (`onComposerFocusRequest`).
                composer::focus(tx);
            }
        })
}

/// The open list of the strip.
fn menu(look: &Look, main: &Main, draft: &Draft) -> Option<El> {
    let (name, rows): (&str, Vec<El>) = match main.threads.menu? {
        Menu::Mode => {
            let one = |mode: Mode| {
                let key = format!("mode:{}", mode.words());
                let on = draft.mode() == mode;
                item(look, key, mode.words(), on, move |main| {
                    main.choose_mode(mode);
                })
            };
            ("Work in", vec![one(Mode::Checkout), one(Mode::Worktree)])
        }
        Menu::Base => {
            let chosen = draft.base().map(|one| one.name.as_str());
            let refs = draft.refs.iter().flat_map(|refs| &refs.refs);
            let rows = refs.map(|one| {
                let name = one.name.clone();
                let on = chosen == Some(one.name.as_str());
                item(look, format!("base:{name}"), &one.name, on, move |main| {
                    main.choose_base(&name);
                })
            });
            ("Base branch", rows.collect())
        }
    };
    Some(
        col()
            .key("draft-menu")
            .role("menu")
            .label(name)
            .max_h(200.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .px(6.0)
            .py(6.0)
            .mb(4.0)
            .radius(12.0)
            .fill(look.raised)
            .box_shadow(look.raised_shadow)
            .children(rows),
    )
}
