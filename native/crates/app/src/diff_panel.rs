//! The Diff tab: which changes, the files they are in, and their patches.

use std::ops::Range;
use std::rc::Rc;

use rune::{Anim, El, Icon, PointerPress, Transition, Tx, col, el, icon, row, text};
use rune_kit::diff::{DiffState, DiffView};
use talia_native_client::changes::{Changed, Turn, commits};
use talia_native_client::time;
use talia_native_parts::button::{Button, IconButton, Square, Variant};
use talia_native_parts::choices::{Choice, Segmented};
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::At;
use talia_native_parts::values::{USUAL, even};

use crate::app::changes::{File, Menu, Phase, Scope};
use crate::app::notices::Notice;
use crate::app::small_menu::Act;
use crate::app::{App, Main, PaneId};
use crate::broadcast_view;
use crate::diff_base;
use crate::diff_comments;
use crate::diff_stat::grouped;
use crate::diff_tree;
use crate::icons;
use crate::left::{Left as _, Opener, and_back};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::opened::menu_opened;
use crate::pane_view;

const ROW: f32 = 32.0;
/// The header: what is beside its ends, between its two halves and between two names, and between
/// two buttons; and how wide a button is.
const SIDE: f32 = 12.0;
const APART: f32 = 8.0;
const CLOSE: f32 = 4.0;
const BUTTON: f32 = 28.0;
/// The two signs of "Diff layout" in their track.
const LAYOUT: f32 = 70.0;
/// What a button with a name has beside the name: its edges, and the arrow with its gap.
const NAMED: f32 = 34.0;
/// So much of every name is seen before a button has room: "vs origin/main" and a little more.
const READS: f32 = 104.0;
/// The least of a name that gives way, with its button; and of the base, where nothing else is left.
const LEAST: f32 = 56.0;
const LEAST_BASE: f32 = 36.0;

/// How much of changes that others will take the place of is covered with their ground, and after how
/// many seconds: most answers are there before, and would only make them flicker.
const COVERED: f32 = 0.5;
// The same as `MOMENT` in `talia_native_parts::wait`, and to be that one once both are in `main`.
const MOMENT: f32 = 0.15;

/// The lists over the tab, of which one is open, and the most one takes of the window.
const LIST: &str = "diff-menu";
const HIGH: f32 = 360.0;
/// The buttons that open them.
const SCOPE: &str = "diff-scope";
const REPOSITORY: &str = "diff-repository";
const SECTION: &str = "diff-section";
const OPTIONS: &str = "diff-options";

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

/// The most the words of the scope take.
const SCOPE_WORDS: f32 = 220.0;

fn base_words(base: &str) -> String {
    format!("vs {base}")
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
    IconButton::new(which, label)
        .icon_size(14.0)
        .help(label)
        .build(look.paint())
        .key(key)
}

/// The same for a switch.
fn switch(look: &Look, key: &'static str, label: &str, which: &'static Icon, on: bool) -> El {
    IconButton::new(which, label)
        .icon_size(14.0)
        .help(label)
        .on(on)
        .build(look.paint())
        .key(key)
        .checked(on)
}

/// The two views of "Diff layout": key, name, sign, and whether it is the split one.
const LAYOUTS: [(&str, &str, &Icon, bool); 2] = [
    ("diff-stacked", "Stacked diff view", &icons::ROWS, false),
    (
        "diff-side-by-side",
        "Split diff view",
        &icons::COLUMNS,
        true,
    ),
];

fn set_split(main: &mut Main, to: bool) {
    if main.changes.split != to {
        main.toggle_split();
    }
}

/// "Diff layout": the two views side by side, as one switch.
fn layout(look: &Look, split: bool) -> El {
    Segmented::new("diff-layout", "Diff layout")
        .choices(LAYOUTS.map(|(key, words, sign, to)| {
            let one = Choice::new(key, words, split == to).sign(sign);
            one.on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    set_split(main, to);
                }
            })
        }))
        .build(look.paint())
}

/// The lines all the files gained and lost.
fn counts(look: &Look, added: u64, removed: u64) -> El {
    let count = |words: String, ink| {
        text(words)
            .font(TINY)
            .color(ink)
            .font_features([(*b"tnum", 1)])
    };
    let [gained, lost] = count_words(added, removed);
    row()
        .key("diff-counts")
        .gap(CLOSE)
        .mr(CLOSE)
        .label(format!("{added} additions, {removed} deletions"))
        .child(count(gained, look.added))
        .child(count(lost, look.removed))
}

