//! An excerpt of the review guide, or a file of a stop, as the diff draws it: "+" beside a line
//! or a choice of lines opens a field under them, for a comment of the review or a question to
//! an agent (`GuideExcerpt`, `GuideFileDiff`, `GuideCommentDraft`).

use std::cell::Cell;

use rune::{El, Key, KeyEvent, Tx, col, el, icon, memo, row, text};
use rune_kit::diff::{Annotation, DiffSelectPhase, DiffState, DiffView, LineRange};
use rune_kit::{Button, ButtonVariant, ControlSize, TextArea};
use talia_native_client::pull_guide::{self, Excerpt, File, Stop};

use crate::app::comment_help::Field;
use crate::app::pull_guide_lines::{At, DRAFT, Draft, Drawn, file_name, name};
use crate::app::{App, Main, PaneId};
use crate::diff_comments::send_keys;
use crate::diff_stat::grouped;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::prose::Prose as _;
use crate::{broadcast_view, comment_help_view, icons, pane_view};

/// Room for the bar, both line numbers and the space beside the code.
const GUTTER: f32 = 140.0;
/// A letter of the code font is about this much of its size wide.
const ADVANCE: f32 = 0.62;
/// The cards under a line are this wide at most, so that what they offer is in sight in a narrow
/// pane, however long the lines are.
const CARD: f32 = 360.0;

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

fn state<'a>(app: &'a App, pane: PaneId, at: &At) -> &'a DiffState {
    let drawn = { app.main_with(pane) }.and_then(|main| main.guide_drawn(at));
    drawn.map_or(&app.no_diff, |drawn| &drawn.view)
}

fn state_mut<'a>(app: &'a mut App, pane: PaneId, at: &At) -> &'a mut DiffState {
    app.diff_of(pane, |main| Some(&mut main.guide_drawn_mut(at)?.view))
}

/// The key of the field under an excerpt.
fn field_key(at: &At) -> String {
    format!("pull-guide-line:{}", at.1)
}

fn said(words: impl Into<String>, color: rune::Color) -> El {
    text(words.into()).font(SMALL).color(color).wrap()
}

/// "Open in Code": the excerpt's file on the Code tab.
fn open(key: String, words: El, label: String, path: &str) -> El {
    let path = path.to_owned();
    words
        .key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .on_press(move |app: &mut App| act(app, |main| main.open_pull_path(&path)))
}

/// The code of one excerpt. `index` is its place in the stop, `at` the stop's.
pub(crate) fn excerpt(
    app: &App,
    main: &Main,
    dark: bool,
    stop: &Stop,
    excerpt: &Excerpt,
    (at, index): (usize, usize),
) -> El {
    let look = app.look(dark);
    let button = format!("pull-excerpt:{index}");
    let key = format!("pull-excerpt-code:{index}");
    let Some(page) = main.pull_key() else {
        return col().key(key);
    };
    let of: At = (page, name(at, excerpt));
    let Some(drawn) = main.guide_drawn(&of) else {
        return missing(look, main, excerpt, button).key(key);
    };
    let old = if excerpt.side == "old" {
        "removed code, "
    } else {
        ""
    };
    let lines = if drawn.total == 1 { "line" } else { "lines" };
    let showing = format!(
        "{old}showing {} of {} diff {lines}",
        drawn.shown, drawn.total
    );
    let name = excerpt.path.rsplit('/').next().unwrap_or(&excerpt.path);
    let arrow = row()
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::ARROW_UP_RIGHT, 13.0).color(look.muted));
    let header = row()
        .key("pull-excerpt-head")
        .px(8.0)
        .py(2.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(
            text(name.to_owned())
                .font(SMALL)
                .color(look.title)
                .truncate()
                .min_w(0.0),
        )
        .child(el().grow(1.0))
        .child(text(showing).font(TINY).color(look.muted))
        .child(open(
            button,
            arrow,
            format!("Open {} in Code", excerpt.path),
            &excerpt.path,
        ));
    let notes: Vec<(String, u64, String)> = { stop.notes.iter().enumerate() }
        .filter(|(_, note)| note.path == excerpt.path)
        .map(|(index, note)| (pull_guide::marker(index), note.line, note.title.clone()))
        .collect();
    let list = diffs(
        app,
        main,
        dark,
        (&of, drawn),
        notes,
        format!("pull-excerpt-scroll:{index}"),
    );
    col()
        .key(key)
        .radius(8.0)
        .border(1.0, look.line)
        .clip_rounded(8.0)
        .child(header)
        .child(list)
}

