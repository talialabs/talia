//! Commit, push and pull requests where the web app has them (`GitActionsControl.tsx`): two buttons
//! beside the branch in the details card, the list behind "⋯", and the dialogs "Commit changes" and
//! "… to default ref?".

pub mod pull;
pub mod repositories;

use rune::{Align, El, Icon, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, icon, row, text};
use rune_kit::{Dialog, TextArea};
use talia_native_client::commits::{BUSY, Item, Progress, Stacked, Status, elapsed};
use talia_native_client::time::Millis;
use talia_native_parts::badge::{Badge, Tone};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;
use talia_native_parts::menu::{self, Row};
use talia_native_parts::{popover, select};

use crate::app::commits::Success;
use crate::app::pullwork::At;
use crate::app::{App, Main, Screen};
use crate::diff_stat::signed;
use crate::floats::scrim;
use crate::icons;
use crate::left::{Left as _, Opener, and_back};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::prose::Prose as _;

/// The key of the commit's message.
pub const MESSAGE: &str = "commit-message";

/// The list of editors, and what opens it: beside the environment, or in a row of its own.
const EDITORS: &str = "editors";
const BY_MACHINE: &str = "environment-editors";
const BY_ITSELF: &str = "open-in-editors";

/// The list of Git actions, and what opens that of the thread's folder.
const ACTIONS: &str = "git-menu";
const OPTIONS: &str = "git-options";

/// Shows or puts away the list of editors, for the button with the key `from`.
fn toggle_editors(app: &mut App, from: &'static str) {
    if let Some(main) = app.main_mut() {
        let commits = &mut main.commits;
        commits.editors_open = commits.editors_open.is_none().then_some(from);
        // One list at a time, so that Escape closes the one that was opened last.
        main.close_git_menus();
    }
}

fn close_editors(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.commits.editors_open = None;
    }
}

/// A button at the end of a row, narrower than it is high, as the pairs there are.
fn end(look: &Look, key: &str, name: String, sign: &'static Icon) -> El {
    el().key(key.to_owned())
        .role("button")
        .focusable(true)
        .help(name.clone())
        .label(name)
        .size(26.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(sign, 16.0).color(look.muted))
}

/// What opens the list of editors at the end of a row.
fn chooser(look: &Look, main: &Main, key: &'static str) -> El {
    end(look, key, "Choose editor".to_owned(), &icons::CHEVRON_DOWN).opens_menu(
        main.commits.editors_open.is_some(),
        EDITORS,
        move |app, _| toggle_editors(app, key),
        close_editors,
    )
}

/// The row of the environment. Where the thread has a folder, its name opens the list of editors, and at its
/// end stand the preferred one's button and what opens the list too.
pub fn environment(look: &Look, main: &Main, line: El) -> El {
    if !opens(main) {
        return line;
    }
    let name = line
        .key("environment")
        .role("button")
        .focusable(true)
        .opens_menu(
            main.commits.editors_open.is_some(),
            EDITORS,
            |app, _| toggle_editors(app, "environment"),
            close_editors,
        )
        .label(format!("Run on: {}", main.environment))
        .radius(8.0)
        .hover_fill(look.hover)
        .grow(1.0)
        .min_w(0.0);
    machine(look, main, name)
}

/// The same for a `name` that is a button of its own, or none.
pub fn machine(look: &Look, main: &Main, name: El) -> El {
    if !opens(main) {
        return name;
    }
    let open = main.folder_preferred().map(|(_, editor)| {
        // No editor's own icon is drawn: each would need its notice.
        let name = format!("Open in {editor}");
        end(look, "environment-editor", name, &icons::EXTERNAL).on_press(open_preferred)
    });
    row()
        .key("machine-row")
        .items_center()
        .child(name)
        .children(open)
        .child(chooser(look, main, BY_MACHINE))
}

fn open_preferred(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.open_folder(None);
    }
}

/// What the list says where there is nothing to open with (`OpenInPicker`).
pub(crate) const NO_EDITORS: &str = "No installed editors found";

/// "Open in …" is there for the open thread's folder, also where there is no editor for it: the
/// list says so.
pub fn opens(main: &Main) -> bool {
    main.thread_row().is_some_and(|row| !row.cwd.is_empty())
}

