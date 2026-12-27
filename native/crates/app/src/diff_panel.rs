//! The Diff tab: which changes, the files they are in, and their patches.

use std::ops::Range;
use std::rc::Rc;

use rune::{El, Icon, PointerPress, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::diff::{DiffState, DiffView};
use talia_native_client::changes::{Changed, Turn, commits};
use talia_native_client::time;

use crate::app::changes::{File, Menu, Phase, Scope};
use crate::app::notices::Notice;
use crate::app::small_menu::Act;
use crate::app::{App, Main, PaneId};
use crate::broadcast_view;
use crate::diff_base;
use crate::diff_comments;
use crate::diff_stat::grouped;
use crate::diff_tree;
use crate::floats::Floats as _;
use crate::icons;
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pane_view;

const ROW: f32 = 32.0;
/// Narrower than this the header of two pickers has no counts and no layout switch (`@max-[30rem]`).
const CRAMPED: f32 = 480.0;

/// The diff of a thread that a pane shows.
fn state<'a>(app: &'a App, pane: PaneId, thread: &str) -> &'a DiffState {
    app.main_with(pane)
        .map_or(&app.no_diff, |main| &main.changes.of(Some(thread)).view)
}

fn state_mut<'a>(app: &'a mut App, pane: PaneId, thread: &str) -> &'a mut DiffState {
    app.diff_of(pane, |main| main.changes.view_of(thread))
}

/// The tab, in a pane `wide` points across.
pub fn view(app: &App, main: &Main, dark: bool, wide: f32) -> El {
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(header(app.look(dark), main, wide))
        .child(content(app, main, dark, wide))
}

fn scope_words(main: &Main, turns: &[Turn]) -> String {
    match main.diff_scope() {
        Scope::Branch => "Branch changes".to_owned(),
        Scope::Uncommitted => "Working tree".to_owned(),
        Scope::Commit => main.diff_subject().unwrap_or("Commit").to_owned(),
        Scope::Call => "Tool call".to_owned(),
        Scope::Turn(chosen) => {
            let older = turns
                .iter()
                .skip(1)
                .find(|turn| Some(turn.ordinal) == chosen);
            older.map_or_else(
                || "Latest turn".to_owned(),
                |turn| format!("Turn {}", turn.ordinal),
            )
        }
    }
}

/// A button of the header that is only a sign.
fn sign(look: &Look, key: &'static str, label: &str, which: &'static Icon) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(which, 14.0).color(look.muted))
}

/// The same for a switch.
fn switch(look: &Look, key: &'static str, label: &str, which: &'static Icon, on: bool) -> El {
    let button = sign(look, key, label, which).checked(on);
    if on { button.fill(look.hover) } else { button }
}

/// "Diff layout": the two views side by side, as one switch.
fn layout(look: &Look, split: bool) -> El {
    let one = |key: &'static str, label: &str, which: &'static Icon, to: bool| {
        let on = split == to;
        let button = el()
            .key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .help(label)
            .checked(on)
            .h(24.0)
            .px(8.0)
            .radius(6.0)
            .center()
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut().filter(|main| main.changes.split != to) {
                    main.toggle_split();
                }
            })
            .child(icon(which, 14.0).color(if on { look.text } else { look.muted }));
        if on {
            button.fill(look.raised).box_shadow(look.raised_shadow)
        } else {
            button.hover_fill(look.hover)
        }
    };
    row()
        .key("diff-layout")
        .role("group")
        .label("Diff layout")
        .padding(2.0)
        .gap(2.0)
        .radius(8.0)
        .fill(look.hover)
        .child(one(
            "diff-stacked",
            "Stacked diff view",
            &icons::ROWS,
            false,
        ))
        .child(one(
            "diff-side-by-side",
            "Split diff view",
            &icons::COLUMNS,
            true,
        ))
}

/// The lines all the files gained and lost.
fn counts(look: &Look, added: u64, removed: u64) -> El {
    let count = |words: String, ink| {
        text(words)
            .font(TINY)
            .color(ink)
            .font_features([(*b"tnum", 1)])
    };
    row()
        .key("diff-counts")
        .gap(4.0)
        .mr(4.0)
        .label(format!("{added} additions, {removed} deletions"))
        .child(count(format!("+{}", grouped(added)), look.added))
        .child(count(format!("\u{2212}{}", grouped(removed)), look.removed))
}

