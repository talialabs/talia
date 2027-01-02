//! The tabs of a pull request's page, and its Code tab: the files with their diff.

use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::diff::{DiffState, DiffView};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_code::{self as code, Commit};
use talia_native_client::pull_review::term;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::checkbox::Checkbox;
use talia_native_parts::link::{Link, Tone};
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::At;

use crate::app::commits::pulls::Page;
use crate::app::pull_code::{COMMITS, Code, File, Tab, Withheld};
use crate::app::{App, Main, PaneId};
use crate::broadcast_view;
use crate::diff_stat;
use crate::diff_tree::{self, Of};
use crate::icons;
use crate::late::{self, Lost, What};
use crate::left::{Left as _, Opener, and_back};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pane_view;

const ROW: f32 = 32.0;
const NAMES_ONLY: f32 = 512.0;
/// The buttons of the two menus.
const SCOPE: &str = "pull-code-scope";
const MORE: &str = "pull-code-more";

const TREE: Of = Of {
    changes: |main| {
        let files = main.pull_code().map_or(&[][..], Code::files);
        files.iter().map(|file| Some(file.change)).collect()
    },
    lines: Main::pull_tree,
    picked: Main::pull_picked,
    some_closed: Main::some_pull_folder_closed,
    toggle_all: Main::toggle_all_pull_folders,
    toggle_folder: Main::toggle_pull_folder,
    pick: Main::pick_pull_file,
    chosen_width: |main| main.pull_code.tree_width,
    set_width: |main, wide| main.pull_code.tree_width = Some(wide),
};

/// The diff of the pull request `key` that a pane shows.
fn state<'a>(app: &'a App, pane: PaneId, key: &str) -> &'a DiffState {
    let code = { app.main_with(pane) }.and_then(|main| main.pull_code.code.get(key));
    code.map_or(&app.no_diff, |code| &code.diff)
}

fn state_mut<'a>(app: &'a mut App, pane: PaneId, key: &str) -> &'a mut DiffState {
    app.diff_of(pane, |main| {
        Some(&mut main.pull_code.code.get_mut(key)?.diff)
    })
}

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

fn detail(main: &Main) -> Option<&Detail> {
    main.pull_page()?.detail.as_ref()
}

/// The page of a pull request, `wide` points across: its tabs and the one that is shown.
pub fn page(app: &App, main: &Main, dark: bool, wide: f32) -> El {
    let look = app.look(dark);
    let Some(detail) = detail(main).filter(|detail| !detail.url.is_empty()) else {
        return crate::git_actions::pull::view(app, look, main);
    };
    // A server that has guides switched off has no tab to show one.
    let guides = main.pull_guides();
    let artifacts = main.pull_artifacts_address().is_some();
    let tab = match main.pull_tab() {
        Tab::Guide if !guides => Tab::Summary,
        Tab::Artifacts if !artifacts => Tab::Summary,
        tab => tab,
    };
    let body = match tab {
        Tab::Summary => crate::git_actions::pull::view(app, look, main),
        Tab::Guide => crate::pull_guide_view::tab(app, main, dark, wide, detail),
        Tab::Timeline => crate::pull_timeline_view::tab(app, main, dark, detail),
        Tab::Code => code_tab(app, main, dark, wide, detail),
        Tab::Artifacts => crate::pull_artifacts_view::tab(app, main, dark, detail),
    };
    col()
        .key("pull-tabbed")
        .grow(1.0)
        .min_h(0.0)
        .children(crate::pull_head_view::head(app, look, main, tab))
        .children(crate::git_actions::pull::pushed(look, main))
        .child(tabs(
            look,
            tab,
            (guides, detail.capabilities.diff, artifacts),
        ))
        .child(body)
}