/// What gives way in the header so that its names can be read, the first of these first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Room {
    /// There is room for everything.
    All,
    /// The lines gained and lost are left out.
    Uncounted,
    /// The switches and "Diff layout" are in one menu.
    Folded,
    /// "Refresh diff" and "Collapse all files" are in it too.
    Bare,
}

impl Room {
    fn has_menu(self) -> bool {
        matches!(self, Self::Folded | Self::Bare)
    }
}

/// How the room of the header is given out.
struct Head {
    room: Room,
    /// The least the button of the scope keeps, and that of the base.
    scope: f32,
    base: f32,
}

fn wide_of(words: &str, font: rune::tok::TextStyle) -> f32 {
    rune::text::measure(words, &[], font, None).0.ceil()
}

/// The words of the lines gained and lost.
fn count_words(added: u64, removed: u64) -> [String; 2] {
    [
        format!("+{}", grouped(added)),
        format!("-{}", grouped(removed)),
    ]
}

fn counted(main: &Main) -> (u64, u64) {
    let files = main.diff_files();
    files.iter().fold((0, 0), |(added, removed), file| {
        (added + file.entry.additions, removed + file.entry.deletions)
    })
}

/// What fits in the header of a pane `wide` points across. The web app hides the counts and the
/// layout only under 30rem and only beside two pickers; its base is cut to an arrow long before.
fn head(main: &Main, wide: f32) -> Head {
    let room = wide - 2.0 * SIDE - APART;
    let files = !main.diff_files().is_empty();
    let row_of = |buttons: u8| f32::from(buttons) * (BUTTON + CLOSE);
    // "Refresh diff", and of files that all of them fold and their tree.
    let stays = row_of(u8::from(main.can_refresh_diff()) + if files { 2 } else { 0 });
    let folded = stays + row_of(1) - CLOSE;
    let bare = row_of(1 + u8::from(files)) - CLOSE;
    let switches = 2 + u8::from(main.diff_tests() > 0);
    let uncounted = stays + row_of(switches) + LAYOUT;
    let counts = if files {
        let (added, removed) = counted(main);
        let words = count_words(added, removed).map(|words| wide_of(&words, TINY));
        words[0] + words[1] + 3.0 * CLOSE
    } else {
        0.0
    };

    let scope = wide_of(&scope_words(main, &main.diff_turns()), SMALL_MEDIUM).min(SCOPE_WORDS);
    let base = main.diff_base().map(|base| {
        let words = wide_of(&base_words(base), SMALL);
        words.min(READS) + NAMED
    });
    // What stands between the scope and the base: as it is read, and at the least.
    let (mut read, mut least) = (0.0, 0.0);
    for (_, words, _) in crumb_words(main) {
        read += APART + wide_of(&words, SMALL).min(READS) + NAMED;
        least += APART + LEAST;
    }
    if let Some(sha) = main.diff_commit() {
        // The hash does not give way: its words, and the arrow where it leads to the forge.
        let hash = wide_of(commits::short(sha), TINY.mono()) + 19.0;
        read += APART + hash;
        least += APART + hash;
    }
    let names = scope.min(READS) + NAMED + read + base.map_or(0.0, |base| APART + base);
    let for_tools = room - names;
    let (shown, tools) = if for_tools >= uncounted + counts {
        (Room::All, uncounted + counts)
    } else if for_tools >= uncounted {
        (Room::Uncounted, uncounted)
    } else if for_tools >= folded {
        (Room::Folded, folded)
    } else {
        (Room::Bare, bare)
    };

    // The base keeps what is read of it as long as the others have their least.
    let left = room - tools - least;
    let base = base.map(|base| base.min((left - LEAST - APART).max(LEAST_BASE)));
    let taken = base.map_or(0.0, |base| APART + base);
    // Beside a commit or a repository the words of the scope give way too, as in the web app.
    let gives = main.diff_commit().is_some() || !main.diff_sections().is_empty();
    let scope = if gives {
        LEAST
    } else {
        (scope + NAMED).min((left - taken).max(LEAST))
    };
    Head {
        room: shown,
        scope,
        base: base.unwrap_or(LEAST_BASE),
    }
}