/// What can be done with the diff, at the right of the header (`DiffPanel.tsx`).
fn tools(look: &Look, main: &Main, wide: f32) -> Vec<El> {
    let state = &main.changes;
    let press = |button: El, act: fn(&mut Main)| {
        button.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                act(main);
            }
        })
    };
    let files = main.diff_files();
    let mut tools = Vec::new();
    if wide >= CRAMPED && !files.is_empty() {
        let (added, removed) = files.iter().fold((0, 0), |(added, removed), file| {
            (added + file.entry.additions, removed + file.entry.deletions)
        });
        tools.push(counts(look, added, removed));
    }
    if main.can_refresh_diff() {
        let refresh = sign(look, "diff-refresh", "Refresh diff", &icons::SYNC);
        tools.push(press(refresh, Main::refresh_diff));
    }
    if !files.is_empty() {
        let (words, which) = if files.iter().any(|file| file.open) {
            ("Collapse all files", &icons::CHEVRONS_IN)
        } else {
            ("Expand all files", &icons::CHEVRONS_OUT)
        };
        let all = sign(look, "diff-all", words, which);
        tools.push(press(all, Main::toggle_all_files));
    }
    if wide >= CRAMPED {
        tools.push(layout(look, state.split));
    }
    let wraps = !state.unwrapped;
    let words = if wraps {
        "Disable line wrapping"
    } else {
        "Enable line wrapping"
    };
    let wrap = switch(look, "diff-wrap", words, &icons::WRAP, wraps);
    tools.push(press(wrap, Main::toggle_wrap));
    let hidden = !state.spaces;
    let words = if hidden {
        "Show whitespace changes"
    } else {
        "Hide whitespace changes"
    };
    let spaces = switch(look, "diff-spaces", words, &icons::PILCROW, hidden);
    tools.push(press(spaces, Main::toggle_spaces));
    let tests = main.diff_tests();
    if tests > 0 {
        let hides = main.hides_test_files();
        let words = match tests {
            _ if !hides => "Hide test files".to_owned(),
            1 => "Show 1 hidden test file".to_owned(),
            tests => format!("Show {tests} hidden test files"),
        };
        let button = switch(
            look,
            "diff-hide-tests",
            "Hide test files",
            &icons::FLASK_OFF,
            hides,
        );
        tools.push(press(button.help(words), Main::toggle_hide_tests));
    }
    if !files.is_empty() {
        let words = if state.tree {
            "Hide file tree"
        } else {
            "Show file tree"
        };
        let tree = switch(
            look,
            "diff-tree-toggle",
            words,
            &icons::FOLDER_TREE,
            state.tree,
        );
        tools.push(press(tree, |main| main.changes.tree = !main.changes.tree));
    }
    tools
}

fn header(look: &Look, main: &Main, wide: f32) -> El {
    let words = scope_words(main, &main.diff_turns());
    let scope = row()
        .key("diff-scope")
        .role("button")
        .focusable(true)
        .label(format!("Diff scope: {words}"))
        .opens_list(main.scope_menu_is_open(), "diff-menu", |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.diff_mut().menu = None;
            }
        })
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App, tx: &mut Tx| {
            let open = app.main().is_some_and(Main::scope_menu_is_open);
            if !open {
                open_list(app, tx, Menu::Scope);
            } else if let Some(main) = app.main_mut() {
                main.diff_mut().menu = None;
            }
        })
        .min_w(0.0)
        .child(
            text(words)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate()
                .max_w(220.0)
                .min_w(0.0)
                .shrink(),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted));
    // Beside a commit or a repository the words of the scope give way too, as in the web app.
    let gives = main.diff_commit().is_some() || !main.diff_sections().is_empty();
    let scope = if gives { scope.shrink() } else { scope };
    let base = main.diff_base().map(|base| {
        row()
            .key("diff-base")
            // As in the web app, so that a digit pressed here answers no question.
            .role("combobox")
            .focusable(true)
            .label(format!("Change comparison target. Currently {base}"))
            .expanded(main.diff().menu == Some(Menu::Base))
            .h(28.0)
            .min_w(0.0)
            .shrink()
            .px(8.0)
            .gap(6.0)
            .radius(8.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.diff_mut().by_keys = tx.by_keys();
                    main.open_diff_menu(Menu::Base);
                    // The press has left the focus on the button.
                    pane_view::focus(main, tx, "base-search");
                }
            })
            .child(
                text(format!("vs {base}"))
                    .font(SMALL)
                    .color(look.muted)
                    .truncate()
                    .max_w(190.0)
                    .min_w(0.0)
                    .shrink(),
            )
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted))
    });
    let scope = at(main, "diff-scope", scope);
    // What gives way in a narrow panel; the buttons at the right keep their place.
    let said = row()
        .grow(1.0)
        .min_w(0.0)
        .shrink()
        .clip_x()
        .gap(8.0)
        .items_center()
        .child(if gives {
            scope.min_w(56.0).shrink()
        } else {
            scope
        })
        .children(repository_crumbs(look, main))
        .children(main.diff_commit().map(|sha| shown_commit(look, main, sha)))
        .children(base.map(|base| at(main, "diff-base", base).min_w(36.0).shrink()));
    // Two pickers, or a commit's hash that is pressed, leave less room for the rest.
    let picks = main.diff_commit().is_some()
        || main.diff_base().is_some()
        || !main.diff_sections().is_empty();
    row()
        .h(40.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(said)
        .child(
            row()
                .key("diff-tools")
                .gap(4.0)
                .items_center()
                .children(tools(look, main, if picks { wide } else { f32::MAX })),
        )
}