fn tabs(look: &Look, chosen: Tab, (guides, diff, artifacts): (bool, bool, bool)) -> El {
    let one = |key: &'static str, words: &str, tab: Tab| {
        let on = tab == chosen;
        let line = row()
            .key(key)
            .role("tab")
            .a11y_selected(on)
            .focusable(true)
            .label(words.to_owned())
            .h(28.0)
            .px(10.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| act(app, |main| main.choose_pull_tab(tab)))
            .child(text(words.to_owned()).font(TINY_MEDIUM).color(if on {
                look.title
            } else {
                look.muted
            }));
        if on { line.fill(look.hover) } else { line }
    };
    row()
        .key("pull-tabs")
        .role("tablist")
        .h(38.0)
        .px(12.0)
        .gap(4.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(one("pull-tab-summary", "Summary", Tab::Summary))
        .children(guides.then(|| one("pull-tab-guide", "Guide", Tab::Guide)))
        .child(one("pull-tab-timeline", "Timeline", Tab::Timeline))
        .children(diff.then(|| one("pull-tab-code", "Code", Tab::Code)))
        .children(artifacts.then(|| one("pull-tab-artifacts", "Artifacts", Tab::Artifacts)))
}

/// A button that reads something again, or more of it.
fn plain(look: &Look, key: &str, words: &str, run: impl Fn(&mut Main) + 'static) -> El {
    Button::new(words)
        .size(Size::Xs)
        .variant(Variant::Outline)
        .build(look.paint())
        .key(key.to_owned())
        .on_press(move |app: &mut App| act(app, &run))
}

/// Words that are pressed.
fn link(look: &Look, key: &str, words: String, run: impl Fn(&mut Main) + 'static) -> El {
    Link::new(words)
        .tone(Tone::Muted)
        .font(TINY_MEDIUM)
        .build(look.paint())
        .key(key.to_owned())
        .on_press(move |app: &mut App| act(app, &run))
}

fn sign(look: &Look, key: &str, label: &str, which: &'static rune::Icon, on: bool) -> El {
    IconButton::new(which, label)
        .icon_size(14.0)
        .on(on)
        .build(look.paint())
        .key(key.to_owned())
}

/// A sign that says what it means when it is pressed (the web app says it on hover).
fn note_sign(look: &Look, key: &str, which: &'static rune::Icon, words: String) -> El {
    IconButton::new(which, words.clone())
        .size(Square::Micro)
        .icon_size(13.0)
        .icon_color(look.waiting)
        .build(look.paint())
        .key(key.to_owned())
        .on_press(move |app: &mut App| {
            let words = words.clone();
            act(app, |main| {
                main.notify(crate::app::notices::Notice::warning(words));
            });
        })
}

fn scope_words(commits: &[Commit], chosen: Option<&str>) -> String {
    { commits.iter() }
        .find(|commit| Some(commit.oid.as_str()) == chosen)
        .map_or_else(
            || "All commits".to_owned(),
            |commit| commit.message_headline.clone(),
        )
}

fn count(number: usize, word: &str) -> String {
    let ending = if number == 1 { "" } else { "s" };
    format!("{number} {word}{ending}")
}

