//! The Guide tab of a pull request's page (`PullRequestGuideTab`, `GuideTour`, `GuideStop`,
//! `GuideRail`).

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::diff::LineKind;
use rune_kit::{Button, ButtonVariant};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_guide::{self, Answer, Excerpt, Guide, Stop};

use crate::app::pull_guide::Page;
use crate::app::{App, Main};
use crate::git_actions::pull::{card, heading, quiet};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};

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
    variant: ButtonVariant,
    off: bool,
    run: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(variant)
        .disabled(off)
        .on_press(move |app: &mut App| act(app, &run))
        .build(&look.kit)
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
            ButtonVariant::Neutral,
            running,
            move |main| main.write_pull_guide(&page),
        );
        row().key("pull-guide-ask").child(write)
    })
}

fn said(words: impl Into<String>, color: rune::Color) -> El {
    text(words.into()).font(SMALL).color(color).wrap()
}

pub(crate) fn tab(look: &Look, main: &Main, detail: &Detail) -> El {
    let Some(page) = main.pull_guide() else {
        return body().child(quiet(look, "Loading…".to_owned()));
    };
    let answer = page.answer.as_ref();
    match answer.and_then(|answer| answer.guide.as_ref().map(|guide| (answer, guide))) {
        Some((answer, guide)) => tour(look, main, page, answer, guide, detail),
        None if answer.is_none() && page.reading() => {
            body().child(quiet(look, "Loading…".to_owned()))
        }
        None => none(look, main, page),
    }
}

fn body() -> El {
    col()
        .key("pull-guide")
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
    body()
        .child(heading(look, title).key("pull-guide-title"))
        .child(said(words, look.muted).key("pull-guide-said"))
        .children(write(look, main, running, asked))
        .children(
            failure
                .filter(|_| !running)
                .map(|why| said(why, look.muted).key("pull-guide-why")),
        )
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
        .map(|why| said(why, look.muted).key("pull-guide-why"));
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

fn tour(
    look: &Look,
    main: &Main,
    page: &Page,
    answer: &Answer,
    guide: &Guide,
    detail: &Detail,
) -> El {
    let progress = main.pull_guide_progress();
    let count = guide.stops.len();
    let at = progress.position.min(count.saturating_sub(1));
    let read = text(format!("{} of {count} read", progress.seen.len()))
        .font(TINY)
        .color(look.muted);
    let rail = guide.stops.iter().enumerate().map(|(index, stop)| {
        let on = index == at;
        let seen = progress.seen.contains(&index);
        let mut under = pull_guide::subline(stop);
        if stop.attention.is_some() {
            under = format!("Look closely · {under}");
        }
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
            .child(text(under).font(TINY).color(look.muted));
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
            .on_press(move |app: &mut App| act(app, |main| main.choose_pull_stop(index)))
            .child(col().w(16.0).items_center().child(number))
            .child(words);
        if on { line.fill(look.hover) } else { line }
    });
    let stop = guide.stops.get(at);
    let empty = (stop.is_none()).then(|| quiet(look, "This change has no files to tour.".into()));
    // By key: the banner comes and goes above what is read.
    // "J" and "K" walk the tour, as in the web app.
    body()
        .focusable(true)
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let Key::Text(typed) = &event.key else {
                return false;
            };
            let mods = event.mods;
            let forward = match typed.as_str() {
                "j" => true,
                "k" => false,
                _ => return false,
            };
            if mods.cmd || mods.ctrl || mods.alt || mods.shift {
                return false;
            }
            let to = pull_guide::step(at, forward, count);
            act(app, |main| main.choose_pull_stop(to));
            true
        })
        .children(banner(look, main, page, answer))
        .children(
            page.error
                .clone()
                .map(|error| said(error, look.failed).key("pull-guide-error")),
        )
        .child(col().key("pull-rail").gap(2.0).child(read).children(rail))
        .children(stop.map(|stop| {
            one_stop(look, main, stop, at, guide, detail).key(format!("pull-guide-stop:{at}"))
        }))
        .children(empty)
}