/// The row of its own that "Open in" has where it does not stand beside the environment: a press
/// opens the folder in the preferred editor, and what stands at its end lists them all.
pub fn open_in(look: &Look, main: &Main) -> El {
    // The folder's own: on another machine they are this computer's editors.
    let preferred = main.folder_preferred();
    let words = preferred.map_or_else(
        || "Open in…".to_owned(),
        |(_, editor)| format!("Open in {editor}"),
    );
    let name = row()
        .key("open-in")
        .role("button")
        .focusable(true)
        .label(words.clone())
        .h(28.0)
        .px(10.0)
        .gap(10.0)
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.hover)
        .child(icon(&icons::EXTERNAL, 16.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(look.title).truncate());
    let name = match preferred {
        Some(_) => name.on_press(open_preferred),
        None => name.opens_menu(
            main.commits.editors_open.is_some(),
            EDITORS,
            |app, _| toggle_editors(app, "open-in"),
            close_editors,
        ),
    };
    row()
        .key("open-in-row")
        .items_center()
        .child(name)
        .child(chooser(look, main, BY_ITSELF))
}

/// "Open in …" and all the editors, under the environment's row. Where they end their group, the
/// card's line stands under them.
pub fn editors(look: &Look, main: &Main, ends: bool) -> Option<El> {
    let opener = Opener::card(main.commits.editors_open?);
    let line = |key: String, row: Row, words: &str, editor: Option<&'static str>| {
        row.icon(&icons::CODE)
            .build(look.paint())
            .key(key)
            .label(words.to_owned())
            .on_press(and_back(opener.clone(), move |app| {
                if let Some(main) = app.main_mut() {
                    main.open_folder(editor);
                }
            }))
    };
    let preferred = main.folder_preferred();
    let installed = main.folder_editors();
    let unreachable = main.folder_unreachable();
    let none = installed.is_empty() && unreachable.is_none();
    // Words alone are nothing for the keyboard, so then they have it themselves.
    let bare = installed.is_empty() && preferred.is_none();
    let note = |key: &str, words: String| {
        menu::note(look.paint(), words)
            .key(key.to_owned())
            .focusable(bare)
    };
    let first = preferred.map(|(_, name)| {
        let words = if name == "Files" || name == "Finder" || name == "File Explorer" {
            "Open in editor".to_owned()
        } else {
            format!("Open in {name}")
        };
        let keys = if cfg!(target_os = "macos") {
            "⌘O"
        } else {
            "Ctrl+O"
        };
        let row = Row::new(&words).keys(keys);
        line("open-preferred".to_owned(), row, &words, None)
    });
    let mut rows: Vec<El> = first.into_iter().collect();
    rows.push(menu::heading(look.paint(), "Open in…"));
    rows.extend(
        { installed.into_iter() }
            .map(|(id, name)| line(format!("open-in:{id}"), Row::new(name), name, Some(id))),
    );
    rows.extend(none.then(|| note("open-none", NO_EDITORS.to_owned())));
    rows.extend(unreachable.map(|why| note("open-unreachable", why)));
    rows.extend(main.folder_hint().map(|hint| note("open-hint", hint)));
    Some(
        menu::inside(rows)
            .key(EDITORS)
            .label("Open in…")
            .max_h(232.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .px(8.0)
            .py(6.0)
            .border_sides([1.0, 0.0, if ends { 0.0 } else { 1.0 }, 0.0], look.line)
            .closes_to(close_editors, opener),
    )
}

/// Escape ends the question of a merge.
pub fn key(app: &mut App, event: &KeyEvent) -> bool {
    event.key == Key::Escape && app.main_mut().is_some_and(Main::disarm_pulls)
}

/// The repository of the open thread's folder, once the server has said that it is one.
fn repository(main: &Main) -> Option<&Status> {
    main.git().filter(|status| status.is_repo)
}