/// Opens one of the tab's lists, from its button or from a row of another. One that the keyboard
/// opens has the keyboard, as a menu of a web page.
fn open_list(app: &mut App, tx: &mut Tx, menu: Menu) {
    let by_keys = tx.by_keys();
    if let Some(main) = app.main_mut() {
        main.diff_mut().by_keys = by_keys;
        main.open_diff_menu(menu);
        if by_keys && main.diff().menu.is_some() {
            tx.focus_next_in("diff-menu", true);
        }
    }
}

/// What a press opens the commit's page with, where the forge has one.
fn host_link(look: &Look, key: String, sha: &str, address: String) -> El {
    row()
        .key(key)
        .focusable(true)
        .label(format!("Open commit {} on host", commits::short(sha)))
        .radius(5.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            // The list of commits closes, as a menu does.
            if let Some(main) = app.main_mut() {
                main.diff_mut().menu = None;
            }
            if !crate::links_view::open_web(app, &address, tx)
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(address.clone()));
            }
        })
}

/// The commit that is shown, beside the scope; a press opens it on the forge.
fn shown_commit(look: &Look, main: &Main, sha: &str) -> El {
    let words = text(commits::short(sha).to_owned())
        .font(TINY.mono())
        .color(look.muted);
    match main.commit_address(sha) {
        Some(address) => host_link(look, "diff-commit".to_owned(), sha, address)
            .role("link")
            .px(3.0)
            .gap(3.0)
            .child(words)
            .child(icon(&icons::EXTERNAL, 10.0).color(look.muted)),
        None => col().key("diff-commit").child(words),
    }
}

/// Which repository is read, and which of a turn's repositories is shown.
fn repository_crumbs(look: &Look, main: &Main) -> Vec<El> {
    let crumb = |key: &'static str, words: String, menu: Menu| {
        let button = row()
            .key(key)
            .role("button")
            .focusable(true)
            .label(format!("Repository: {words}"))
            .opens_list(
                main.diff().menu == Some(menu),
                "diff-menu",
                |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.diff_mut().menu = None;
                    }
                },
            )
            .h(28.0)
            .min_w(0.0)
            .shrink()
            .px(8.0)
            .gap(6.0)
            .radius(8.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| open_list(app, tx, menu))
            .child(
                text(words)
                    .font(SMALL)
                    .color(look.muted)
                    .truncate()
                    .max_w(190.0)
                    .min_w(0.0)
                    .shrink(),
            )
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted));
        at(main, key, button).min_w(56.0).shrink()
    };
    let mut crumbs = Vec::new();
    let git = !matches!(main.diff_scope(), Scope::Turn(_) | Scope::Call);
    if git && !main.diff_repositories().is_empty() {
        let words = main.diff_repository().map(|one| one.name);
        let words = words.unwrap_or_else(|| main.diff_folder_name());
        crumbs.push(crumb("diff-repository", words, Menu::Repository));
    }
    if !main.diff_sections().is_empty() {
        let words = main.diff_section().map(|one| one.name.clone());
        let words = words.unwrap_or_else(|| ALL_REPOSITORIES.to_owned());
        crumbs.push(crumb("diff-section", words, Menu::Sections));
    }
    crumbs
}