fn path_button(look: &Look, key: String, words: String, path: &str) -> El {
    let path = path.to_owned();
    row().child(button(
        look,
        &key,
        &words,
        ButtonVariant::Ghost,
        false,
        move |main| main.open_pull_path(&path),
    ))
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
        .on_press(move |app: &mut App| {
            act(app, |main| main.ask_about_stop(&page, &stop, at, &question));
        })
        .child(icon(&icons::QUESTION, 14.0).color(look.muted))
        .child(col().min_w(0.0).child(said(words, look.text)));
    // Only as wide as its words, as in the web app.
    let line = if whole { line } else { line.fill(look.hover) };
    row().child(line)
}

/// Lines of an excerpt drawn at most; the file has the rest.
const MOST_LINES: usize = 200;

/// The code of an excerpt, as the diff has it.
fn quoted(look: &Look, main: &Main, stop: &Stop, excerpt: &Excerpt, at: usize) -> El {
    let key = format!("pull-excerpt-code:{at}");
    let Some(lines) = main.guide_excerpt(stop, excerpt) else {
        let code = main.pull_code();
        let words = match code {
            Some(code) if code.error().is_some() => {
                "The diff could not be loaded, so excerpts are missing.".to_owned()
            }
            Some(code) if !code.loading() && !code.asking() => {
                "These lines are not in the loaded diff.".to_owned()
            }
            _ => format!("Loading {}...", excerpt.path),
        };
        return said(words, look.muted).key(key);
    };
    let more = lines.len().saturating_sub(MOST_LINES);
    let number = |line: Option<u64>| {
        let words = line.map(|line| line.to_string()).unwrap_or_default();
        el().w(34.0)
            .child(text(words).font(look.code_font).color(look.faint))
    };
    // The numbers and the letters stay where they are while a long line is read by scrolling
    // sideways, as in the web app.
    let letters = { lines.iter().take(MOST_LINES) }
        .map(|line| line.markers.len())
        .max()
        .unwrap_or_default();
    let (gutter, drawn): (Vec<El>, Vec<El>) = lines
        .into_iter()
        .take(MOST_LINES)
        .map(|line| {
            let (sign, ink) = match line.kind {
                LineKind::Added => ("+", Some(look.added)),
                LineKind::Removed => ("-", Some(look.removed)),
                LineKind::Context => (" ", None),
            };
            let code = format!("{sign} {}", line.text);
            let mut beside = row()
                .pl(8.0)
                .gap(6.0)
                .child(number(line.old))
                .child(number(line.new));
            if letters > 0 {
                let wide = 14.0 * f32::from(u8::try_from(letters).unwrap_or(u8::MAX));
                let marks = text(line.markers.join(" "))
                    .font(TINY_MEDIUM)
                    .color(look.title);
                beside = beside.child(el().w(wide).child(marks));
            }
            let drawn = row()
                .px(6.0)
                .label(code.clone())
                .child(text(code).font(look.code_font).color(look.text));
            match ink {
                Some(ink) => (beside.fill(ink.alpha(0.12)), drawn.fill(ink.alpha(0.12))),
                None => (beside, drawn),
            }
        })
        .unzip();
    // The fills are as wide as the longest line.
    let scrolled = row()
        .key("pull-excerpt-scroll")
        .grow(1.0)
        .min_w(0.0)
        .scroll_x()
        .child(col().grow(1.0).children(drawn));
    col()
        .key(key)
        .radius(8.0)
        .border(1.0, look.line)
        .py(4.0)
        .clip_rounded(8.0)
        .child(row().child(col().children(gutter)).child(scrolled))
        .children((more > 0).then(|| {
            let words = format!("{more} more lines: open the file to read them.");
            row().px(8.0).child(said(words, look.muted))
        }))
}

