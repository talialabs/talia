//! The Guide tab of a pull request's page (`PullRequestGuideTab`, `GuideTour`, `GuideStop`,
//! `GuideRail`).

use rune::{El, Icon, KeyEvent, ScrollSpec, Tx, col, icon, row, text};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_guide::{self, Answer, Guide, Stop};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::pull_code::Tab;
use crate::app::pull_guide::Page;
use crate::app::{App, Main};
use crate::front::Front;
use crate::git_actions::pull::{card, heading, quiet};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::palette_view::keycap;
use crate::{icons, keys};

const WHAT: &str = "A guide is a tour of the change: stops through the code in reading order, \
with the calls only a maintainer can make.";
const READING: &str = "An agent is reading the change. A large one takes a few minutes. You can \
leave; you will be told when it is ready.";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn button(
    look: &Look,
    key: &str,
    words: &str,
    variant: Variant,
    off: bool,
    run: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, &run))
        .key(key.to_owned())
}

fn write(look: &Look, main: &Main, running: bool, words: &str) -> Option<El> {
    let page = main.pull_key()?;
    let words = if running {
        "Reading the change..."
    } else {
        words
    };
    main.pull_may_operate().then(|| {
        let write = button(
            look,
            "pull-guide-write",
            words,
            Variant::Secondary,
            running,
            move |main| main.write_pull_guide(&page),
        );
        row().key("pull-guide-ask").child(write)
    })
}

/// The widths of the tab at which the web app lays it out otherwise (56rem, 90rem, 30rem): below
/// the first the list of stops is folded away, from the second the notes stand beside, and below
/// the third there is no room for the keys or a file's note.
const NARROW: f32 = 896.0;
const NOTES_BESIDE: f32 = 1440.0;
const TINY_WIDE: f32 = 480.0;
/// Rail and stop together are this wide at most, in the middle (100rem).
const WIDEST: f32 = 1600.0;
/// Title and summary of a stop are this wide at most (60rem).
const READABLE: f32 = 960.0;

fn said(words: impl Into<String>, color: rune::Color) -> El {
    text(words.into()).font(SMALL).color(color).wrap()
}

/// Goes to a stop, and to the top of what is read there.
fn go(app: &mut App, tx: &mut Tx, to: usize) {
    let Some(main) = app.main_mut() else { return };
    main.choose_pull_stop(to);
    if !main.splits() {
        tx.scroll_to_y(BODY, 0.0);
    } else {
        tx.scroll_into_view_in(main.pane_key(), TOP);
    }
}

/// "Technical details" of a run that failed, folded until asked for (`FailureDetails`).
fn details(look: &Look, main: &Main, page: &Page, why: &str) -> El {
    let open = page.why_open;
    let key = main.pull_key().unwrap_or_default();
    let head = row()
        .key("pull-guide-why-head")
        .role("button")
        .focusable(true)
        .expanded(open)
        .label("Technical details")
        .gap(4.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_guide_why(&key)))
        .child(
            icon(
                if open {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON
                },
                12.0,
            )
            .color(look.muted),
        )
        .child(text("Technical details").font(TINY).color(look.muted));
    let shown = open.then(|| {
        col()
            .key("pull-guide-why-words")
            .max_h(160.0)
            .scroll(ScrollSpec::default())
            .padding(10.0)
            .radius(8.0)
            .border(1.0, look.line)
            .child(
                text(why.to_owned())
                    .font(look.code_font)
                    .color(look.muted)
                    .wrap(),
            )
    });
    col()
        .key("pull-guide-why")
        .gap(6.0)
        .child(row().child(head))
        .children(shown)
}

pub(crate) fn tab(app: &App, main: &Main, dark: bool, wide: f32, detail: &Detail) -> El {
    let look = app.look(dark);
    let Some(page) = main.pull_guide() else {
        return folds(main, body().child(quiet(look, "Loading…".to_owned())));
    };
    let answer = page.answer.as_ref();
    match answer.and_then(|answer| answer.guide.as_ref().map(|guide| (answer, guide))) {
        Some((answer, guide)) => tour(app, (dark, wide), main, page, (answer, guide), detail),
        None if answer.is_none() && page.reading() => {
            folds(main, body().child(quiet(look, "Loading…".to_owned())))
        }
        None => none(look, main, page),
    }
}

/// The keys of what is scrolled, and of what stands at its top.
const BODY: &str = "pull-guide";
const TOP: &str = "pull-guide-top";