const ALL_REPOSITORIES: &str = "All repositories";

/// The repositories the Git scopes can read; the thread's folder first, where it is one.
fn repositories(look: &Look, main: &Main) -> Vec<El> {
    let at = main.diff_repository().map(|one| one.path);
    let folder = (!main.has_no_repository()).then(|| {
        let words = main.diff_folder_name();
        let on = at.is_none();
        choice("repository:folder".to_owned(), words, on, look, |main| {
            main.choose_repository(None);
        })
    });
    let others = main.diff_repositories().into_iter().enumerate();
    let others = others.map(|(index, one)| {
        let on = at.as_deref() == Some(one.path.as_str());
        let path = one.path;
        choice(
            format!("repository:{index}"),
            one.name,
            on,
            look,
            move |main| main.choose_repository(Some(path.clone())),
        )
    });
    folder.into_iter().chain(others).collect()
}

/// The repositories the shown turn changed.
fn sections(look: &Look, main: &Main) -> Vec<El> {
    let at = main.diff_section().map(|one| one.key.clone());
    let on = at.is_none();
    let all = choice(
        "section:all".to_owned(),
        ALL_REPOSITORIES.to_owned(),
        on,
        look,
        |main| main.choose_section(None),
    );
    let each = main.diff_sections().iter().enumerate();
    let each = each.map(|(index, one)| {
        let on = at.as_deref() == Some(one.key.as_str());
        let key = one.key.clone();
        let row = choice(
            format!("section:{index}"),
            one.name.clone(),
            on,
            look,
            move |main| main.choose_section(Some(key.clone())),
        );
        // Where it lies is said when its name does not say it.
        let inside = &one.relative_path;
        let place = (!inside.is_empty() && *inside != one.name).then(|| {
            text(inside.clone())
                .font(TINY)
                .color(look.muted)
                .truncate()
                .min_w(0.0)
        });
        row.children(place)
    });
    std::iter::once(all).chain(each).collect()
}

/// Where a list of the Diff tab opens. Another pane may show a diff too, and a list is placed by
/// one key only.
fn place(main: &Main, button: &str) -> String {
    format!("{}:{button}", main.pane_key())
}

fn at(main: &Main, name: &str, button: El) -> El {
    row().key(place(main, name)).min_w(0.0).child(button)
}

/// What is said in place of files.
fn says(look: &Look, title: &str, words: Option<String>) -> El {
    col()
        .grow(1.0)
        .center()
        .gap(6.0)
        .px(24.0)
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .children(words.map(|words| text(words).font(TINY).color(look.muted).center().wrap()))
}

fn content(app: &App, main: &Main, dark: bool, wide: f32) -> El {
    let look = app.look(dark);
    let scope = main.diff_scope();
    let phase = main.diff_phase();
    let none = scope != Scope::Call && !main.diff_is_git() && !main.diff_resolving();
    if none {
        return says(
            look,
            "Not a git repository",
            Some("Diffs compare git checkpoints, so this folder has none to show.".to_owned()),
        );
    }
    if matches!(scope, Scope::Turn(_)) && main.diff_turns().is_empty() {
        return says(
            look,
            "No turns yet",
            Some("Each finished turn's changes land here.".to_owned()),
        );
    }
    // Without one, the folder or the thread is not known yet: it is asked for once it is.
    match phase.unwrap_or(&Phase::Loading) {
        Phase::Loading => {
            let words = match scope {
                Scope::Branch => "Loading changes...",
                Scope::Uncommitted => "Loading uncommitted changes...",
                Scope::Turn(_) => "Loading checkpoint diff...",
                Scope::Commit => "Loading commit...",
                Scope::Call => "Loading tool call diff...",
            };
            col()
                .grow(1.0)
                .center()
                .child(text(words).font(TINY).color(look.muted))
        }
        Phase::Failed(reason) => {
            let again = el()
                .key("diff-again")
                .role("button")
                .focusable(true)
                .label("Try again")
                .h(28.0)
                .px(12.0)
                .radius(8.0)
                .border(1.0, look.edge)
                .center()
                .hover_fill(look.hover)
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.refresh_diff();
                    }
                })
                .child(text("Try again").font(TINY_MEDIUM).color(look.text));
            says(look, "Couldn't load this diff", Some(reason.clone()))
                .child(el().h(4.0))
                .child(again)
        }
        Phase::Ready if main.diff_files().is_empty() && main.diff_tests() > 0 => {
            let tests = main.diff_tests();
            let words = if tests == 1 {
                "1 test file hidden".to_owned()
            } else {
                format!("{tests} test files hidden")
            };
            let show = el()
                .key("diff-show-tests")
                .role("button")
                .focusable(true)
                .label("Show test files")
                .h(28.0)
                .px(12.0)
                .radius(8.0)
                .border(1.0, look.edge)
                .center()
                .hover_fill(look.hover)
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.toggle_hide_tests();
                    }
                })
                .child(text("Show test files").font(TINY_MEDIUM).color(look.text));
            says(look, &words, None).child(el().h(4.0)).child(show)
        }
        // As the web app: nothing was read, which says nothing about changes.
        Phase::Ready if main.diff_files().is_empty() && main.diff_absent() => says(
            look,
            "No patch available",
            Some("There is nothing to show for this selection.".to_owned()),
        ),
        Phase::Ready if main.diff_files().is_empty() => {
            let words = match scope {
                Scope::Branch => "This branch has no changes against its base.",
                Scope::Uncommitted => "The working tree matches the last commit.",
                Scope::Turn(_) => "This turn left every file as it was.",
                Scope::Commit => "This commit has no changes.",
                Scope::Call => {
                    return says(
                        look,
                        "No patch available",
                        Some("There is nothing to show for this selection.".to_owned()),
                    );
                }
            };
            says(look, "No changes", Some(words.to_owned()))
        }
        Phase::Ready => files(app, main, dark, wide),
    }
}