/// What a press does to all the files at once.
fn all_files(main: &Main) -> (&'static str, &'static Icon) {
    if main.diff_files().iter().any(|file| file.open) {
        ("Collapse all files", &icons::CHEVRONS_IN)
    } else {
        ("Expand all files", &icons::CHEVRONS_OUT)
    }
}

/// What can be done with the diff, at the right of the header (`DiffPanel.tsx`).
fn tools(look: &Look, main: &Main, room: Room) -> Vec<El> {
    let state = &main.changes;
    let files = main.diff_files();
    let mut tools = Vec::new();
    if room == Room::All && !files.is_empty() {
        let (added, removed) = counted(main);
        tools.push(counts(look, added, removed));
    }
    if room != Room::Bare && main.can_refresh_diff() {
        let refresh = sign(look, "diff-refresh", "Refresh diff", &icons::SYNC);
        tools.push(press(refresh, Main::refresh_diff));
    }
    if room != Room::Bare && !files.is_empty() {
        let (words, which) = all_files(main);
        let all = sign(look, "diff-all", words, which);
        tools.push(press(all, Main::toggle_all_files));
    }
    if room.has_menu() {
        tools.push(options_button(look, main));
    } else {
        tools.extend(switches(look, main));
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

/// A press on a button of the header.
fn press(button: El, act: fn(&mut Main)) -> El {
    button.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            act(main);
        }
    })
}

/// How the lines are shown, each with a button of its own.
fn switches(look: &Look, main: &Main) -> Vec<El> {
    let state = &main.changes;
    let mut tools = vec![layout(look, state.split)];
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
    tools
}

/// The same in one menu, where the header has no room for them.
fn options_button(look: &Look, main: &Main) -> El {
    let open = main.diff().menu == Some(Menu::Options);
    let button = IconButton::new(&icons::SLIDERS, "Diff options")
        .icon_size(14.0)
        .help("Diff options")
        .on(open)
        .build(look.paint())
        .key(OPTIONS)
        .opens_menu(
            open,
            LIST,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    main.open_diff_menu(Menu::Options);
                }
            },
            |app| {
                if let Some(main) = app.main_mut() {
                    main.diff_mut().menu = None;
                }
            },
        );
    pane_view::opens(main, OPTIONS, button)
}

/// The rows of that menu, as in the web app's code of a pull request (`PullRequestCodeTab.tsx`).
/// Each has the key of the button it stands for.
fn options(look: &Look, main: &Main, room: Room) -> Vec<El> {
    let state = &main.changes;
    let line = |key: &str, row: Row, act: fn(&mut Main)| {
        choice(key.to_owned(), row, look, OPTIONS, move |main| {
            main.diff_mut().menu = None;
            act(main);
        })
    };
    let mut rows = Vec::new();
    if room == Room::Bare {
        if main.can_refresh_diff() {
            let row = Row::new("Refresh diff").icon(&icons::SYNC);
            rows.push(line("diff-refresh", row, Main::refresh_diff));
        }
        if !main.diff_files().is_empty() {
            let (words, which) = all_files(main);
            let row = Row::new(words).icon(which);
            rows.push(line("diff-all", row, Main::toggle_all_files));
        }
        if !rows.is_empty() {
            rows.push(menu::separator(look.paint()).key("diff-files-rule"));
        }
    }
    rows.extend([
        line(
            "diff-wrap",
            Row::check("Wrap lines", !state.unwrapped),
            Main::toggle_wrap,
        ),
        line(
            "diff-spaces",
            Row::check("Hide whitespace changes", !state.spaces),
            Main::toggle_spaces,
        ),
    ]);
    let tests = main.diff_tests();
    if tests > 0 {
        let words = format!("Hide test files ({tests})");
        let row = Row::check(words, main.hides_test_files());
        rows.push(line("diff-hide-tests", row, Main::toggle_hide_tests));
    }
    rows.push(menu::separator(look.paint()).key("diff-layout-rule"));
    rows.extend(LAYOUTS.map(|(key, words, sign, to)| {
        // Their signs in the bar, so that their words stand under those of the rows above.
        let row = Row::choice(words, state.split == to).icon(sign).ticked();
        choice(key.to_owned(), row, look, OPTIONS, move |main| {
            main.diff_mut().menu = None;
            set_split(main, to);
        })
    }));
    rows
}