/// The branch's row with the two buttons beside it.
pub fn beside(look: &Look, main: &Main, branch: El) -> El {
    if repository(main).is_none() {
        // As deep as beside its buttons, which come when the folder's state does.
        return row().child(col().grow(1.0).min_w(0.0).child(branch));
    }
    let busy = main.git_busy();
    let why = match main.git_items().push {
        Some(item) => item.why,
        None => Some("Add an \"origin\" remote before pushing.".to_owned()),
    };
    let push = square("git-push-button", "Push branch").child(if busy {
        look.spinner(14.0, look.muted)
    } else {
        icon(&icons::PUSH, 14.0).color(if why.is_some() {
            look.faint
        } else {
            look.muted
        })
    });
    let push = match why {
        _ if main.can_publish() && !busy => square("git-push-button", "Publish repository")
            .focusable(true)
            .hover_fill(look.hover)
            .help("Publish repository")
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_publish_dialog();
                }
            })
            .child(icon(&icons::PUSH_CLOUD, 14.0).color(look.muted)),
        Some(why) => push.aria_disabled(true).help(why),
        None => push
            .focusable(true)
            .hover_fill(look.hover)
            .help("Push branch")
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.run_git(Stacked::Push);
                }
            }),
    };
    let more = square(OPTIONS, "Git action options")
        .focusable(true)
        .opens_menu(
            main.commits.menu,
            ACTIONS,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.toggle_git_menu();
                }
            },
            |app| {
                if let Some(main) = app.main_mut() {
                    main.close_git_menus();
                }
            },
        )
        .hover_fill(look.hover)
        .help("Git action options")
        .child(icon(&icons::DOTS, 14.0).color(look.muted));
    row()
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(branch))
        .child(push)
        .child(more)
}

fn square(key: &str, name: &str) -> El {
    el().key(key)
        .role("button")
        .label(name.to_owned())
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
}

/// The linked pull requests, which need no repository.
pub fn pulls(look: &Look, main: &Main) -> Vec<El> {
    let mut rows = Vec::new();
    let read = main.pullwork_detail(At::Card);
    rows.extend(main.thread_pull().map(|pull| {
        let line = pull::card_row(look, &pull, read);
        crate::pullwork_view::card(look, main, line)
    }));
    rows.extend(crate::thread_pulls_view::card(look, main));
    rows
}

/// What stands under the branch: how an action goes on or what it has done, the list of actions, and
/// "Initialize Git" for a folder that is none.
pub fn under(look: &Look, main: &Main, now: Millis) -> Vec<El> {
    let mut rows = Vec::new();
    let Some(status) = main.git() else {
        return rows;
    };
    if !status.is_repo {
        if main.offers_git_init() {
            rows.push(initialize(look, main));
        }
        return rows;
    }
    let (progress, success) = (main.git_progress(), main.git_success());
    rows.extend(outcome(look, progress, success, now));
    if let Some(cwd) = main.status_folder().filter(|_| main.commits.menu) {
        let opener = Opener::card(OPTIONS);
        rows.push(menu(look, main, status, cwd, &opener, Vec::new()));
    }
    rows
}

/// The folder has nothing to commit, to push or to pull, and nothing of it goes on: a new thread's
/// card then has no buttons for that (`quietEmptyDraft`).
pub fn nothing_to_do(main: &Main) -> bool {
    let idle = !main.git_busy() && main.git_progress().is_none() && main.git_error().is_none();
    idle && main.git().is_none_or(|status| {
        status.is_repo
            && !status.has_changes
            && status.ahead == 0
            && status.behind == 0
            && !status.open_request
    })
}

/// How an action goes on, or what it has done.
fn outcome(
    look: &Look,
    progress: Option<&Progress>,
    success: Option<&Success>,
    now: Millis,
) -> Option<El> {
    if let Some(progress) = progress {
        let spent = progress.since.map(|since| elapsed(since, now));
        return Some(said(
            look,
            "git-progress",
            look.spinner(14.0, look.muted),
            &progress.status(),
            spent,
            progress.output.as_deref(),
        ));
    }
    let success = success?;
    Some(said(
        look,
        "git-success",
        icon(&icons::CHECK, 14.0).color(look.done),
        &success.title,
        None,
        success.description.as_deref(),
    ))
}