/// The files in all, and how many of them are marked as viewed.
fn counts(look: &Look, main: &Main, detail: &Detail, tab: &Code) -> Vec<El> {
    let commits = main.pull_commits();
    let chosen = { commits.iter() }.find(|commit| Some(commit.oid.as_str()) == tab.commit());
    let reported = match chosen {
        Some(commit) => commit.changed_files,
        None => Some(detail.changed_files),
    };
    let reported = if main.hide_tests() {
        0
    } else {
        reported.unwrap_or(0) as usize
    };
    let loaded = tab.files().len();
    let total = reported.max(loaded);
    let more = if tab.next_cursor().is_some() && (reported == 0 || reported < total) {
        "+"
    } else {
        ""
    };
    let store = detail.capabilities.viewed_files.as_deref();
    let marks = store.is_some() && loaded > 0;
    let quiet = |key: &str, words: String| {
        col()
            .key(key.to_owned())
            .child(text(words).font(TINY).color(look.muted).truncate())
    };
    let mut shown = Vec::new();
    if !marks {
        let words = if more.is_empty() {
            count(total, "file")
        } else {
            format!("{total}+ files")
        };
        shown.push(quiet("pull-code-count", words));
    }
    if main.hide_tests() && tab.hidden_tests() > 0 {
        let words = format!("{} hidden", count(tab.hidden_tests(), "test file"));
        shown.push(link(
            look,
            "pull-code-hidden",
            words,
            Main::toggle_hide_tests,
        ));
    }
    if marks {
        let viewed = &tab.viewed;
        let of_all = store == Some("host")
            && tab.commit().is_none()
            && !main.hide_tests()
            && viewed.count() <= total;
        let here = { tab.files().iter() }
            .filter(|file| viewed.is_viewed(&file.path))
            .count();
        let seen = if of_all { viewed.count() } else { here };
        let short =
            !of_all && (tab.next_cursor().is_some() || loaded < total) && seen < viewed.count();
        let plus = if short { "+" } else { "" };
        let place = if store == Some("environment") {
            "viewed in talia"
        } else {
            "viewed"
        };
        shown.push(quiet(
            "pull-code-viewed",
            format!("{seen}{plus} / {total}{more} {place}"),
        ));
        if store == Some("environment") {
            shown.push(note_sign(
                look,
                "pull-code-kept-here",
                &icons::INFO,
                "This host keeps no shared record of which files you have read, so these ticks \
                 are kept by this environment. The host's own web page will not show them."
                    .to_owned(),
            ));
        }
        if let Some(error) = &tab.viewed_error {
            shown.push(note_sign(
                look,
                "pull-code-unread",
                &icons::WARNING,
                format!(
                    "The boxes below are whatever was last read, and empty if nothing has been \
                     read yet. {error}"
                ),
            ));
        }
        if viewed.truncated {
            shown.push(note_sign(
                look,
                "pull-code-partial",
                &icons::WARNING,
                "This change has more files than the host will report ticks for in one read, so \
                 the count is short and some boxes below start empty."
                    .to_owned(),
            ));
        }
    }
    if tab.truncated() {
        shown.push(note_sign(
            look,
            "pull-code-withheld",
            &icons::WARNING,
            "The host withheld part of this diff: a binary file, or a change too large to \
             inline."
                .to_owned(),
        ));
    }
    shown
}