fn files(app: &App, main: &Main, dark: bool, wide: f32) -> El {
    let look = app.look(dark);
    let cut = main.diff_truncated().then(|| {
        // A turn's patch is all there is of it: what is cut is counted nowhere.
        let words = match main.diff_scope() {
            Scope::Turn(_) | Scope::Call => {
                "This preview exceeds the size limit. Changes shown are incomplete."
            }
            _ => {
                "This preview exceeds the size limit. Changes shown are incomplete. \
                 Totals include all changes."
            }
        };
        col()
            .key("diff-cut")
            .px(12.0)
            .py(8.0)
            .child(text(words).font(TINY).color(look.waiting).wrap())
    });
    let pane = main.pane();
    let thread: Rc<str> = main.thread_id().unwrap_or_default().into();
    let [read, change, drawn, hidden] = std::array::from_fn(|_| Rc::clone(&thread));
    let list = DiffView::new(
        move |app: &App| state(app, pane, &read),
        move |app: &mut App| state_mut(app, pane, &change),
    )
    .handlers_version((pane, &thread))
    // The arrows move over the lines, and ⌘C copies the selected ones.
    .focusable(true)
    .header_height(ROW)
    .text_highlights(move |app: &App, file, at| {
        broadcast_view::line(app, state(app, pane, &hidden).line_text(file, at))
    })
    .code_font(app.look(dark).code_font)
    .syntax_theme(app.look(dark).syntax_theme())
    .file_header(move |app: &App, index, _| {
        let look = app.look(dark);
        pane_view::later(app, pane, |main| {
            let file = main.diff_files().get(index);
            let header = file.map_or_else(el, |file| {
                let opens = main.changed_opens(&file.entry.path);
                on_ground(look, name(look, index, file, opens))
            });
            broadcast_view::shown(app, header)
        })
    })
    // "+" beside a line, while no comment is being written.
    .comment_filter({
        let free = main.writing_line_comment().is_none();
        let patches = main.lines_of_patches();
        move |file, at| {
            let side = usize::from(at.side == rune_kit::diff::Side::New);
            let within = |hunk: &[Range<u32>; 2]| hunk[side].contains(&at.line);
            free && patches
                .get(&file)
                .is_none_or(|hunks| hunks.iter().any(within))
        }
    })
    .on_comment(move |app: &mut App, lines, tx: &mut Tx| {
        pane_view::act_in(app, pane, |app| {
            if let Some(main) = app.main_mut() {
                main.start_line_comment(lines);
                pane_view::focus(main, tx, diff_comments::FIELD);
            }
        });
    })
    .annotation(move |app: &App, mark| {
        let look = app.look(dark);
        let card = |main: &Main| diff_comments::card(look, main, mark);
        let card = broadcast_view::shown(app, pane_view::later(app, pane, card));
        DiffView::<App>::sticky_annotation(state(app, pane, &drawn), card)
    })
    .file_note(move |app: &App, index| {
        let look = app.look(dark);
        let note = pane_view::later(app, pane, |main| note(look, main.diff_files().get(index)));
        broadcast_view::shown(app, note)
    });
    // Of a turn and of a tool call there is only the patch.
    let list = if main.diff_opens_lines() {
        list.on_fetch_text(move |app: &mut App, file, _| {
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.read_diff_context(file);
                }
            });
        })
    } else {
        list
    };
    let list = list
        .build(app, &look.kit)
        // The keyboard stands on it as a whole.
        .label("Changes");
    let diff = col()
        .key("diff-files")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .on_secondary_press(selection_menu)
        .child(list);
    let tree = main
        .changes
        .tree
        .then(|| diff_tree::view(app, main, dark, wide));
    let body = row()
        .key("diff-body")
        .grow(1.0)
        .min_h(0.0)
        .child(diff)
        .children(tree.into_iter().flatten());
    col().grow(1.0).min_h(0.0).children(cut).child(body)
}