/// Two lines: what happens or has happened, and more of it.
fn said(
    look: &Look,
    key: &'static str,
    sign: El,
    words: &str,
    aside: Option<String>,
    under: Option<&str>,
) -> El {
    let label = under.map_or_else(|| words.to_owned(), |under| format!("{words}. {under}"));
    let head = row()
        .h(20.0)
        .gap(12.0)
        .items_center()
        .child(el().size(14.0, 14.0).center().child(sign))
        .child(
            text(words.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .truncate(),
        )
        .children(aside.map(|aside| text(aside).font(TINY).color(look.muted)));
    col()
        .key(key)
        .role("status")
        .label(label)
        .px(10.0)
        .py(4.0)
        .child(head)
        .children(under.map(|under| {
            text(under.to_owned())
                .font(TINY)
                .color(look.muted)
                .ml(26.0)
                .truncate()
        }))
}

fn initialize(look: &Look, main: &Main) -> El {
    let busy = main.git_busy();
    let words = if busy {
        "Initializing..."
    } else {
        "Initialize Git"
    };
    let line = row()
        .key("git-init")
        .role("button")
        .label(words)
        .h(28.0)
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .child(icon(&icons::BRANCH_PLUS, 16.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(look.title));
    if busy {
        return line.aria_disabled(true);
    }
    line.focusable(true)
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.init_git();
            }
        })
}

/// One row of the list, which `opener` opened and has the keyboard again after it. A dialog that the
/// row opens takes it from there, and gives it back there.
fn choice(
    look: &Look,
    key: &'static str,
    sign: &'static Icon,
    item: &Item,
    aside: Option<String>,
    opener: &Opener,
    choose: impl Fn(&mut Main) + 'static,
) -> El {
    let line = Row::new(&item.label).icon(sign);
    let line = match aside {
        Some(aside) => line.detail(aside),
        None => line,
    };
    let line = match &item.why {
        Some(why) => line.off(why).build(look.paint()),
        None => line
            .build(look.paint())
            .on_press(and_back(opener.clone(), move |app| {
                if let Some(main) = app.main_mut() {
                    choose(main);
                }
            })),
    };
    line.key(key).label(item.label.clone())
}

/// "Git actions", of the thread's folder or of a listed repository: each acts on `cwd`. `more` are
/// rows under them.
fn menu(
    look: &Look,
    main: &Main,
    status: &Status,
    cwd: &str,
    opener: &Opener,
    more: Vec<El>,
) -> El {
    let items = main.git_items_in(cwd);
    let on = |act: fn(&mut Main, &str)| {
        let cwd = cwd.to_owned();
        move |main: &mut Main| act(main, &cwd)
    };
    let term = status.term();
    let changed = status.files.len();
    let files = match changed {
        0 => None,
        1 => Some("1 file".to_owned()),
        count => Some(format!("{count} files")),
    };
    let detached = status.ref_name.is_none().then(|| {
        format!(
            "Detached HEAD: create and check out a branch to enable push and {} actions.",
            term.long()
        )
    });
    let behind = (status.ref_name.is_some()
        && !status.has_changes
        && status.behind > 0
        && status.ahead == 0)
        .then(|| "Behind upstream. Pull/rebase first.".to_owned());
    let warning = |words: String, color| text(words).font(TINY).color(color).px(8.0).py(6.0).wrap();
    let mut rows = vec![menu::heading(look.paint(), "Git actions")];
    rows.extend(items.commit.as_ref().map(|item| {
        let act = on(Main::open_commit_dialog_in);
        choice(look, "git-commit", &icons::COMMIT, item, files, opener, act)
    }));
    let commit_push = on(|main, cwd| main.run_git_in(cwd, Stacked::CommitPush));
    let push = on(|main, cwd| main.run_git_in(cwd, Stacked::Push));
    let create = on(|main, cwd| main.run_git_in(cwd, Stacked::CreatePr));
    let line = |key, sign, item: Option<&Item>, act| {
        item.map(|item| choice(look, key, sign, item, None, opener, act))
    };
    rows.extend(line(
        "git-commit-push",
        &icons::PUSH,
        items.commit_push.as_ref(),
        commit_push,
    ));
    rows.extend(line(
        "git-push",
        &icons::PUSH_CLOUD,
        items.push.as_ref(),
        push,
    ));
    rows.extend(line(
        "git-pull",
        &icons::PULL,
        items.pull.as_ref(),
        on(Main::pull_in),
    ));
    rows.extend(line(
        "git-create",
        &icons::PULL_REQUEST,
        items.create.as_ref(),
        create,
    ));
    rows.extend(line(
        "git-sync",
        &icons::SYNC,
        items.sync.as_ref(),
        on(Main::sync_in),
    ));
    if main.status_folder() == Some(cwd) && main.can_publish() {
        // The last one for a repository with no place to push to.
        let publish = Item {
            label: "Publish repository...".to_owned(),
            why: main.git_busy().then(|| BUSY.to_owned()),
        };
        let act = Main::open_publish_dialog;
        rows.push(choice(
            look,
            "git-publish",
            &icons::PUSH_CLOUD,
            &publish,
            None,
            opener,
            act,
        ));
    }
    rows.extend(detached.map(|words| warning(words, look.waiting)));
    rows.extend(behind.map(|words| warning(words, look.waiting)));
    rows.extend(
        main.git_error_in(cwd)
            .map(|words| warning(words.to_owned(), look.failed)),
    );
    rows.extend(more);
    menu::inside(rows)
        .key(ACTIONS)
        .label("Git actions")
        .px(8.0)
        .py(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .closes_to(
            |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_git_menus();
                }
            },
            opener.clone(),
        )
}