fn header(look: &Look, main: &Main, wide: f32) -> El {
    let head = head(main, wide);
    let words = scope_words(main, &main.diff_turns());
    let scope = row()
        .key(SCOPE)
        .role("button")
        .focusable(true)
        .label(format!("Diff scope: {words}"))
        .opens_menu(
            main.scope_menu_is_open(),
            LIST,
            |app, _| {
                if let Some(main) = app.main_mut() {
                    // One of the lists behind it closes as well.
                    if main.scope_menu_is_open() {
                        main.diff_mut().menu = None;
                    } else {
                        main.open_diff_menu(Menu::Scope);
                    }
                }
            },
            |app| {
                if let Some(main) = app.main_mut() {
                    main.diff_mut().menu = None;
                }
            },
        )
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .min_w(0.0)
        .shrink()
        .child(
            text(words)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate()
                .max_w(SCOPE_WORDS)
                .min_w(0.0)
                .shrink(),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted));
    let base = main.diff_base().map(|base| {
        row()
            .key(diff_base::BUTTON)
            .focusable(true)
            .press_on_return()
            .on_key_preview(diff_base::opens)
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
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_diff_menu(Menu::Base);
                }
            })
            // As in the web app, so that a digit pressed here answers no question. After the press:
            // what takes one is a button by itself.
            .role("combobox")
            .child(
                text(base_words(base))
                    .font(SMALL)
                    .color(look.muted)
                    .truncate()
                    .max_w(190.0)
                    .min_w(0.0)
                    .shrink(),
            )
            .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted))
    });
    let scope = at(main, SCOPE, scope);
    // What gives way in a narrow panel; the buttons at the right keep their place.
    let said = row()
        .grow(1.0)
        .min_w(0.0)
        .shrink()
        .clip_x()
        .gap(APART)
        .items_center()
        .child(scope.min_w(head.scope).shrink())
        .children(repository_crumbs(look, main))
        .children(main.diff_commit().map(|sha| shown_commit(look, main, sha)))
        .children(base.map(|base| at(main, diff_base::BUTTON, base).min_w(head.base).shrink()));
    row()
        .h(40.0)
        .px(SIDE)
        .gap(APART)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(said)
        .child(
            row()
                .key("diff-tools")
                .gap(CLOSE)
                .items_center()
                .children(tools(look, main, head.room)),
        )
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
            let list = { app.main_mut() }.and_then(|main| main.diff_mut().menu.take());
            if list.is_some() {
                Opener::pane(SCOPE).after_choice(app, tx);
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
            .opens_menu(
                main.diff().menu == Some(menu),
                LIST,
                move |app, _| {
                    if let Some(main) = app.main_mut() {
                        main.open_diff_menu(menu);
                    }
                },
                |app| {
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
        at(main, key, button).min_w(LEAST).shrink()
    };
    let all = crumb_words(main).into_iter();
    all.map(|(key, words, menu)| crumb(key, words, menu))
        .collect()
}

/// The names of those, each with its button and its list.
fn crumb_words(main: &Main) -> Vec<(&'static str, String, Menu)> {
    let mut crumbs = Vec::new();
    let git = !matches!(main.diff_scope(), Scope::Turn(_) | Scope::Call);
    if git && !main.diff_repositories().is_empty() {
        let words = main.diff_repository().map(|one| one.name);
        let words = words.unwrap_or_else(|| main.diff_folder_name());
        crumbs.push((REPOSITORY, words, Menu::Repository));
    }
    if !main.diff_sections().is_empty() {
        let words = main.diff_section().map(|one| one.name.clone());
        let words = words.unwrap_or_else(|| ALL_REPOSITORIES.to_owned());
        crumbs.push((SECTION, words, Menu::Sections));
    }
    crumbs
}

const ALL_REPOSITORIES: &str = "All repositories";

/// The repositories the Git scopes can read; the thread's folder first, where it is one.
fn repositories(look: &Look, main: &Main) -> Vec<El> {
    let at = main.diff_repository().map(|one| one.path);
    let folder = (!main.has_no_repository()).then(|| {
        let words = main.diff_folder_name();
        let row = Row::choice(words, at.is_none());
        choice(
            "repository:folder".to_owned(),
            row,
            look,
            REPOSITORY,
            |main| main.choose_repository(None),
        )
    });
    let others = main.diff_repositories().into_iter().enumerate();
    let others = others.map(|(index, one)| {
        let on = at.as_deref() == Some(one.path.as_str());
        let path = one.path;
        choice(
            format!("repository:{index}"),
            Row::choice(one.name, on),
            look,
            REPOSITORY,
            move |main| main.choose_repository(Some(path.clone())),
        )
    });
    folder.into_iter().chain(others).collect()
}

/// The repositories the shown turn changed.
fn sections(look: &Look, main: &Main) -> Vec<El> {
    let at = main.diff_section().map(|one| one.key.clone());
    let all = choice(
        "section:all".to_owned(),
        Row::choice(ALL_REPOSITORIES, at.is_none()),
        look,
        SECTION,
        |main| main.choose_section(None),
    );
    let each = main.diff_sections().iter().enumerate();
    let each = each.map(|(index, one)| {
        let on = at.as_deref() == Some(one.key.as_str());
        let key = one.key.clone();
        // Where it lies is said when its name does not say it.
        let inside = &one.relative_path;
        let row = Row::choice(&one.name, on);
        let row = if inside.is_empty() || *inside == one.name {
            row
        } else {
            row.second(inside)
        };
        choice(
            format!("section:{index}"),
            row,
            look,
            SECTION,
            move |main| main.choose_section(Some(key.clone())),
        )
        .label(one.name.clone())
    });
    std::iter::once(all).chain(each).collect()
}

/// Where a list of the Diff tab opens. Another pane may show a diff too.
fn at(main: &Main, name: &str, button: El) -> El {
    let place = row().key(pane_view::way_back(main, name));
    place.min_w(0.0).child(button)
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
            let again = Button::new("Try again")
                .variant(Variant::Outline)
                .build(look.paint())
                .key("diff-again")
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.refresh_diff();
                    }
                });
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
            let show = Button::new("Show test files")
                .variant(Variant::Outline)
                .build(look.paint())
                .key("diff-show-tests")
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.toggle_hide_tests();
                    }
                });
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
        .child(list)
        .children(main.diff().from_start.then(|| {
            let starts = el().key("starts").absolute(0.0, 0.0).a11y_hidden();
            starts.on_mount(move |app: &mut App, tx: &mut Tx| {
                pane_view::act_in(app, pane, |app| {
                    if let Some(main) = app.main_mut() {
                        main.start_diff(tx);
                    }
                });
            })
        }))
        // Still against the base before the one that was chosen.
        .children(main.diff_goes_elsewhere().then(|| dimmed(look)));
    let tree = main
        .changes
        .tree
        .then(|| diff_tree::view(app, main, dark, wide));
    let body = diff_tree::beside("diff-body", diff, tree, wide);
    col().grow(1.0).min_h(0.0).children(cut).child(body)
}