fn one_stop(
    look: &Look,
    main: &Main,
    stop: &Stop,
    at: usize,
    guide: &Guide,
    detail: &Detail,
) -> El {
    let count = guide.stops.len();
    let step = |forward| pull_guide::step(at, forward, count);
    let (back, next) = (step(false), step(true));
    let top = row()
        .key("pull-stop-top")
        .gap(8.0)
        .items_center()
        .child(
            text(format!("Stop {} of {count}", at + 1))
                .font(TINY)
                .color(look.muted)
                .grow(1.0),
        )
        .child(button(
            look,
            "pull-stop-back",
            "Previous stop",
            ButtonVariant::Ghost,
            at == 0,
            move |main| main.choose_pull_stop(back),
        ))
        .child(button(
            look,
            "pull-stop-next",
            "Next stop",
            ButtonVariant::Ghost,
            at + 1 >= count,
            move |main| main.choose_pull_stop(next),
        ));
    let words =
        |key: String, words: &str| crate::pull_media_view::pulled(look, main, detail, key, words);
    let mut view = col()
        .gap(10.0)
        .child(top)
        .child(heading(look, &stop.title).key("pull-stop-title"));
    if !stop.summary.trim().is_empty() {
        view = view.child(words(format!("pull-stop-summary:{at}"), &stop.summary));
    }
    if let Some(attention) = &stop.attention {
        view = view.child(
            card(look)
                .key("pull-stop-attention")
                .child(
                    text(pull_guide::attention_words(&attention.kind))
                        .font(SMALL_MEDIUM)
                        .color(look.waiting),
                )
                .child(words(format!("pull-stop-look:{at}"), &attention.note)),
        );
    }
    let diff = detail.capabilities.diff;
    for (index, excerpt) in stop.excerpts.iter().enumerate() {
        let old = if excerpt.side == "old" {
            ", before"
        } else {
            ""
        };
        let lines = format!(
            "{} · lines {}–{}{old}",
            excerpt.path, excerpt.start, excerpt.end
        );
        let key = format!("pull-excerpt:{index}");
        let mut block = col().key(format!("pull-excerpt-block:{index}")).gap(2.0);
        block = if diff {
            block.child(path_button(look, key, lines, &excerpt.path))
        } else {
            block.child(said(lines, look.text))
        };
        if !excerpt.caption.trim().is_empty() {
            block = block.child(said(excerpt.caption.clone(), look.muted));
        }
        if diff {
            block = block.child(quoted(look, main, stop, excerpt, index));
        }
        view = view.child(block);
    }
    for (index, note) in stop.notes.iter().enumerate() {
        view = view.child(
            col()
                .key(format!("pull-note:{index}"))
                .gap(2.0)
                .child(
                    text(format!(
                        "{} · {}:{} — {}",
                        pull_guide::marker(index),
                        note.path,
                        note.line,
                        note.title
                    ))
                    .font(SMALL_MEDIUM)
                    .color(look.title)
                    .wrap(),
                )
                .child(words(format!("pull-note-body:{at}:{index}"), &note.body)),
        );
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
        for (index, file) in others.into_iter().enumerate() {
            let key = format!("pull-also:{index}");
            let mut block = col().key(format!("pull-also-block:{index}")).gap(2.0);
            block = if diff {
                block.child(path_button(look, key, file.path.clone(), &file.path))
            } else {
                block.child(said(file.path.clone(), look.text))
            };
            if let Some(note) = &file.note {
                block = block.child(said(note.clone(), look.muted));
            }
            view = view.child(block);
        }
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
        Some(after) => Some(button(
            look,
            "pull-stop-on",
            &format!("Next: {}", after.title),
            ButtonVariant::Contrast,
            false,
            move |main| main.choose_pull_stop(next),
        )),
        None => may_review(main, detail).then(|| {
            button(
                look,
                "pull-stop-finish",
                "Finish review",
                ButtonVariant::Contrast,
                false,
                Main::finish_pull_guide,
            )
        }),
    };
    view.children(foot.map(|foot| row().key("pull-stop-foot").child(foot)))
}

fn may_review(main: &Main, detail: &Detail) -> bool {
    let theirs = &detail.viewer_permissions.verdicts;
    main.pull_may_write() && { detail.capabilities.review.verdicts.iter() }
        .any(|one| theirs.contains(one))
}