/// The dialogs that are open, over the whole window.
pub fn layers(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let look = app.look(dark);
    let mut layers = Vec::new();
    commit_dialog(look, main, &mut layers);
    question(look, main, &mut layers);
    repositories::picker(look, main, &mut layers);
    layers
}

fn button(look: &Look, key: &str, words: &str, variant: Variant, run: fn(&mut Main)) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                run(main);
            }
        })
        .key(key.to_owned())
}

/// A button that cannot be pressed now.
fn off(look: &Look, key: &str, words: &str, variant: Variant) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Compact)
        .disabled(true)
        .build(look.paint())
        .key(key.to_owned())
}

fn caption(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(SMALL_MEDIUM).color(look.title)
}

fn commit_dialog(look: &Look, main: &Main, layers: &mut Vec<El>) {
    let Some(dialog) = &main.commits.dialog else {
        return;
    };
    let status = main.dialog_status();
    let (chosen, all) = main.chosen_files();
    let branch = status
        .and_then(|status| status.ref_name.clone())
        .unwrap_or_else(|| "(detached HEAD)".to_owned());
    let default = status.is_some_and(|status| status.is_default_ref);

    let (sign, words, badge) = if dialog.new_branch {
        (&icons::BRANCH_PLUS, "New branch".to_owned(), false)
    } else {
        (&icons::BRANCH, branch.clone(), default)
    };
    let paint = look.paint();
    let badge = badge.then(|| {
        Badge::new("default")
            .tone(Tone::Of(look.waiting))
            .build(paint)
    });
    let open = dialog.choosing;
    let target = select::holds(
        select::outlined(paint, words.clone(), open, false),
        Some(icon(sign, 14.0).color(look.muted)),
        badge,
    );
    let targets = col().gap(6.0).child(caption(look, "Branch")).child(
        target
            .key(BRANCH)
            .w_full()
            .label(words)
            // The keyboard starts here, as the web app's does: on the dialog's "×" a space
            // typed before the message field is pressed would close it.
            .autofocus()
            .opens_menu(
                open,
                BRANCHES,
                |app, _| choosing(app, |now| !now),
                close_branches,
            )
            // After it: what takes a press is a button by itself.
            .role("combobox"),
    );

    let every = chosen == all;
    let files = col()
        .gap(6.0)
        .child(
            row()
                .items_center()
                .child(caption(look, "Files"))
                .child(el().grow(1.0))
                .children((all > 1).then(|| {
                    let words = if every { "Exclude all" } else { "Include all" };
                    el().key("commit-include")
                        .role("button")
                        .focusable(true)
                        .label(words)
                        .on_press(move |app: &mut App| {
                            if let Some(main) = app.main_mut() {
                                main.include_all(!every);
                            }
                        })
                        .child(text(words).font(TINY_MEDIUM).color(look.muted))
                })),
        )
        .child(file_list(look, main, status));

    let message = TextArea::new(&dialog.message)
        .label("Commit message (optional)")
        .placeholder("Leave empty to auto-generate")
        .width(None)
        .auto_grow(3, 8)
        // The field has Return before the dialog and its button do: a new line, and the commit with
        // Cmd or Ctrl.
        .return_inserts_newline(true)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.submit_commit();
            }
        })
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match &mut main.commits.dialog {
                Some(dialog) => &mut dialog.message,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .prose()
        .key(MESSAGE);

    let words = if dialog.new_branch {
        "Commit on new branch"
    } else {
        "Commit"
    };
    let keys = if cfg!(target_os = "macos") {
        "cmd+enter"
    } else {
        "ctrl+enter"
    };
    let submit = Button::new(words)
        .variant(Variant::Default)
        .size(Size::Compact)
        .shortcut(keys)
        .show_shortcut()
        .disabled(chosen == 0 || main.git_busy_in(&dialog.cwd))
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.submit_commit();
            }
        })
        .key("commit-submit");
    let count = if all == 1 {
        format!("{chosen} of {all} file")
    } else {
        format!("{chosen} of {all} files")
    };
    let footer = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .child(text(count).font(TINY).color(look.muted))
                .children((all > chosen).then(|| {
                    text(format!("{} excluded", all - chosen))
                        .font(TINY)
                        .color(look.muted)
                })),
        )
        .child(button(
            look,
            "commit-cancel",
            "Cancel",
            Variant::Secondary,
            Main::close_commit_dialog,
        ))
        .child(submit);

    Dialog::new("commit-dialog", "Commit changes")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_commit_dialog();
            }
        })
        .on_key(commits_by_key)
        .child(
            col()
                .gap(14.0)
                .children(folder(look, main, &dialog.cwd))
                .child(targets)
                .child(files)
                .child(
                    col()
                        .gap(6.0)
                        .child(caption(look, "Commit message (optional)"))
                        .child(message),
                ),
        )
        .footer(footer)
        .build(&look.kit, layers);
    if open {
        layers.extend(branches(look, dialog.new_branch, &branch, default));
    }
}