fn body() -> El {
    col()
        .key(BODY)
        .role("region")
        .label("Review guide")
        .grow(1.0)
        .min_h(0.0)
        .px(14.0)
        .py(12.0)
        .gap(12.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

/// [`body`] with all that is read in it.
fn folds(main: &Main, body: El) -> El {
    crate::pull_head_view::folds(main, Tab::Guide, BODY, body)
}

/// No guide yet: being written, failed, or to be asked for.
fn none(look: &Look, main: &Main, page: &Page) -> El {
    let running = page.running();
    let failure = page.answer.as_ref().and_then(Answer::failure);
    let title = if running {
        "Writing a review guide"
    } else if failure.is_none() {
        "No review guide yet"
    } else {
        "Could not write a review guide"
    };
    let words = match (running, failure) {
        (true, _) => page.error.clone().unwrap_or_else(|| READING.to_owned()),
        (false, None) => page.error.clone().unwrap_or_else(|| WHAT.to_owned()),
        (false, Some(_)) => {
            "Check the review guide model in Settings → Source control & issues.".to_owned()
        }
    };
    let asked = if failure.is_none() {
        "Write guide"
    } else {
        "Try again"
    };
    // In the middle, as in the web app.
    let body = body()
        .items_center()
        .justify_center()
        .child(heading(look, title).key("pull-guide-title"))
        .child(
            col()
                .key("pull-guide-said")
                .max_w(448.0)
                .child(said(words, look.muted)),
        )
        .children(write(look, main, running, asked))
        .children(
            failure
                .filter(|_| !running)
                .map(|why| details(look, main, page, why)),
        );
    folds(main, body)
}

fn banner(look: &Look, main: &Main, page: &Page, answer: &Answer) -> Option<El> {
    let running = page.running();
    let failure = answer.failure();
    if !(running || failure.is_some() || answer.stale()) {
        return None;
    }
    let words = if running {
        "Rewriting this guide. You will be told when the new one is ready."
    } else if failure.is_some() {
        "Could not rewrite this guide. Check the review guide model in Settings → Source control."
    } else {
        "Written before the latest push."
    };
    let why = failure
        .filter(|_| !running)
        .map(|why| details(look, main, page, why));
    let again = (!running)
        .then(|| write(look, main, false, "Rewrite"))
        .flatten();
    Some(
        card(look)
            .key("pull-guide-banner")
            .role("status")
            .child(said(words, look.waiting))
            .children(why)
            .children(again),
    )
}

/// The stops as a list to choose from (`GuideRail`).
fn stops(look: &Look, main: &Main, guide: &Guide, at: usize) -> Vec<El> {
    let progress = main.pull_guide_progress();
    let rows = guide.stops.iter().enumerate().map(|(index, stop)| {
        let on = index == at;
        let seen = progress.seen.contains(&index);
        let badge = stop.attention.is_some().then(|| {
            row()
                .px(5.0)
                .radius(values::BADGE)
                .fill(look.waiting.alpha(0.16))
                .child(text("Look closely").font(TINY_MEDIUM).color(look.waiting))
        });
        let under = row()
            .gap(6.0)
            .items_center()
            .children(badge)
            .child(text(pull_guide::subline(stop)).font(TINY).color(look.muted));
        let number = if seen {
            icon(&icons::CHECK, 12.0).color(look.done)
        } else {
            text((index + 1).to_string())
                .font(TINY_MEDIUM)
                .color(look.muted)
        };
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .child(
                text(stop.title.clone())
                    .font(SMALL)
                    .color(look.title)
                    .wrap(),
            )
            .child(under);
        let mut label = format!("Stop {}: {}", index + 1, stop.title);
        if seen {
            label.push_str(", read");
        }
        let line = row()
            .key(format!("pull-stop:{index}"))
            .role("button")
            .focusable(true)
            .label(label)
            .a11y_selected(on)
            .px(8.0)
            .py(5.0)
            .gap(8.0)
            .radius(7.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| go(app, tx, index))
            .child(
                col()
                    .size(20.0, 20.0)
                    .radius(10.0)
                    .center()
                    .border(
                        1.0,
                        if seen {
                            look.done.alpha(0.4)
                        } else {
                            look.line
                        },
                    )
                    .child(number),
            )
            .child(words);
        if on { line.fill(look.hover) } else { line }
    });
    rows.collect()
}

/// "J" and "K" walk the tour while the Guide tab is shown, wherever the keyboard is but in a
/// field or under a dialog or a list: the web app listens on the whole document.
pub(crate) fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let forward = match keys::letter(event) {
        Some('j') => true,
        Some('k') => false,
        _ => return false,
    };
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt || mods.shift || tx.text_focused() {
        return false;
    }
    let Some(main) = app.main() else {
        return false;
    };
    let under = main.front.get() != Front::Nothing || main.pulls.menu().is_some();
    if under || main.pull_tab() != Tab::Guide || !main.pull_guides() {
        return false;
    }
    let answer = main.pull_guide().and_then(|page| page.answer.as_ref());
    let Some(guide) = answer.and_then(|answer| answer.guide.as_ref()) else {
        return false;
    };
    let count = guide.stops.len();
    let at = main.pull_guide_progress().position;
    let at = at.min(count.saturating_sub(1));
    go(app, tx, pull_guide::step(at, forward, count));
    true
}

fn tour(
    app: &App,
    (dark, wide): (bool, f32),
    main: &Main,
    page: &Page,
    (answer, guide): (&Answer, &Guide),
    detail: &Detail,
) -> El {
    let look = app.look(dark);
    let progress = main.pull_guide_progress();
    let count = guide.stops.len();
    let at = progress.position.min(count.saturating_sub(1));
    let stop = guide.stops.get(at);
    let empty = (stop.is_none()).then(|| quiet(look, "This change has no files to tour.".into()));
    // By key: the banner comes and goes above what is read.
    let column = body()
        .child(col().key(TOP))
        .children(banner(look, main, page, answer))
        .children(
            page.error
                .clone()
                .map(|error| said(error, look.failed).key("pull-guide-error")),
        )
        .children(main.pull_code().and_then(|code| code.error()).map(|why| {
            let words = format!("The diff could not be loaded, so excerpts are missing: {why}");
            said(words, look.muted).key("pull-guide-no-diff")
        }))
        .children(stop.map(|stop| {
            let shown = Shown {
                stop,
                at,
                guide,
                detail,
                wide,
                rail_open: page.rail_open,
            };
            one_stop(app, dark, main, &shown).key(format!("pull-guide-stop:{at}"))
        }))
        .children(empty);
    let read = text(format!("{} of {count} read", progress.seen.len()))
        .font(TINY)
        .color(look.muted);
    let rail = (wide >= NARROW).then(|| {
        col()
            .key("pull-rail")
            .w(256.0)
            .min_h(0.0)
            .py(12.0)
            .pl(14.0)
            .gap(2.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(read)
            .children(stops(look, main, guide, at))
    });
    // The same at every width, so that a field keeps the keyboard while the panel is widened.
    row()
        .key("pull-guide-wide")
        .grow(1.0)
        .min_h(0.0)
        .gap(10.0)
        .px(((wide - WIDEST) / 2.0).max(0.0))
        .items_stretch()
        .children(rail)
        .child(folds(main, column.min_w(0.0)).min_w(0.0))
}

/// A question of the stop as a button that takes it to an agent; "Ask about this stop" where
/// `question` is empty. A long question wraps.
fn asking(look: &Look, key: String, page: &str, stop: &Stop, at: usize, question: &str) -> El {
    let whole = question.is_empty();
    let words = if whole {
        "Ask about this stop"
    } else {
        question
    };
    let label = if whole {
        words.to_owned()
    } else {
        format!("Ask an agent: {words}")
    };
    let (page, stop, question) = (page.to_owned(), stop.clone(), question.to_owned());
    let of = key.clone();
    let line = row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .min_w(0.0)
        .px(8.0)
        .py(5.0)
        .gap(7.0)
        .radius(7.0)
        .items_start()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            act(app, |main| main.ask_about_stop(&page, &stop, at, &question));
            app.hand_over(tx);
        })
        .child(icon(&icons::QUESTION, 14.0).color(look.muted))
        .child(col().min_w(0.0).child(said(words, look.text)));
    // Only as wide as its words, as in the web app.
    let line = if whole { line } else { line.fill(look.hover) };
    // By key: the list of stops opens above it.
    row().key(format!("{of}-line")).child(line)
}