fn toolbar(look: &Look, main: &Main, detail: &Detail, tab: &Code) -> El {
    let commits = main.pull_commits();
    let scope = (!commits.is_empty()).then(|| {
        let words = scope_words(&commits, tab.commit());
        let button = Button::new(words.clone())
            .size(Size::Xs)
            .variant(Variant::Secondary)
            .trailing(&icons::CHEVRON_DOWN)
            .on(main.pull_code.menu.is_some())
            .build(look.paint())
            .key(SCOPE)
            .label(format!("Diff scope: {words}"))
            .min_w(0.0)
            .max_w(256.0)
            .opens_menu(
                main.pull_code.menu.is_some(),
                "pull-code-menu",
                |app, _| {
                    act(app, |main| {
                        main.pull_code.more = false;
                        main.pull_code.menu = match main.pull_code.menu {
                            Some(_) => None,
                            None => Some(first_shown(main)),
                        };
                    });
                },
                |app| act(app, close_menus),
            );
        pane_view::opens(main, SCOPE, button)
    });
    let split = main.changes.split;
    let split_words = if split {
        "Stacked diff view"
    } else {
        "Split diff view"
    };
    let tree = (!tab.files().is_empty()).then(|| {
        let open = main.pull_code.tree;
        let words = if open {
            "Hide file tree"
        } else {
            "Show file tree"
        };
        sign(look, "pull-code-tree", words, &icons::FOLDER_TREE, open)
            .a11y_selected(open)
            .on_press(|app: &mut App| {
                act(app, |main| main.pull_code.tree = !main.pull_code.tree);
            })
    });
    row()
        .key("pull-code-bar")
        .h(36.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .children(scope)
        .children(counts(look, main, detail, tab))
        .child(el().grow(1.0))
        .children(tree)
        .child(
            sign(look, "pull-code-split", split_words, &icons::COLUMNS, split)
                .a11y_selected(split)
                .on_press(|app: &mut App| act(app, Main::toggle_split)),
        )
        .child(pane_view::opens(
            main,
            MORE,
            sign(
                look,
                MORE,
                "More diff actions",
                &icons::DOTS,
                main.pull_code.more,
            )
            .opens_menu(
                main.pull_code.more,
                "pull-code-menu",
                |app, _| {
                    act(app, |main| {
                        main.pull_code.menu = None;
                        main.pull_code.more = !main.pull_code.more;
                    });
                },
                |app| act(app, close_menus),
            ),
        ))
}

/// How many commits the list shows as it opens: the chosen one is among them.
fn first_shown(main: &Main) -> usize {
    let chosen = main.pull_code().and_then(Code::commit);
    let commits = main.pull_commits();
    let place = { commits.iter() }.position(|commit| Some(commit.oid.as_str()) == chosen);
    COMMITS.max(place.map_or(0, |at| at + 1))
}

fn scopes(look: &Look, main: &Main, tab: &Code, shown: usize) -> Vec<El> {
    let pick = |key: String, words: String, commit: Option<String>| {
        let on = tab.commit() == commit.as_deref();
        Row::choice(words, on)
            .build(look.paint())
            .key(key)
            .on_press(and_back(Opener::pane(SCOPE), move |app| {
                let commit = commit.clone();
                act(app, |main| main.choose_pull_commit(commit));
            }))
    };
    let commits = main.pull_commits();
    let mut rows = vec![pick(
        "pull-scope:all".to_owned(),
        "All commits".to_owned(),
        None,
    )];
    rows.extend(commits.iter().take(shown).map(|commit| {
        let short = commit.oid.get(..7).unwrap_or(&commit.oid);
        pick(
            format!("pull-scope:{}", commit.oid),
            format!("{} {short}", commit.message_headline),
            Some(commit.oid.clone()),
        )
    }));
    if commits.len() > shown {
        let left = commits.len() - shown;
        rows.push(
            Row::new(format!("Show more ({left} left)"))
                .build(look.paint())
                .key("pull-scope:more")
                .on_press(|app: &mut App| {
                    act(app, |main| {
                        main.pull_code.menu = main.pull_code.menu.map(|shown| shown + COMMITS);
                    });
                }),
        );
    }
    rows
}

fn more(look: &Look, main: &Main, tab: &Code) -> Vec<El> {
    let item = |key: &str, words: String, on: bool, run: fn(&mut Main)| {
        Row::check(words, on)
            .build(look.paint())
            .key(key.to_owned())
            .on_press(and_back(Opener::pane(MORE), move |app| act(app, run)))
    };
    let mut rows = vec![
        item(
            "pull-wrap",
            "Wrap lines".to_owned(),
            main.pull_code_wraps(),
            Main::toggle_pull_wrap,
        ),
        item(
            "pull-spaces",
            "Hide whitespace changes".to_owned(),
            !main.pull_code_shows_spaces(),
            Main::toggle_pull_spaces,
        ),
    ];
    let tests = tab.hidden_tests() + { tab.files().iter() }.filter(|file| file.test).count();
    if tests > 0 {
        rows.push(item(
            "pull-hide-tests",
            format!("Hide test files ({tests})"),
            main.hide_tests(),
            Main::toggle_hide_tests,
        ));
    }
    if !tab.files().is_empty() {
        let words = if tab.files().iter().all(|file| file.folded) {
            "Expand all files"
        } else {
            "Collapse all files"
        };
        rows.push(
            Row::new(words)
                .inset()
                .build(look.paint())
                .key("pull-fold-all")
                .on_press(and_back(Opener::pane(MORE), |app| {
                    act(app, Main::toggle_all_pull_files);
                })),
        );
    }
    rows
}

fn close_menus(main: &mut Main) {
    main.pull_code.menu = None;
    main.pull_code.more = false;
}

/// The list that is open over the tab, and what closes it on a press beside it.
fn menus(look: &Look, main: &Main, tab: &Code) -> Vec<El> {
    if !main.is_front() {
        return Vec::new();
    }
    let (anchor, label, align, wide, rows) = if let Some(shown) = main.pull_code.menu {
        (
            SCOPE,
            "Diff scope",
            rune::Align::Start,
            384.0,
            scopes(look, main, tab, shown),
        )
    } else if main.pull_code.more {
        (
            MORE,
            "More diff actions",
            rune::Align::End,
            230.0,
            more(look, main, tab),
        )
    } else {
        return Vec::new();
    };
    let scrim = crate::floats::scrim(
        "pull-code-scrim",
        pane_view::way_back(main, anchor),
        |app: &mut App| act(app, close_menus),
    );
    let at = At {
        anchor: pane_view::way_back(main, anchor).into(),
        side: rune::Side::Bottom,
        align,
    };
    let list = menu::menu::<App>(look.paint(), at, 360.0, rows)
        .key("pull-code-menu")
        .label(label)
        .w(wide)
        .closes_to(|app: &mut App| act(app, close_menus), Opener::pane(anchor));
    vec![scrim, list]
}

fn says(look: &Look, title: &str, words: Option<String>) -> El {
    col()
        .key("pull-code-says")
        .grow(1.0)
        .center()
        .gap(6.0)
        .px(24.0)
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .children(words.map(|words| text(words).font(TINY).color(look.muted).center().wrap()))
}

fn unavailable(look: &Look, detail: &Detail, error: &str) -> El {
    let provider = talia_native_client::pull_review::host_label(&[], "", &detail.provider);
    let (title, words) = code::error_words(error, &provider, term(&detail.provider));
    let url = detail.url.clone();
    let open = url.starts_with("https://").then(|| {
        Button::new(format!("Open on {provider}"))
            .size(Size::Compact)
            .variant(Variant::Outline)
            .build(look.paint())
            .key("pull-code-browser")
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if tx.open_url(&url).is_err() {
                    act(app, |main| {
                        main.notify(
                            crate::app::notices::Notice::error("Unable to open link")
                                .text(url.to_string()),
                        );
                    });
                }
            })
    });
    says(look, &title, Some(words))
        .child(
            row()
                .key("pull-code-ways")
                .gap(8.0)
                .child(plain(
                    look,
                    "pull-code-again",
                    "Retry",
                    Main::load_more_pull_diff,
                ))
                .children(open),
        )
        // "Technical details" there.
        .child(
            text(error.to_owned())
                .key("pull-code-reason")
                .font(TINY)
                .color(look.muted)
                .center()
                .wrap(),
        )
}