/// The menu of a press with the other button on selected lines. Selected words have the menu that
/// text has everywhere.
fn selection_menu(app: &mut App, at: PointerPress, _: &mut Tx) {
    let Some(main) = app.main() else {
        return;
    };
    let pane = main.pane();
    let thread = main.thread_id().map(str::to_owned);
    let lines = { thread.as_deref() }.and_then(|id| state(app, pane, id).selected_text());
    if let (Some(lines), Some(main)) = (lines, app.main_mut()) {
        let copy = ("Copy".to_owned(), Act::Copy(lines));
        main.open_small_menu("the selected lines".to_owned(), vec![copy], at);
    }
}

/// A file's header on the ground of the diff. It stays at the top while the file's lines scroll
/// under it, and none of them shows through, hovered or not.
pub(crate) fn on_ground(look: &Look, header: El) -> El {
    col()
        .w_full()
        .h_full()
        .fill(look.kit.c.bg_base)
        .child(header)
}

/// The line a file is listed with, which opens and closes it.
fn name(look: &Look, index: usize, file: &File, opens: bool) -> El {
    let entry = &file.entry;
    let (which, ink) = status(look, entry);
    let open = if file.open { "Collapse" } else { "Expand" };
    let chevron = if file.open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let counts = (entry.additions > 0 || entry.deletions > 0).then(|| {
        let count = |words: String, ink| {
            text(words)
                .font(TINY)
                .color(ink)
                .font_features([(*b"tnum", 1)])
        };
        row()
            .gap(6.0)
            .child(count(format!("+{}", grouped(entry.additions)), look.added))
            .child(count(
                format!("-{}", grouped(entry.deletions)),
                look.removed,
            ))
    });
    // The name opens the file: in a tab, or in the editor for a repository elsewhere.
    let shown = text(entry.path.clone())
        .font(SMALL)
        .color(look.text)
        .truncate_head()
        .min_w(0.0);
    let shown = if opens {
        let path = entry.path.clone();
        row()
            .key(format!("file-open:{index}"))
            .role("link")
            .focusable(true)
            .label(format!("Open {}", entry.path))
            .min_w(0.0)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_changed_page(&path);
                }
            })
            .child(shown)
    } else {
        shown
    };
    let path = entry.path.clone();
    let copy = el()
        .key(format!("file-copy:{index}"))
        .role("button")
        .focusable(true)
        .label("Copy file path")
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(path.clone()))
        .child(icon(&icons::COPY, 12.0).color(look.muted));
    row()
        .key(format!("file:{index}"))
        .role("button")
        .focusable(true)
        .label(format!("{open} {}", entry.path))
        .expanded(file.open)
        .w_full()
        .h_full()
        .px(12.0)
        .gap(8.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_file(index);
            }
        })
        .child(icon(chevron, 13.0).color(ink))
        .child(icon(which, 14.0).color(ink))
        .child(shown)
        .child(copy)
        .children(file.cut.then(|| {
            el().key("cut")
                .role("img")
                .label("Partial diff preview")
                .child(icon(&icons::INFO, 12.0).color(look.muted))
        }))
        .child(el().grow(1.0))
        .children(counts)
}