/// The circle a note of a stop is lettered with (`GuideNoteMarker`).
pub(crate) fn letter(look: &Look, marker: &str) -> El {
    col()
        .size(18.0, 18.0)
        .radius(9.0)
        .center()
        .fill(look.link.alpha(0.16))
        .child(text(marker.to_owned()).font(TINY_MEDIUM).color(look.link))
}

/// "Notes on this stop", each under its letter (`GuideNotes`).
fn notes(look: &Look, stop: &Stop, at: usize, words: &dyn Fn(String, &str) -> El) -> Option<El> {
    let count = stop.notes.len();
    if count == 0 {
        return None;
    }
    let counted = if count == 1 {
        "1 note".to_owned()
    } else {
        format!("{count} notes")
    };
    let head = row()
        .key("pull-notes-head")
        .gap(8.0)
        .items_center()
        .child(
            text("Notes on this stop")
                .font(TINY_MEDIUM)
                .color(look.title)
                .grow(1.0),
        )
        .child(text(counted).font(TINY).color(look.muted));
    let all = stop.notes.iter().enumerate().map(|(index, note)| {
        let name = note.path.rsplit('/').next().unwrap_or(&note.path);
        let title = row()
            .gap(8.0)
            .flex_wrap()
            .items_center()
            .child(
                text(note.title.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.title)
                    .wrap(),
            )
            .child(
                text(format!("{name}:{}", note.line))
                    .font(look.code_font)
                    .color(look.muted)
                    .truncate()
                    .min_w(0.0),
            );
        let mut told = col().grow(1.0).min_w(0.0).gap(2.0).child(title);
        if !note.body.trim().is_empty() {
            told = told.child(words(format!("pull-note-body:{at}:{index}"), &note.body));
        }
        row()
            .key(format!("pull-note:{index}"))
            .gap(8.0)
            .items_start()
            .child(letter(look, &pull_guide::marker(index)))
            .child(told)
    });
    Some(col().key("pull-notes").gap(10.0).child(head).children(all))
}