/// The line a file is listed with.
fn header(look: &Look, index: usize, tab: &Code, file: &File, marks: bool, narrow: bool) -> El {
    let shown = match &file.old_path {
        _ if narrow => file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .to_owned(),
        Some(old) => format!("{old} → {}", file.path),
        None => file.path.clone(),
    };
    let entry = talia_native_client::changes::Changed {
        change_type: Some(file.change.to_owned()),
        ..Default::default()
    };
    let (which, ink) = crate::diff_panel::status(look, &entry);
    let (open, chevron) = if file.folded {
        ("Expand", &icons::CHEVRON)
    } else {
        ("Collapse", &icons::CHEVRON_DOWN)
    };
    let counts = diff_stat::any_lines(look, file.additions, file.deletions);
    let stale = marks && tab.viewed.is_stale(&file.path);
    let notes = Some(tab.notes(index)).filter(|notes| *notes > 0);
    let notes = notes.map(|notes| {
        let words = if notes == 1 {
            "1 comment on this file".to_owned()
        } else {
            format!("{notes} comments on this file")
        };
        row()
            .key("notes")
            .role("img")
            .label(words)
            .gap(3.0)
            .items_center()
            .child(icon(&icons::COMMENT, 12.0).color(look.muted))
            .child(text(notes.to_string()).font(TINY).color(look.muted))
    });
    let viewed = marks.then(|| {
        let path = file.path.clone();
        let words = if stale {
            "Changed since viewed"
        } else if tab.viewed.is_viewed(&file.path) {
            "Viewed"
        } else {
            "Mark as viewed"
        };
        // The box alone, as in the web app, which says its words on hover.
        Checkbox::new(tab.viewed.is_viewed(&file.path))
            .on_toggle(move |app: &mut App| {
                // With Shift held, up to the file that was pressed last.
                act(app, |main| {
                    main.toggle_viewed(&path, main.pull_review.speed());
                });
            })
            .build(look.paint())
            .key(format!("viewed:{}", file.path))
            .label(words)
    });
    row()
        .key(format!("pull-file:{index}"))
        .w_full()
        .h_full()
        .gap(8.0)
        .pr(10.0)
        .items_center()
        .child(
            row()
                .key("fold")
                .role("button")
                .focusable(true)
                .label(format!("{open} {}", file.path))
                .expanded(!file.folded)
                .h_full()
                .grow(1.0)
                .min_w(0.0)
                .px(12.0)
                .gap(8.0)
                .items_center()
                .hover_fill(look.hover)
                .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_file(index)))
                .child(icon(chevron, 13.0).color(ink))
                .child(icon(which, 14.0).color(ink))
                .child(
                    text(shown)
                        .font(SMALL)
                        .color(look.text)
                        .truncate_head()
                        .min_w(0.0),
                )
                .children(notes)
                .children((stale && !narrow).then(|| {
                    el().key("stale")
                        .help("This file has been pushed to since you marked it viewed.")
                        .child(text("Changed since viewed").font(TINY).color(look.waiting))
                }))
                .child(el().grow(1.0))
                .children(counts),
        )
        .children(viewed)
}