pub(crate) fn status(look: &Look, entry: &Changed) -> (&'static Icon, rune::Color) {
    match entry.change_type.as_deref() {
        Some("new") => (&icons::FILE_ADDED, look.added),
        Some("deleted") => (&icons::FILE_REMOVED, look.removed),
        _ => (&icons::FILE_CHANGED, look.working),
    }
}

/// What stands under a file's name when it has no lines to show.
fn note(look: &Look, file: Option<&File>) -> El {
    let words = match file {
        Some(File {
            failed: Some(reason),
            ..
        }) => reason.clone(),
        Some(file) => match file.drawn_patch() {
            None => "Loading diff...".to_owned(),
            Some(patch) if patch.binary => "Binary file".to_owned(),
            Some(_) => "No lines changed".to_owned(),
        },
        None => String::new(),
    };
    col()
        .w_full()
        .px(12.0)
        .py(8.0)
        .child(text(words).font(TINY).color(look.muted).wrap())
}

/// One choice of a list over the tab.
fn choice(
    key: String,
    words: String,
    on: bool,
    look: &Look,
    then: impl Fn(&mut Main) + 'static,
) -> El {
    row()
        .key(key)
        .role("menuitemradio")
        .focusable(true)
        .label(words.clone())
        .checked(on)
        .h(28.0)
        .px(8.0)
        .gap(12.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                then(main);
            }
        })
        .child(text(words).font(TINY_MEDIUM).color(look.text).grow(1.0))
        .child(
            el().w(14.0)
                .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text))),
        )
}

fn rule(look: &Look) -> El {
    el().h(1.0).mx(4.0).my(4.0).fill(look.line)
}

/// A line that leads to another list, or back from it.
fn way(look: &Look, key: &str, words: &str, back: bool, to: Menu) -> El {
    let line = row()
        .key(key.to_owned())
        .role("menuitem")
        .focusable(true)
        .label(if back { "Back" } else { words }.to_owned())
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| open_list(app, tx, to));
    let words = text(words.to_owned())
        .font(TINY_MEDIUM)
        .color(look.text)
        .grow(1.0);
    if back {
        line.child(icon(&icons::CHEVRON_LEFT, 12.0).color(look.muted))
            .child(words)
    } else {
        line.child(words)
            .child(icon(&icons::CHEVRON, 12.0).color(look.muted))
    }
}

fn scopes(look: &Look, main: &Main) -> Vec<El> {
    let at = main.diff_scope();
    let turns = main.diff_turns();
    let latest = turns.first().map(|turn| turn.ordinal);
    let is_latest = matches!(at, Scope::Turn(chosen) if chosen.is_none() || chosen == latest);
    let pick = |key: &str, words: &str, on, scope| {
        choice(key.to_owned(), words.to_owned(), on, look, move |main| {
            main.choose_scope(scope);
        })
    };
    let mut rows = vec![
        pick(
            "scope:uncommitted",
            "Working tree",
            at == Scope::Uncommitted,
            Scope::Uncommitted,
        ),
        pick(
            "scope:branch",
            "Branch changes",
            at == Scope::Branch,
            Scope::Branch,
        ),
    ];
    if !turns.is_empty() {
        rows.push(pick(
            "scope:latest",
            "Latest turn",
            is_latest,
            Scope::Turn(None),
        ));
    }
    rows.push(rule(look));
    if !turns.is_empty() {
        rows.push(way(look, "scope:turns", "Turn", false, Menu::Turns));
    }
    rows.push(way(look, "scope:commits", "Commits", false, Menu::Commits));
    rows
}

fn turns(look: &Look, main: &Main, now: time::Millis) -> Vec<El> {
    let at = main.diff_scope();
    let turns = main.diff_turns();
    let latest = turns.first().map(|turn| turn.ordinal);
    let mut rows = vec![
        way(look, "turns:back", "Turn", true, Menu::Scope),
        rule(look),
    ];
    rows.extend(turns.iter().map(|turn| {
        let ordinal = turn.ordinal;
        let scope = Scope::Turn(Some(ordinal));
        let on = at == scope || at == Scope::Turn(None) && latest == Some(ordinal);
        let words = format!("Turn {ordinal}");
        let when = turn.completed.map(|at| time::clock(at, now));
        row()
            .key(format!("scope:turn:{ordinal}"))
            .role("menuitemradio")
            .focusable(true)
            .label(words.clone())
            .checked(on)
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.choose_scope(scope);
                }
            })
            .child(text(words).font(TINY_MEDIUM).color(look.text))
            .child(el().grow(1.0))
            .children(when.map(|when| text(when).font(TINY).color(look.muted)))
            .child(
                el().w(14.0)
                    .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text))),
            )
    }));
    rows
}