/// Lies over changes that are still read, scrolled and pressed under it.
fn dimmed(look: &Look) -> El {
    el().key("diff-dimmed")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(look.kit.c.bg_base.alpha(COVERED))
        .inert()
        .a11y_hidden()
        .transition(Transition::asymmetric(
            Transition::opacity(),
            Transition::none(),
        ))
        .transition_motion(even(USUAL), Anim::INSTANT)
        .enter_delay(MOMENT)
        .animated_changes()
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
    let copy = IconButton::new(&icons::COPY, "Copy file path")
        .size(Square::Micro)
        .icon_size(12.0)
        .build(look.paint())
        .key(format!("file-copy:{index}"))
        .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(path.clone()));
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

/// One choice of a list over the tab, which opened from `button`.
fn choice(
    key: String,
    row: Row,
    look: &Look,
    button: &'static str,
    then: impl Fn(&mut Main) + 'static,
) -> El {
    row.build(look.paint())
        .key(key)
        .on_press(and_back(Opener::pane(button), move |app| {
            if let Some(main) = app.main_mut() {
                then(main);
            }
        }))
}

/// A line that leads to another list, or back from it.
fn way(look: &Look, key: &str, words: &str, back: bool, to: Menu) -> El {
    let line = Row::new(words);
    let (line, said) = if back {
        (line.icon(&icons::CHEVRON_LEFT), "Back")
    } else {
        (line.leads(), words)
    };
    line.build(look.paint())
        .key(key.to_owned())
        .label(said.to_owned())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_diff_menu(to);
            }
            // The other list has the keyboard, if that chose.
            if tx.by_keys() {
                menu_opened(tx, LIST, false);
            }
        })
}