/// Why a diff that was asked for by itself did not come.
fn lost(look: &Look, main: &Main, path: &str, why: &Lost) -> El {
    let what = What::Diff(path);
    let Some(told) = late::told(what, &main.stand_of(Some(why))) else {
        return text("Loading...").font(TINY).color(look.muted).grow(1.0);
    };
    let (of, still) = (path.to_owned(), path.to_owned());
    let retry = told.retry.map(|asked| {
        let button = late::retry(look.paint(), what, asked, move |main| {
            main.load_withheld(&of)
        });
        // The list of files has the keyboard as a whole, also where the diff stands then.
        late::to_place(button, "pull-diff", move |main| {
            match main.pull_code().and_then(|tab| tab.withheld(&still)) {
                Some(Withheld::Failed(lost)) => main.offers_again(Some(lost)),
                _ => false,
            }
        })
    });
    late::line(look, "pull-late", &told, retry)
        .grow(1.0)
        .min_w(0.0)
}

/// What stands under a file's name when it has no lines to show.
fn note(look: &Look, main: &Main, tab: &Code, file: &File) -> El {
    let path = file.path.clone();
    let holds = || {
        row()
            .key("pull-note")
            .w_full()
            .min_h(late::LINE + 12.0)
            .px(12.0)
            .py(6.0)
            .gap(8.0)
            .items_center()
    };
    if let Some(Withheld::Failed(why)) = tab.withheld(&file.path) {
        return holds().child(lost(look, main, &file.path, why));
    }
    let load = |words: &str| {
        let path = path.clone();
        plain(look, &format!("pull-load:{path}"), words, move |main| {
            main.load_withheld(&path)
        })
    };
    let (words, button) = match tab.withheld(&file.path) {
        Some(Withheld::Loading) => ("Loading...", None),
        Some(Withheld::Failed(_)) => ("Loading...", None),
        Some(Withheld::Empty) => ("No text diff for this file.", None),
        _ if tab.omitted(&file.path) => (
            "Diff too large to display.",
            tab.withheld_readable().then(|| load("Load diff")),
        ),
        _ if file.patch.binary => ("Binary file", None),
        _ => ("No lines changed", None),
    };
    holds()
        .child(
            text(words)
                .font(TINY)
                .color(look.muted)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(button)
}

fn files(app: &App, main: &Main, dark: bool, wide: f32, marks: bool) -> El {
    let look = app.look(dark);
    let beside = if main.pull_code.tree { wide * 0.4 } else { 0.0 };
    let narrow = wide - beside < NAMES_ONLY;
    let key = main.shown_pull().map(|shown| shown.key).unwrap_or_default();
    let (of, under) = (key.clone(), key.clone());
    let pane = main.pane();
    // "+" beside a line, where one can be commented on and none is being written.
    let free = main.pull_takes_lines() && main.pull_writing().is_none();
    let hidden = of.clone();
    let list = DiffView::new(
        move |app: &App| state(app, pane, &of),
        move |app: &mut App| state_mut(app, pane, &key),
    )
    .key("pull-diff")
    .handlers_version((pane, &hidden))
    .focusable(true)
    .header_height(ROW)
    .syntax_theme(look.syntax_theme())
    .text_highlights(move |app: &App, file, at| {
        broadcast_view::line(app, state(app, pane, &hidden).line_text(file, at))
    })
    .on_fetch_text(move |app: &mut App, file, _| {
        pane_view::act_in(app, pane, |app| {
            act(app, |main| main.read_pull_context(file));
        });
    })
    .comment_filter(move |_, _| free)
    .on_comment(move |app: &mut App, lines, tx: &mut Tx| {
        pane_view::act_in(app, pane, |app| {
            act(app, |main| {
                main.start_pull_comment(lines);
                pane_view::focus(main, tx, crate::pull_lines_view::FIELD);
            });
        });
    })
    .annotation(move |app: &App, mark| {
        let card = pane_view::later(app, pane, |main| {
            crate::pull_lines_view::card(app, main, mark, dark)
        });
        let card = broadcast_view::shown(app, card);
        DiffView::<App>::sticky_annotation(state(app, pane, &under), card)
    })
    .file_header(move |app: &App, index, _| {
        let drawn = pane_view::later(app, pane, |main| {
            let tab = main.pull_code();
            let file = tab.and_then(|tab| Some((tab, tab.files().get(index)?)));
            file.map_or_else(el, |(tab, file)| {
                let look = app.look(dark);
                let header = header(look, index, tab, file, marks, narrow);
                crate::diff_panel::on_ground(look, header)
            })
        });
        broadcast_view::shown(app, drawn)
    })
    .file_note(move |app: &App, index| {
        let drawn = pane_view::later(app, pane, |main| {
            let tab = main.pull_code();
            let file = tab.and_then(|tab| Some((tab, tab.files().get(index)?)));
            file.map_or_else(el, |(tab, file)| {
                let look = app.look(dark);
                crate::pull_media_view::file(look, main, tab, file)
                    .unwrap_or_else(|| note(look, main, tab, file))
            })
        });
        broadcast_view::shown(app, drawn)
    })
    .build(app, &look.kit)
    // The keyboard stands on it as a whole.
    .label("Changes");
    let diff = col()
        .key("pull-diff-files")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(list);
    let tree = main
        .pull_code
        .tree
        .then(|| diff_tree::list(app, main, &TREE, dark, wide));
    diff_tree::beside("pull-diff-body", diff, tree, wide)
}

/// Under the files, while there are more of them.
fn footer(look: &Look, main: &Main, tab: &Code) -> Option<El> {
    tab.next_cursor()?;
    let line = row()
        .key("pull-code-rest")
        .min_h(34.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line);
    let what = What::RestOfDiff;
    // Without a page that failed, one that is not asked for has its button also without a
    // connection, as the rest of the page.
    let lost = tab.rest_lost();
    let told = lost.and_then(|lost| late::told(what, &main.stand_of(Some(lost))));
    let button = match &told {
        Some(told) => told
            .retry
            .map(|asked| late::retry(look.paint(), what, asked, Main::load_more_pull_diff)),
        None => {
            let busy = tab.asking() || lost.is_some();
            let words = if busy {
                "Loading more files..."
            } else {
                "Load more files"
            };
            let button = Button::new(words)
                .size(Size::Compact)
                .variant(Variant::Ghost)
                .busy(busy)
                .build(look.paint())
                .on_press(|app: &mut App| act(app, Main::load_more_pull_diff));
            Some(button)
        }
    };
    // With one key and in one place it is the same button, which keeps the keyboard.
    let button = button.map(|button| {
        late::to_place(button.key("pull-code-load"), "pull-diff", |main| {
            let tab = main.pull_code();
            tab.is_some_and(|tab| {
                tab.next_cursor().is_some()
                    && tab
                        .rest_lost()
                        .is_none_or(|lost| main.offers_again(Some(lost)))
            })
        })
    });
    let said = told.map(|told| {
        let words = late::words(look, &told).key("pull-code-rest-why");
        words.role("status")
    });
    Some(line.children(said).children(button))
}

fn code_tab(app: &App, main: &Main, dark: bool, wide: f32, detail: &Detail) -> El {
    let look = app.look(dark);
    let body = col().key("pull-code").grow(1.0).min_h(0.0);
    let Some(tab) = main.pull_code() else {
        let failed = main.pull_page().and_then(|page: &Page| page.error.clone());
        return body.child(match failed {
            Some(error) => says(look, "Couldn't load the changes", Some(error)),
            None => says(look, "Loading diff...", None),
        });
    };
    let bar = toolbar(look, main, detail, tab);
    let content = if tab.loading() {
        says(
            look,
            &format!("Loading {} diff...", term(&detail.provider)),
            None,
        )
    } else if let Some(error) = tab.error().filter(|_| tab.files().is_empty()) {
        unavailable(look, detail, error)
    } else if tab.files().is_empty() && tab.next_cursor().is_none() {
        if tab.hidden_tests() > 0 {
            says(
                look,
                &format!("{} hidden", count(tab.hidden_tests(), "test file")),
                None,
            )
            .child(link(
                look,
                "pull-code-show-tests",
                "Show test files".to_owned(),
                Main::toggle_hide_tests,
            ))
        } else if tab.commit().is_some() {
            says(look, "This commit has no file changes.", None)
        } else {
            let term = term(&detail.provider);
            says(look, &format!("This {term} has no file changes."), None)
        }
    } else {
        files(
            app,
            main,
            dark,
            wide,
            detail.capabilities.viewed_files.is_some(),
        )
    };
    // Where lines wait, the review is sent from here too. It stays shut until asked for, so
    // that the diff keeps its room.
    let open = main.pull_code.lines.review_open;
    let waiting = main.pull_held().len();
    let ask = (waiting > 0).then(|| {
        let mut words = if waiting == 1 {
            "Review, 1 comment pending".to_owned()
        } else {
            format!("Review, {waiting} comments pending")
        };
        // They go with the review all the same.
        if tab.commit().is_some() {
            words.push_str(&format!(" · {waiting} not shown in this commit"));
        }
        row()
            .key("pull-code-review-bar")
            .h(34.0)
            .px(8.0)
            .items_center()
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .child(
                plain(look, "pull-code-review-toggle", &words, |main| {
                    main.pull_code.lines.review_open = !main.pull_code.lines.review_open;
                })
                .expanded(open),
            )
    });
    let review = (waiting > 0 && open)
        .then(|| crate::pull_talk_view::composer(look, main, detail))
        .flatten()
        .map(|composer| {
            col()
                .key("pull-code-review")
                .max_h(320.0)
                .scroll(ScrollSpec::default())
                .px(12.0)
                .pb(8.0)
                .child(composer)
        });
    body.child(bar)
        .children(crate::pull_lines_view::orphans(look, main, detail))
        .child(content)
        .children(footer(look, main, tab))
        .children(ask)
        .children(review)
        .children(menus(look, main, tab))
}