/// The select of the commit's branch, and its list.
const BRANCH: &str = "commit-branch";
const BRANCHES: &str = "commit-branches";

fn choosing(app: &mut App, change: impl FnOnce(bool) -> bool) {
    if let Some(dialog) = app.main_mut().and_then(|main| main.commits.dialog.as_mut()) {
        dialog.choosing = change(dialog.choosing);
    }
}

fn close_branches(app: &mut App) {
    choosing(app, |_| false);
}

/// The two branches a commit can go to, under their button, and what closes them on a press beside them.
fn branches(look: &Look, new: bool, branch: &str, default: bool) -> [El; 2] {
    let paint = look.paint();
    let choose = |new_branch: bool| {
        and_back(Opener::window(BRANCH), move |app: &mut App| {
            close_branches(app);
            if let Some(dialog) = app.main_mut().and_then(|main| main.commits.dialog.as_mut()) {
                dialog.new_branch = new_branch;
            }
        })
    };
    let current = Row::choice(branch, !new).icon(&icons::BRANCH);
    let current = if default {
        current.detail("default")
    } else {
        current
    };
    let other = Row::choice("New branch", new)
        .icon(&icons::BRANCH_PLUS)
        .detail(format!("from {branch}"))
        .cut();
    let rows = [
        (current, "commit-on-current", false),
        (other, "commit-on-new", true),
    ];
    let rows = rows.map(|(row, key, new)| {
        let row = row.build(paint).key(key).on_press(choose(new));
        // After it: what takes a press is a button by itself.
        row.role("menuitemradio")
    });
    let at = popover::At {
        anchor: BRANCH.into(),
        side: Side::Bottom,
        align: Align::Start,
    };
    let list = menu::menu::<App>(paint, at, 200.0, rows);
    let list = popover::as_wide_as(list, BRANCH)
        .key(BRANCHES)
        .label("Branch")
        // It lies over the dialog and not in it, and the key of the dialog's button commits here too.
        .on_key(commits_by_key)
        .closes_to(close_branches, Opener::window(BRANCH));
    [scrim("commit-branches-scrim", BRANCH, close_branches), list]
}

/// Commits by Return with Cmd or Ctrl.
fn commits_by_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let chord = event.mods.cmd || event.mods.ctrl;
    let sends = event.key == Key::Enter && chord && !tx.key_repeat();
    let Some(main) = app.main_mut().filter(|_| sends) else {
        return false;
    };
    main.submit_commit();
    true
}