/// Rows of a diff are cached by their place in it alone, so each diff here caches apart: or one
/// could be drawn with another's rows. What this draws is never reused whole, as its version is
/// new every time.
fn apart(id: String, build: impl FnOnce() -> El) -> El {
    thread_local! {
        static BUILDS: Cell<u64> = const { Cell::new(0) };
    }
    let number = BUILDS.with(|builds| {
        builds.set(builds.get().wrapping_add(1));
        builds.get()
    });
    memo(id, number, build)
}

/// The diff itself, its long lines scrolled to sideways. `notes` are the letters, lines and
/// titles of what is noted in it.
fn diffs(
    app: &App,
    main: &Main,
    dark: bool,
    (of, drawn): (&At, &Drawn),
    notes: Vec<(String, u64, String)>,
    scroll: String,
) -> El {
    let key = format!("pull-guide-diff:{}", of.1);
    let look = app.look(dark);
    let pane = main.pane();
    let free = main.guide_draft(of).is_none();
    let (get, get_mut) = (of.clone(), of.clone());
    let (plus, chosen, marks) = (of.clone(), of.clone(), of.clone());
    let begin = move |app: &mut App, of: &At, lines: LineRange, tx: &mut Tx| {
        pane_view::act_in(app, pane, |app| {
            act(app, |main| {
                main.start_guide_comment(of, lines);
                if main.guide_draft(of).is_some() {
                    pane_view::focus(main, tx, &field_key(of));
                }
            });
        });
    };
    let hidden = of.clone();
    let view = DiffView::new(
        move |app: &App| state(app, pane, &get),
        move |app: &mut App| state_mut(app, pane, &get_mut),
    )
    .key(key.clone())
    .whole(true)
    .text_highlights(move |app: &App, file, at| {
        broadcast_view::line(app, state(app, pane, &hidden).line_text(file, at))
    })
    .comment_filter(move |_, _| free)
    .on_comment(move |app: &mut App, lines, tx: &mut Tx| begin(app, &plus, lines, tx))
    .on_select_event(move |app: &mut App, event, tx: &mut Tx| {
        if let DiffSelectPhase::Ended(Some(lines)) = event.phase {
            begin(app, &chosen, lines, tx);
        }
    })
    .annotation(move |app: &App, mark| {
        let card = pane_view::later(app, pane, |main| {
            annotation(app, main, dark, &marks, &notes, mark)
        });
        broadcast_view::shown(app, card)
    })
    // The head stands above, so that it stays while a long line is scrolled to.
    .header_height(0.0);
    let view = if drawn.expands {
        let of = of.clone();
        view.on_fetch_text(move |app: &mut App, _, _| {
            pane_view::act_in(app, pane, |app| {
                act(app, |main| main.read_guide_context(&of));
            });
        })
    } else {
        view
    };
    // What `apart` builds is a memo, which the walk over the frame does not look into.
    let list = apart(key, || {
        broadcast_view::shown(app, view.build(app, &look.kit))
    });
    let columns = f32::from(u16::try_from(drawn.columns).unwrap_or(u16::MAX));
    let wide = GUTTER + columns * ADVANCE * look.code_font.size;
    // As wide as the card even where every line is short, so that a line's colour reaches its edge.
    // A row, as in a column that scrolls sideways a child is no wider than what it holds.
    row()
        .key(scroll)
        .scroll_x()
        .child(col().grow(1.0).min_w(wide).child(list))
}

