//! Other ways to start a thread: without a project, from a pull request, in an earlier worktree:
//! what is drawn.

mod approval;
mod create;
mod pull;
mod repositories;

pub(crate) use create::{add_project, sources};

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

/// A switch with its title and a line under it.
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
            if let Some(main) = app.main_mut() {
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

/// The open dialog of a start, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, high: f32, layer: &mut Vec<El>) {
    pull::dialog(app, main, dark, layer);
    create::dialog(app, main, dark, layer);
    approval::dialog(app, main, dark, high, layer);
}

use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::starts::{self, Previous};
use talia_native_client::threads::{Mode, Ref};
use talia_native_client::time::{Millis, age};
use talia_native_client::wire::Project;

use crate::app::threads::{Draft, Menu};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::settings_page::switch;
use crate::{composer, icons, pane_view};

/// The row of the list of projects that starts a thread without one.
pub(crate) fn no_project(look: &Look, main: &Main) -> Option<El> {
    main.scratch_root()?;
    let chosen = main.draft_is_scratch();
    let line = row()
        .key("no-project")
        .role("listitem")
        .focusable(true)
        .label(starts::NO_PROJECT)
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
        .child(icon(&icons::FOLDER, 16.0).color(look.muted))
        .child(text(starts::NO_PROJECT).font(SMALL_MEDIUM).color(look.text))
        .child(
            row().grow(1.0).min_w(0.0).justify_end().child(
                text("Its own folder, no git")
                    .font(TINY)
                    .color(look.muted)
                    .truncate(),
            ),
        )
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.start_without_project();
                composer::focus(main, tx);
            }
        });
    Some(line)
}

/// The projects that have a row of their own: all but the one of threads without a project.
pub(crate) fn listed(main: &Main) -> impl Iterator<Item = &Project> {
    let all = main
        .pickable_projects()
        .into_iter()
        .map(|project| &**project);
    all.filter(|project| !main.is_scratch(project))
}

/// The words of the branch button, and of the menu it opens.
pub(crate) fn branch_name(draft: &Draft) -> &'static str {
    if draft.chooses_base() {
        "Base branch"
    } else {
        "Branch"
    }
}

fn query(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.starts.search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn typed(app: &mut App, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.search_refs();
    }
}

pub(crate) fn frame(look: &Look, name: &str) -> El {
    col()
        .key("draft-menu")
        .role("menu")
        .label(name.to_owned())
        .px(6.0)
        .py(6.0)
        .mb(4.0)
        .radius(12.0)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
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
pub(crate) fn line(look: &Look, key: String, label: String, on: Option<bool>) -> El {
    let line = row()
        .key(key)
        .role(if on.is_some() {
            "menuitemradio"
        } else {
            "menuitem"
        })
        .focusable(true)
        .label(label)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover);
    match on {
        Some(on) => line.checked(on),
        None => line,
    }
}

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

/// The workspaces, and the worktree of the project's last thread.
pub(crate) fn modes(app: &App, look: &Look, main: &Main, draft: &Draft) -> El {
    let choice = |mode: Mode, name: &'static str| {
        let on = draft.mode() == mode;
        line(
            look,
            format!("mode:{}", mode.words()),
            name.into(),
            Some(on),
        )
        .child(words(look, name))
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.choose_mode(mode);
                composer::focus(main, tx);
            }
        })
    };
    let here = if draft.held().is_some() {
        "Current worktree"
    } else {
        Mode::Checkout.words()
    };
    let previous = main.previous_worktree().map(|previous| {
        let name = previous.name().to_owned();
        let meta = about(main, &previous, app.time());
        let label = format!("Previous worktree: {name}, {meta}");
        col()
            .key("previous")
            .child(heading(look, "heading".into(), "Previous worktree"))
            .child(
                line(look, "previous-worktree".into(), label, None)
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
    frame(look, "Work in")
        .child(choice(Mode::Checkout, here))
        .child(choice(Mode::Worktree, Mode::Worktree.words()))
        .children(previous)
}

fn ref_line(look: &Look, main: &Main, draft: &Draft, one: &Ref, now: Millis) -> El {
    let chosen = draft.base().is_some_and(|base| base.name == one.name);
    let name = one.name.clone();
    let badge = starts::badge(one, &draft.row.root);
    let default = one.is_default.then_some("default");
    let when = one.committed.filter(|_| !chosen).map(|seconds| {
        let age = age(seconds.saturating_mul(1000), now);
        dim(look, &age)
    });
    let label = { [Some(name.as_str()), badge, default].into_iter() }
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    let picked = one.clone();
    let busy = main.starts.busy;
    line(look, format!("ref:{name}"), label, Some(chosen))
        .disabled(busy)
        .child(icon(&icons::BRANCH, 12.0).color(look.muted))
        .child(words(look, &name))
        .children(badge.map(|badge| dim(look, badge)))
        .children(default.map(|default| dim(look, default)))
        .children(chosen.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .children(when)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pick_ref(picked.clone());
                composer::focus(main, tx);
            }
        })
}

/// The list of refs, with its search (`BranchPicker`).
pub(crate) fn branches(app: &App, look: &Look, main: &Main, draft: &Draft) -> El {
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
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape && let Some(main) = app.main_mut() {
                main.threads.menu = None;
                composer::focus(main, tx);
            }
            escape
        });
    let list = main.starts.list.as_ref();
    let refs = list.and_then(|list| list.refs.as_ref());
    let loading = list.is_some_and(|list| list.loading);
    let now = app.time();
    let root = &draft.row.root;
    let mut lines = Vec::new();
    lines.extend(pull::typed_line(look, main, root));
    if let Some(refs) = refs {
        for (group, refs) in starts::grouped(&refs.refs) {
            lines.push(heading(look, format!("group:{group}"), group));
            lines.extend(
                refs.into_iter()
                    .map(|one| ref_line(look, main, draft, one, now)),
            );
        }
    }
    lines.extend(pull::open_lines(look, main, root));
    let typed = &main.starts.search.text;
    let name = starts::new_ref_name(typed);
    let taken = refs.is_some_and(|refs| refs.refs.iter().any(|one| one.name == name));
    if !draft.chooses_base() && !name.is_empty() && !taken && !loading {
        let words_of = format!("Create new ref \"{name}\"");
        let typed = typed.clone();
        lines.push(
            line(look, "create-ref".into(), words_of.clone(), None)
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
                    "more-refs".into(),
                    format!("{shown}. Load more"),
                    None,
                )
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
        .children(lines);
    frame(look, branch_name(draft))
        .child(field)
        .child(scroller)
        .children(origin)
}

/// The open list of the strip.
pub(crate) fn menu(app: &App, look: &Look, main: &Main, draft: &Draft) -> Option<El> {
    Some(match main.threads.menu? {
        Menu::Mode => modes(app, look, main, draft),
        Menu::Base => branches(app, look, main, draft),
        Menu::Repositories => repositories::menu(look, main, draft),
        Menu::Machine => crate::spread_view::menu(app, look, main),
    })
}