/// The stop that is read, and what it is laid out by.
struct Shown<'a> {
    stop: &'a Stop,
    at: usize,
    guide: &'a Guide,
    detail: &'a Detail,
    wide: f32,
    rail_open: bool,
}

/// "Stop 1 of 3": in a narrow tab it opens the list of stops.
fn which(look: &Look, main: &Main, shown: &Shown, count: usize) -> El {
    let words = format!("Stop {} of {count}", shown.at + 1);
    let said = text(words.clone()).font(TINY).color(look.muted);
    if shown.wide >= NARROW {
        return said.grow(1.0);
    }
    let open = shown.rail_open;
    let page = main.pull_key().unwrap_or_default();
    let sign = if open {
        &icons::CHEVRON_UP
    } else {
        &icons::CHEVRON_DOWN
    };
    let button = row()
        .key("pull-stop-list")
        .role("button")
        .focusable(true)
        .expanded(open)
        .label(words)
        .px(6.0)
        .py(3.0)
        .gap(4.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_guide_rail(&page)))
        .child(said)
        .child(icon(sign, 12.0).color(look.muted));
    row().grow(1.0).child(button)
}

fn one_stop(app: &App, dark: bool, main: &Main, shown: &Shown) -> El {
    let &Shown {
        stop,
        at,
        guide,
        detail,
        wide,
        ..
    } = shown;
    let look = app.look(dark);
    let count = guide.stops.len();
    let step = |forward| pull_guide::step(at, forward, count);
    let (back, next) = (step(false), step(true));
    let arrow = |key: &str, words: &str, sign: &'static Icon, off: bool, to: usize| {
        let button = row()
            .key(key.to_owned())
            .role("button")
            .label(words.to_owned())
            .help(words.to_owned())
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .disabled(off)
            .child(icon(sign, 14.0).color(if off { look.faint } else { look.text }));
        if off {
            return button;
        }
        button
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| go(app, tx, to))
    };
    let top = row()
        .key("pull-stop-top")
        .gap(6.0)
        .items_center()
        .child(which(look, main, shown, count))
        .child(arrow(
            "pull-stop-back",
            "Previous stop",
            &icons::CHEVRON_UP,
            at == 0,
            back,
        ))
        .child(arrow(
            "pull-stop-next",
            "Next stop",
            &icons::CHEVRON_DOWN,
            at + 1 >= count,
            next,
        ))
        .children((wide >= TINY_WIDE).then(|| keycap(look, "J")))
        .children((wide >= TINY_WIDE).then(|| keycap(look, "K")));
    let words =
        |key: String, words: &str| crate::pull_media_view::pulled(look, main, detail, key, words);
    let mut view = col().gap(10.0).child(top);
    if wide < NARROW && shown.rail_open {
        let list = stops(look, main, guide, at);
        view = view.child(col().key("pull-rail").gap(2.0).children(list));
    }
    let mut told = col()
        .key("pull-stop-told")
        .gap(8.0)
        .max_w(READABLE)
        .child(heading(look, &stop.title).key("pull-stop-title"));
    if !stop.summary.trim().is_empty() {
        told = told.child(words(format!("pull-stop-summary:{at}"), &stop.summary));
    }
    view = view.child(told);
    if let Some(attention) = &stop.attention {
        view = view.child(
            card(look)
                .key("pull-stop-attention")
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(icon(&icons::EYE, 14.0).color(look.waiting))
                        .child(
                            text(pull_guide::attention_words(&attention.kind))
                                .font(SMALL_MEDIUM)
                                .color(look.waiting),
                        ),
                )
                .child(words(format!("pull-stop-look:{at}"), &attention.note)),
        );
    }
    let diff = detail.capabilities.diff;
    for (index, excerpt) in stop.excerpts.iter().enumerate() {
        let mut block = col().key(format!("pull-excerpt-block:{index}")).gap(4.0);
        if !excerpt.caption.trim().is_empty() {
            block = block.child(said(excerpt.caption.clone(), look.muted));
        }
        if diff {
            let code = crate::pull_guide_lines_view::excerpt;
            block = block.child(code(app, main, dark, stop, excerpt, (at, index)));
        } else {
            let old = if excerpt.side == "old" {
                ", before"
            } else {
                ""
            };
            let lines = format!(
                "{} · lines {}–{}{old}",
                excerpt.path, excerpt.start, excerpt.end
            );
            block = block.child(said(lines, look.text));
        }
        view = view.child(block);
    }
    let beside = wide >= NOTES_BESIDE && !stop.notes.is_empty();
    if !beside {
        view = view.children(notes(look, stop, at, &words));
    }
    let others: Vec<_> = pull_guide::other_files(stop).collect();
    if !others.is_empty() {
        let title = if stop.excerpts.is_empty() {
            "Files in this stop"
        } else {
            "Also in this stop"
        };
        view = view.child(
            text(title)
                .font(TINY_MEDIUM)
                .color(look.muted)
                .key("pull-also"),
        );
        let rows = others.into_iter().enumerate().map(|(index, file)| {
            let block = if diff {
                let tiny = wide < TINY_WIDE;
                crate::pull_guide_lines_view::file(app, main, dark, file, (at, index), tiny)
            } else {
                let mut told = col()
                    .key(format!("pull-also-block:{index}"))
                    .px(10.0)
                    .py(6.0);
                told = told.child(said(file.path.clone(), look.text));
                told.children(file.note.clone().map(|note| said(note, look.muted)))
            };
            if index == 0 {
                block
            } else {
                block.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            }
        });
        view = view.child(
            col()
                .key("pull-also-list")
                .radius(8.0)
                .border(1.0, look.line)
                .clip_rounded(8.0)
                .children(rows),
        );
    }
    if !stop.questions.is_empty() {
        view = view.child(
            text("Questions to consider")
                .font(TINY_MEDIUM)
                .color(look.muted)
                .key("pull-questions"),
        );
    }
    if let Some(page) = main.pull_key() {
        for (index, question) in stop.questions.iter().enumerate() {
            let key = format!("pull-question:{index}");
            view = view.child(asking(look, key, &page, stop, at, question));
        }
        view = view.child(asking(look, "pull-stop-ask".into(), &page, stop, at, ""));
    }
    let foot = match guide.stops.get(at + 1) {
        Some(after) => Some(
            Button::new(format!("Next: {}", after.title))
                .variant(Variant::Default)
                .size(Size::Xs)
                .trailing(&icons::ARROW_RIGHT)
                .build(look.paint())
                .on_press(move |app: &mut App, tx: &mut Tx| go(app, tx, next))
                .key("pull-stop-on"),
        ),
        None => may_review(main, detail).then(|| {
            Button::new("Finish review")
                .variant(Variant::Default)
                .size(Size::Xs)
                .icon(&icons::MESSAGE_SQUARE)
                .build(look.paint())
                .on_press(|app: &mut App| act(app, Main::finish_pull_guide))
                .key("pull-stop-finish")
        }),
    };
    // Under a line, at the right.
    let view = view.child(
        row()
            .key("pull-stop-foot")
            .pt(12.0)
            .justify_end()
            .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
            .children(foot),
    );
    let noted = beside.then(|| {
        col()
            .key("pull-notes-beside")
            .w(320.0)
            // In sight while the stop is scrolled (`sticky top-4`).
            .sticky_top(16.0)
            .children(notes(look, stop, at, &words))
    });
    // The same with and without the column of notes, as above.
    row()
        .gap(32.0)
        .items_start()
        .child(view.key("pull-stop-main").grow(1.0).min_w(0.0))
        .children(noted)
}

fn may_review(main: &Main, detail: &Detail) -> bool {
    let theirs = &detail.viewer_permissions.verdicts;
    main.pull_may_write() && { detail.capabilities.review.verdicts.iter() }
        .any(|one| theirs.contains(one))
}