/// A file of a stop that no excerpt shows: its name, what changed in it, and unfolded its diff.
/// `index` is its place among them, `at` the stop's.
pub(crate) fn file(
    app: &App,
    main: &Main,
    dark: bool,
    file: &File,
    (at, index): (usize, usize),
    tiny: bool,
) -> El {
    let look = app.look(dark);
    let note = { file.note.as_deref() }.filter(|note| !note.trim().is_empty());
    let Some(page) = main.pull_key() else {
        return col();
    };
    let of: At = (page, file_name(at, &file.path));
    let open = main.guide_file_open(&of);
    let chevron = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let path = text(file.path.clone())
        .font(look.code_font)
        .color(look.title)
        .truncate()
        .min_w(0.0);
    let beside = match note {
        Some(note) if !open && !tiny => text(note.to_owned())
            .font(TINY)
            .color(look.muted)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        _ => el().grow(1.0),
    };
    let stat = main.guide_file_stat(&of).filter(|stat| *stat != (0, 0));
    let stat = stat.map(|(added, removed)| {
        let count = |words: String, ink| {
            text(words)
                .font(TINY)
                .color(ink)
                .font_features([(*b"tnum", 1)])
        };
        let many = |count: usize| grouped(u64::try_from(count).unwrap_or(u64::MAX));
        row()
            .gap(6.0)
            .child(count(format!("+{}", many(added)), look.added))
            .child(count(format!("-{}", many(removed)), look.removed))
    });
    let toggled = of.clone();
    let head = row()
        .key(format!("pull-also:{index}"))
        .role("button")
        .focusable(true)
        .expanded(open)
        .label(file.path.clone())
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| act(app, |main| main.toggle_guide_file(&toggled)))
        .child(icon(chevron, 12.0).color(look.muted))
        .child(icon(&icons::FILE, 14.0).color(look.muted))
        .child(path)
        .child(beside)
        .children(stat);
    let mut block = col().key(format!("pull-also-block:{index}")).child(head);
    if !open {
        return block;
    }
    if let Some(note) = note {
        let told = row()
            .pl(44.0)
            .pr(10.0)
            .pb(6.0)
            .child(said(note.to_owned(), look.muted).min_w(0.0));
        block = block.child(told);
    }
    let body = match main.guide_drawn(&of) {
        Some(drawn) => col()
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .child(diffs(
                app,
                main,
                dark,
                (&of, drawn),
                Vec::new(),
                format!("pull-also-scroll:{index}"),
            )),
        None => {
            let code = main.pull_code();
            let words = if code.is_none_or(|code| code.loading() || code.asking()) {
                "Loading the diff..."
            } else if main.guide_file_stat(&of).is_some() {
                "There is no text diff of this file."
            } else {
                "This file is not in the loaded diff."
            };
            row().px(10.0).pb(6.0).child(said(words, look.muted))
        }
    };
    block.child(body)
}

/// The excerpt while its lines are not there.
fn missing(look: &Look, main: &Main, excerpt: &Excerpt, button: String) -> El {
    let code = main.pull_code();
    if let Some(code) = code
        && !code.loading()
        && !code.asking()
    {
        let words = format!(
            "{} lines {}-{} are not in the loaded diff.",
            excerpt.path, excerpt.start, excerpt.end
        );
        let link = row()
            .px(8.0)
            .py(3.0)
            .radius(6.0)
            .hover_fill(look.hover)
            .child(text("Open in Code").font(TINY_MEDIUM).color(look.title));
        return row()
            .gap(8.0)
            .items_center()
            .child(said(words, look.muted).grow(1.0).min_w(0.0))
            .child(open(button, link, "Open in Code".to_owned(), &excerpt.path));
    }
    said(format!("Loading {}...", excerpt.path), look.muted)
}