fn commit_rows(look: &Look, main: &Main, now: time::Millis) -> Vec<El> {
    let mut rows = vec![
        way(look, "commits:back", "Commits", true, Menu::Scope),
        rule(look),
    ];
    let said = |words: String| {
        col()
            .key("commits-said")
            .px(8.0)
            .py(6.0)
            .child(text(words).font(TINY).color(look.muted).wrap())
    };
    let list = match main.diff_commits() {
        None => {
            rows.push(said("Loading commits...".to_owned()));
            return rows;
        }
        Some(Err(reason)) => {
            rows.push(said(reason.to_owned()));
            return rows;
        }
        Some(Ok(list)) => list,
    };
    let shown = main.diff_commit();
    rows.extend(list.commits.iter().map(|commit| {
        let on = shown == Some(commit.sha.as_str());
        let sha = commit.sha.clone();
        let when = commit.committed.map(|at| commits::ago(at, now));
        let line = row()
            .key(format!("commit:{}", commit.sha))
            .role("menuitemradio")
            .focusable(true)
            .label(commit.subject.clone())
            .checked(on)
            .h(28.0)
            .px(8.0)
            .gap(12.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.choose_commit(&sha);
                }
            })
            .child(
                text(commit.subject.clone())
                    .font(TINY_MEDIUM)
                    .color(look.text)
                    .truncate()
                    .min_w(0.0)
                    .grow(1.0),
            )
            .children(when.map(|when| text(when).font(TINY).color(look.muted)))
            .child(
                text(commits::short(&commit.sha).to_owned())
                    .font(TINY.mono())
                    .color(look.muted),
            );
        let line = if on { line.fill(look.hover) } else { line };
        let Some(address) = main.commit_address(&commit.sha) else {
            return line;
        };
        let link = host_link(
            look,
            format!("commit-link:{}", commit.sha),
            &commit.sha,
            address,
        )
        .role("menuitem")
        .size(24.0, 24.0)
        .justify_center()
        .child(icon(&icons::EXTERNAL, 12.0).color(look.muted));
        row()
            .gap(2.0)
            .items_center()
            .child(line.grow(1.0).min_w(0.0))
            .child(link)
    }));
    if list.commits.is_empty() {
        rows.push(said("No commits on this branch.".to_owned()));
    } else if list.truncated {
        let count = list.commits.len();
        rows.push(said(format!("Showing latest {count} commits")));
    }
    rows
}

/// The list that is open over the tab, and what closes it on a press beside it.
pub fn menu(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let Some(menu) = main.diff().menu else {
        return Vec::new();
    };
    let look = app.look(dark);
    let (anchor, label, rows) = match menu {
        Menu::Scope => ("diff-scope", "Diff scope", scopes(look, main)),
        Menu::Turns => ("diff-scope", "Turns", turns(look, main, app.now)),
        Menu::Commits => ("diff-scope", "Commits", commit_rows(look, main, app.now)),
        Menu::Repository => ("diff-repository", "Repository", repositories(look, main)),
        Menu::Sections => ("diff-section", "Repository", sections(look, main)),
        Menu::Base => (
            "diff-base",
            "Comparison target",
            diff_base::rows(look, main),
        ),
    };
    let anchor = place(main, anchor);
    let back = main.diff().by_keys.then(|| anchor.clone());
    let scrim = crate::floats::scrim("diff-scrim", anchor.clone(), |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.diff_mut().menu = None;
        }
    });
    let list = col()
        .key("diff-menu")
        // It reaches over the thread beside the tab.
        .surface("menu")
        .label(label)
        // Arrows, Home and End go from row to row; Return presses one.
        .focus_group()
        .anchored(anchor, rune::Side::Bottom, rune::Align::Start, 4.0)
        .w(match menu {
            Menu::Commits => 384.0,
            Menu::Base => 290.0,
            Menu::Repository | Menu::Sections => 288.0,
            Menu::Scope | Menu::Turns => 230.0,
        })
        .max_h(360.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(4.0)
        .py(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .closes(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.diff_mut().menu = None;
            }
        })
        .children(rows);
    let list = match back {
        Some(button) => list.focus_return(button),
        None => list,
    };
    vec![scrim, list]
}