/// The project or the listed repository the commit goes into.
fn folder(look: &Look, main: &Main, cwd: &str) -> Option<El> {
    let (kind, name) = match main.repository_name(cwd) {
        Some(name) => ("Repository", name),
        None => ("Folder", main.thread_row()?.project.clone()),
    };
    (!name.is_empty()).then(|| {
        row()
            .gap(6.0)
            .child(text(kind).font(TINY).color(look.muted))
            .child(text(name).font(TINY).color(look.text).truncate())
    })
}

/// The changed files, each with a box that takes it out of the commit.
fn file_list(look: &Look, main: &Main, status: Option<&Status>) -> El {
    let quiet = |words: &str| {
        text(words.to_owned())
            .font(SMALL)
            .color(look.muted)
            .px(10.0)
            .py(8.0)
    };
    let Some(status) = status else {
        let error = main.commits.dialog.as_ref();
        return match error.and_then(|dialog| main.git_error_in(&dialog.cwd)) {
            Some(error) => quiet(error).color(look.failed).wrap(),
            None => row().py(8.0).child(look.spinner(16.0, look.muted)),
        };
    };
    if status.files.is_empty() {
        return quiet("No changed files.");
    }
    let opens = main.preferred_editor().is_some() && status.root.is_some();
    let lines = status.files.iter().map(|file| {
        let excluded = main.file_excluded(&file.path);
        let (directory, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let path = file.path.clone();
        let include = Checkbox::new(!excluded)
            .label(format!("Include {path}"))
            .hide_label()
            .on_toggle(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_commit_file(&path);
                }
            })
            .build(look.paint())
            .key("include");
        let [more, less] = signed(file.insertions, file.deletions);
        let count = |words: String, lines: u64, color| {
            (lines > 0).then(|| text(words).font(TINY.mono()).color(color))
        };
        let named = row()
            .key("open")
            .label(format!("Open {}", file.path))
            .grow(1.0)
            .min_w(0.0)
            .gap(10.0)
            .items_center()
            .child(icon(&icons::DIFF, 14.0).color(look.working))
            .child(
                text(name.to_owned())
                    .font(SMALL)
                    .color(if excluded { look.muted } else { look.text })
                    .truncate(),
            )
            .child(
                text(directory.to_owned())
                    .font(TINY)
                    .color(look.faint)
                    .grow(1.0)
                    .truncate(),
            );
        let named = if opens {
            let path = file.path.clone();
            named
                .role("button")
                .focusable(true)
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.open_changed_file(&path);
                    }
                })
        } else {
            named
        };
        row()
            .key(format!("file:{}", file.path))
            .h(32.0)
            .px(8.0)
            .gap(10.0)
            .items_center()
            .child(include)
            .child(named)
            .children(count(more, file.insertions, look.muted))
            .children(count(less, file.deletions, look.muted))
    });
    col()
        .key("commit-files")
        .max_h(208.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(lines)
}

/// Before an action that goes to the default branch.
fn question(look: &Look, main: &Main, layers: &mut Vec<El>) {
    let Some(question) = &main.commits.question else {
        return;
    };
    let footer = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(button(
            look,
            "question-abort",
            "Abort",
            Variant::Secondary,
            |main| main.commits.question = None,
        ))
        .child(el().grow(1.0))
        .child(button(
            look,
            "question-continue",
            &question.words.go_on,
            Variant::Secondary,
            |main| main.answer_question(false),
        ))
        .child(if question.no_branch.is_some() {
            off(
                look,
                "question-branch",
                "Check out feature branch & continue",
                Variant::Default,
            )
        } else {
            button(
                look,
                "question-branch",
                "Check out feature branch & continue",
                Variant::Default,
                |main| main.answer_question(true),
            )
        });
    let mut dialog = Dialog::new("git-question", question.words.title.clone())
        .description(question.words.description.clone())
        .open(true)
        .width(576.0)
        .fit()
        .body_padded(true)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.commits.question = None;
            }
        })
        .footer(footer);
    if let Some(note) = &question.no_branch {
        dialog = dialog.child(text(note.clone()).font(TINY).color(look.muted).wrap());
    }
    dialog.build(&look.kit, layers);
}