/// What stands under a line of an excerpt.
fn annotation(
    app: &App,
    main: &Main,
    dark: bool,
    at: &At,
    notes: &[(String, u64, String)],
    mark: &Annotation,
) -> El {
    let look = app.look(dark);
    if mark.id == DRAFT {
        return main
            .guide_draft(at)
            .map_or_else(col, |draft| field(look, main, at, draft));
    }
    if let Some(id) = mark.id.strip_prefix("held:") {
        let one = main.pull_held().iter().find(|one| one.id == id);
        return one.map_or_else(col, |one| {
            col()
                .max_w(CARD)
                .sticky_left(0.0)
                .child(crate::pull_lines_view::held(look, main, one, false))
        });
    }
    let line = { mark.id.strip_prefix("note:") }.and_then(|line| line.parse::<u64>().ok());
    let titles = notes.iter().filter(|(_, noted, _)| Some(*noted) == line);
    row()
        .flex_wrap()
        .gap(12.0)
        .px(12.0)
        .py(3.0)
        .max_w(CARD)
        .sticky_left(0.0)
        .children(titles.map(|(marker, _, title)| {
            row()
                .key(format!("pull-note-at:{marker}"))
                .gap(6.0)
                .items_center()
                .child(crate::pull_guide_view::letter(look, marker))
                .child(said(title.clone(), look.title))
        }))
}

/// The field under the chosen lines.
fn field(look: &Look, main: &Main, at: &At, draft: &Draft) -> El {
    let comments = main.pull_takes_lines();
    let empty = draft.text.text.trim().is_empty();
    let place = draft.place();
    let (label, hint) = if comments {
        (format!("Comment on {place}"), "Add a comment…")
    } else {
        (
            format!("Ask about {place}"),
            "Ask the agent about these lines…",
        )
    };
    let button = |words: &str, variant, off, run: fn(&mut Main, &At)| {
        let of = at.clone();
        Button::new(words)
            .variant(variant)
            .control_size(ControlSize::Small)
            .disabled(off)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                act(app, |main| run(main, &of));
                // "Ask agent" may be for another machine.
                app.hand_over(tx);
            })
            .build(&look.kit)
    };
    let pane = main.pane();
    let (submit, escape, edit) = (at.clone(), at.clone(), at.clone());
    let area = TextArea::new(&draft.text)
        .label(label)
        .placeholder(hint)
        .width(None)
        .auto_grow(2, 8)
        // Return begins a line; with ⌘ or Ctrl it is the first button.
        .return_inserts_newline(true)
        .on_submit(move |app: &mut App, tx: &mut Tx| {
            act(app, |main| {
                if main.pull_takes_lines() {
                    main.hold_guide_comment(&submit);
                } else {
                    main.ask_guide_lines(&submit);
                }
            });
            app.hand_over(tx);
        })
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let out = event.key == Key::Escape;
            if out {
                act(app, |main| main.cancel_guide_comment(&escape));
            }
            out
        })
        .on_edit(move |app: &mut App| app.field_of(pane, |main| main.guide_draft_mut(&edit)));
    // With the list after "@", "#" and "!" where a comment is written, as in the web app; not
    // where the words are only for an agent.
    let area = if comments {
        let help = Field::Guide(draft.id);
        comment_help_view::field(look, main, help, &field_key(at), area)
    } else {
        area.build(&look.kit).prose().key(field_key(at))
    };
    let ask = if comments {
        ButtonVariant::Neutral
    } else {
        ButtonVariant::Contrast
    };
    // From the left, so that they are in sight however long the lines are.
    let foot = row()
        .key("foot")
        .gap(6.0)
        .flex_wrap()
        .items_center()
        .child(text(send_keys()).key("keys").font(TINY).color(look.muted))
        .children(comments.then(|| {
            let add = Main::hold_guide_comment;
            button("Add to review", ButtonVariant::Contrast, empty, add).key("pull-guide-add")
        }))
        .child(button("Ask agent", ask, empty, Main::ask_guide_lines).key("pull-guide-ask-lines"))
        .child(
            button(
                "Cancel",
                ButtonVariant::Ghost,
                false,
                Main::cancel_guide_comment,
            )
            .key("pull-guide-cancel"),
        );
    col()
        .key("pull-guide-new")
        .max_w(CARD)
        .sticky_left(0.0)
        .mx(8.0)
        .my(8.0)
        .padding(10.0)
        .gap(8.0)
        .radius(10.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(text(place).key("place").font(TINY).color(look.muted))
        .child(area)
        .child(foot)
}