fn scopes(look: &Look, main: &Main) -> Vec<El> {
    let at = main.diff_scope();
    let turns = main.diff_turns();
    let latest = turns.first().map(|turn| turn.ordinal);
    let is_latest = matches!(at, Scope::Turn(chosen) if chosen.is_none() || chosen == latest);
    let pick = |key: &str, words: &str, on, scope| {
        let row = Row::choice(words, on);
        choice(key.to_owned(), row, look, SCOPE, move |main| {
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
    rows.push(menu::separator(look.paint()).key("scope-rule"));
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
        menu::separator(look.paint()).key("turns-rule"),
    ];
    rows.extend(turns.iter().map(|turn| {
        let ordinal = turn.ordinal;
        let scope = Scope::Turn(Some(ordinal));
        let on = at == scope || at == Scope::Turn(None) && latest == Some(ordinal);
        let words = format!("Turn {ordinal}");
        let row = Row::choice(&words, on);
        let row = match turn.completed {
            Some(at) => row.detail(time::clock(at, now)),
            None => row,
        };
        let key = format!("scope:turn:{ordinal}");
        choice(key, row, look, SCOPE, move |main| main.choose_scope(scope)).label(words)
    }));
    rows
}

fn commit_rows(look: &Look, main: &Main, now: time::Millis) -> Vec<El> {
    let mut rows = vec![
        way(look, "commits:back", "Commits", true, Menu::Scope),
        menu::separator(look.paint()).key("commits-rule"),
    ];
    let said = |words: String| menu::note(look.paint(), words).key("commits-said");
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
        let line = Row::choice(&commit.subject, on);
        let line = match commit.committed {
            Some(at) => line.detail(commits::ago(at, now)),
            None => line,
        };
        let key = format!("commit:{}", commit.sha);
        let line = choice(key, line, look, SCOPE, move |main| main.choose_commit(&sha))
            .label(commit.subject.clone())
            .grow(1.0)
            .min_w(0.0);
        // As in the web app, the hash is what leads to the forge, where there is one.
        let hash = text(commits::short(&commit.sha).to_owned())
            .font(TINY.mono())
            .color(look.muted);
        let hash = match main.commit_address(&commit.sha) {
            Some(address) => {
                let key = format!("commit-link:{}", commit.sha);
                host_link(look, key, &commit.sha, address)
                    .role("menuitem")
                    .child(hash)
            }
            None => row().items_center().child(hash),
        };
        row()
            .key(format!("commit-line:{}", commit.sha))
            .items_center()
            .child(line)
            .child(hash.h(28.0).px(8.0))
    }));
    if list.commits.is_empty() {
        rows.push(said("No commits on this branch.".to_owned()));
    } else if list.truncated {
        let count = list.commits.len();
        rows.push(said(format!("Showing latest {count} commits")));
    }
    rows
}

/// The list that is open over the tab, in a pane `wide` points across, and what closes it on a
/// press beside it.
pub fn menu(app: &App, main: &Main, dark: bool, wide: f32) -> Vec<El> {
    let Some(menu) = main.diff().menu else {
        return Vec::new();
    };
    let look = app.look(dark);
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.diff_mut().menu = None;
        }
    };
    let (button, label, wide, rows) = match menu {
        Menu::Scope => (SCOPE, "Diff scope", 230.0, scopes(look, main)),
        Menu::Turns => (SCOPE, "Turns", 230.0, turns(look, main, app.now)),
        Menu::Commits => (SCOPE, "Commits", 384.0, commit_rows(look, main, app.now)),
        Menu::Repository => (REPOSITORY, "Repository", 288.0, repositories(look, main)),
        Menu::Sections => (SECTION, "Repository", 288.0, sections(look, main)),
        Menu::Options => {
            let room = head(main, wide).room;
            if !room.has_menu() {
                // The pane became wider: each of its rows is a button again.
                return Vec::new();
            }
            (OPTIONS, "Diff options", 230.0, options(look, main, room))
        }
        Menu::Base => return diff_base::list(look, main),
    };
    let scrim = crate::floats::scrim("diff-scrim", pane_view::way_back(main, button), close);
    let at = At {
        anchor: pane_view::way_back(main, button).into(),
        side: rune::Side::Bottom,
        align: if menu == Menu::Options {
            rune::Align::End
        } else {
            rune::Align::Start
        },
    };
    let list = menu::menu::<App>(look.paint(), at, HIGH, rows)
        .key(LIST)
        .label(label)
        .w(wide)
        .closes_to(close, Opener::pane(button));
    vec![scrim, list]
}
