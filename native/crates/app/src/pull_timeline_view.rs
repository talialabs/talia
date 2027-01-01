//! The Timeline tab of a pull request's page: its life, with what was said in between.

use rune::{El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::issues::Actor;
use talia_native_client::pull_review::{host_label, term};
use talia_native_client::pull_talk::Item;
use talia_native_client::pull_talk_order;
use talia_native_client::pull_timeline::{self as timeline, Entry, Kind, Outcome, Thread};
use talia_native_client::time::{Millis, age, millis};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::pull_code::{Code, Tab};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pane_view;

/// With this many rows or fewer, their text is open from the start.
const OPEN_UP_TO: usize = 3;

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

pub fn tab(app: &App, main: &Main, dark: bool, detail: &Detail) -> El {
    let look = app.look(dark);
    let body = col().key("pull-timeline-rows").w_full().px(16.0).py(10.0);
    let body = match main.pull_timeline_rows() {
        Some(rows) => body
            .children(drawn(look, main, detail, &rows, app.now))
            .children(crate::pull_talk_view::gone(look, main)),
        None => body.child(unread(look, main)),
    };
    let failed = main.pull_page().and_then(|page| {
        let old = main.pull_timeline_rows().is_some();
        page.said_error.as_deref().filter(|_| old)
    });
    col()
        .key("pull-timeline")
        .grow(1.0)
        .min_h(0.0)
        .child(
            row()
                .key("pull-timeline-bar")
                .h(34.0)
                .px(12.0)
                .items_center()
                .gap(8.0)
                .children(
                    main.pull_timeline_counts()
                        .map(|counts| counted(look, counts)),
                )
                .child(el().key("pull-timeline-room").grow(1.0))
                .child(
                    order(look, !main.pull_timeline.oldest_first, "activity")
                        .key("pull-timeline-order")
                        .on_press(|app: &mut App, tx: &mut Tx| {
                            let Some(main) = app.main_mut() else { return };
                            main.toggle_pull_timeline_order();
                            // Turned round, it is read from its start.
                            tx.scroll_to_y(crate::pull_head_view::scrolled(main, SCROLL), 0.0);
                        }),
                ),
        )
        .children(failed.map(|error| failure(look, error)))
        .child(kept(main, body))
}

/// The button that turns a list round. It says how the list stands now, and to a screen reader what a
/// press does. One for the timeline and the conversation.
pub(crate) fn order(look: &Look, newest: bool, what: &str) -> El {
    let (now, then) = match newest {
        true => ("Newest first", "oldest"),
        false => ("Oldest first", "newest"),
    };
    Button::new(now)
        .icon(&icons::SORT)
        .size(Size::Xs)
        .variant(Variant::GhostMuted)
        .build(look.paint())
        .label(format!("Show {then} {what} first"))
}

fn many(count: u64, one: &str) -> String {
    let many = if count == 1 { "" } else { "s" };
    format!("{count} {one}{many}")
}

/// How many comments and commits there are.
fn counted(look: &Look, (comments, commits): (u64, u64)) -> El {
    let count = |key: &'static str, sign, count: u64, one: &str| {
        row()
            .key(key)
            .role("img")
            .label(many(count, one))
            .gap(4.0)
            .items_center()
            .child(icon(sign, 12.0).color(look.muted))
            .child(text(count.to_string()).font(TINY).color(look.muted))
    };
    row()
        .key("pull-timeline-counts")
        .gap(10.0)
        .items_center()
        .child(count(
            "pull-timeline-comments",
            &icons::MESSAGE_SQUARE,
            comments,
            "comment",
        ))
        .child(count(
            "pull-timeline-commits",
            &icons::COMMIT,
            commits,
            "commit",
        ))
}

/// The key of what is scrolled.
const SCROLL: &str = "pull-timeline-scroll";

/// The rows in what scrolls them, which is where it was left when the tab comes back.
fn kept(main: &Main, body: El) -> El {
    let pane = main.pane();
    let key = crate::pull_head_view::scrolled(main, SCROLL);
    let scroller = col()
        .key(SCROLL)
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // What is read or written stays put when something newer arrives above it.
        .scroll_anchor()
        .on_mount(move |app: &mut App, tx: &mut Tx| {
            pane_view::act_in(app, pane, |app| {
                if let Some(down) = app.main_mut().and_then(Main::return_to_pull_timeline) {
                    tx.scroll_to_y(key.clone(), down);
                }
            });
        })
        .child(body);
    crate::pull_head_view::folds(main, Tab::Timeline, SCROLL, scroller)
}

fn failure(look: &Look, error: &str) -> El {
    row()
        .key("pull-timeline-failed")
        .px(16.0)
        .gap(8.0)
        .items_center()
        .child(
            text(error.to_owned())
                .font(TINY)
                .color(look.failed)
                .wrap()
                .grow(1.0)
                .min_w(0.0)
                .role("alert"),
        )
        .child(
            Button::new("Retry")
                .size(Size::Compact)
                .variant(Variant::Outline)
                .build(look.paint())
                .key("pull-timeline-again")
                .on_press(|app: &mut App| act(app, Main::refresh_pull)),
        )
}

/// What stands there until the activity has been read.
fn unread(look: &Look, main: &Main) -> El {
    let error = main.pull_page().and_then(|page| page.said_error.as_deref());
    match error {
        Some(error) => failure(look, error),
        None => text("Loading timeline…").font(SMALL).color(look.muted),
    }
}

fn drawn(look: &Look, main: &Main, detail: &Detail, rows: &[Entry], now: Millis) -> Vec<El> {
    let newest = timeline::newest_commit(rows);
    let by_default = rows.len() <= OPEN_UP_TO;
    let oldest_first = main.pull_timeline.oldest_first;
    let seen = main.pull_timeline_seen();
    let divider = timeline::divider(rows, !oldest_first, seen);
    let mut drawn = Vec::new();
    for (index, entry) in rows.iter().enumerate() {
        if divider == Some(index)
            && let Some(seen) = seen
        {
            drawn.push(new_since(look, &ago(seen, now)));
        }
        let at = millis(&entry.at).map_or_else(String::new, |at| ago(at, now));
        let at = (at, timeline::full_date(&entry.at));
        let stale = timeline::stale(&entry.at, newest);
        drawn.push(one(look, main, detail, entry, &at, stale, by_default));
    }
    drawn
}

fn ago(then: Millis, now: Millis) -> String {
    match age(then, now).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

fn new_since(look: &Look, when: &str) -> El {
    let rule = |key: &'static str| el().key(key).grow(1.0).h(1.0).fill(look.link.alpha(0.4));
    row()
        .key("pull-timeline-new")
        .w_full()
        .py(6.0)
        .gap(8.0)
        .items_center()
        .label(format!("New since you looked {when}"))
        .child(rule("pull-timeline-new-before"))
        .child(
            text("New since you looked")
                .font(TINY_MEDIUM)
                .color(look.link),
        )
        .child(text(when.to_owned()).font(TINY).color(look.muted))
        .child(rule("pull-timeline-new-after"))
}

/// How long ago a row was, and its whole date.
type When = (String, String);

/// Who did it: the first letter for the picture, as everywhere in the app, and the name.
fn who(look: &Look, login: &str) -> El {
    let actor = Actor {
        login: login.to_owned(),
        name: None,
    };
    row()
        .key("who")
        .gap(5.0)
        .items_center()
        .child(crate::issues_view::avatar(look, &actor))
        .child(strong(look, "name", login))
}

fn name(login: Option<&str>) -> &str {
    login.unwrap_or("ghost")
}

/// The line of a row: its sign, its words and how long ago it was.
fn line(look: &Look, sign: &'static Icon, color: rune::Color, words: Vec<El>, at: &When) -> El {
    row()
        .key("pull-timeline-line")
        .w_full()
        .min_h(26.0)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 14.0).color(color))
        .child(
            row()
                .key("pull-timeline-words")
                .grow(1.0)
                .min_w(0.0)
                .flex_wrap()
                .gap(5.0)
                .items_center()
                .children(words),
        )
        .child(
            text(at.0.clone())
                .key("pull-timeline-when")
                .font(TINY)
                .color(look.faint)
                .help(at.1.clone()),
        )
}

fn strong(look: &Look, key: &str, words: &str) -> El {
    text(words.to_owned())
        .key(key.to_owned())
        .font(SMALL_MEDIUM)
        .color(look.title)
}

fn quiet(look: &Look, key: &str, words: &str) -> El {
    text(words.to_owned())
        .key(key.to_owned())
        .font(SMALL)
        .color(look.muted)
}

/// A text under a row: one quiet line until opened.
fn body(look: &Look, row_key: &str, body: &str, open: bool, what: &str) -> El {
    let label = if open {
        format!("Hide {what}")
    } else {
        format!("Show {what}")
    };
    let peek = if open {
        String::new()
    } else {
        timeline::preview(body)
    };
    let row_key = row_key.to_owned();
    row()
        .key(format!("pull-timeline-toggle:{row_key}"))
        .role("button")
        .focusable(true)
        .expanded(open)
        .label(label)
        .w_full()
        .min_h(22.0)
        .gap(4.0)
        .items_center()
        .radius(values::CHIP)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            act(app, |main| main.set_pull_timeline_open(&row_key, !open));
        })
        .child(
            text(peek)
                .key("pull-timeline-peek")
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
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
}

fn under(row: El, children: Vec<El>) -> El {
    if children.is_empty() {
        return row;
    }
    row.child(
        col()
            .key("pull-timeline-under")
            .w_full()
            .pl(22.0)
            .gap(4.0)
            .children(children),
    )
}

fn one(
    look: &Look,
    main: &Main,
    detail: &Detail,
    entry: &Entry,
    at: &When,
    stale: bool,
    by_default: bool,
) -> El {
    let key = entry.key();
    let frame = col().key(key.clone()).w_full().pb(8.0).gap(2.0);
    let term = term(&detail.provider);
    let capitalized = || {
        let mut letters = term.chars();
        let first = letters.next().map(|first| first.to_uppercase().collect());
        first.map_or_else(String::new, |first: String| first + letters.as_str())
    };
    match &entry.kind {
        Kind::Opened { actor } => {
            let row = frame.child(line(
                look,
                &icons::PULL_REQUEST,
                look.muted,
                vec![
                    who(look, name(actor.as_deref())),
                    quiet(look, "did", &format!("opened this {term}")),
                ],
                at,
            ));
            // With more rows the description is not offered here: the Summary tab has it.
            let words = by_default
                .then(|| timeline::visible_body(&detail.body))
                .flatten();
            let Some(words) = words else { return row };
            let open = main.pull_timeline_open(&key, true);
            let mut below = vec![body(look, &key, &words, open, "description")];
            if open {
                below.push(crate::pull_media_view::pulled(
                    look,
                    main,
                    detail,
                    "pull-timeline-description".into(),
                    &words,
                ));
            }
            under(row, below)
        }
        Kind::Merged => frame.child(line(
            look,
            &icons::MERGE,
            look.claude,
            vec![strong(look, "did", &format!("{} merged", capitalized()))],
            at,
        )),
        Kind::Closed => frame.child(line(
            look,
            &icons::CIRCLE_SLASH,
            look.failed,
            vec![strong(look, "did", &format!("{} closed", capitalized()))],
            at,
        )),
        Kind::Requested {
            actor,
            reviewers,
            again,
        } => {
            let did = if *again {
                "re-requested review from"
            } else {
                "requested review from"
            };
            frame.child(line(
                look,
                &icons::USER_PLUS,
                look.muted,
                vec![
                    who(look, name(actor.as_deref())),
                    quiet(look, "did", did),
                    strong(look, "whom", &reviewers.join(", ")),
                ],
                at,
            ))
        }
        Kind::Commit {
            headline,
            author,
            checks,
            lines,
        } => commit(
            look,
            detail,
            frame,
            entry,
            at,
            headline,
            author.as_deref(),
            checks.as_ref(),
            *lines,
        ),
        Kind::Comments { items, authors } => {
            // One more row does not fold what is being written in.
            let writing = main.pull_rewriting().is_some_and(|(id, _)| {
                let mut held = items.iter().filter_map(|item| item_at(main, *item));
                held.any(|item| pull_talk_order::id(item) == id)
            });
            let open = main.pull_timeline_open(&key, by_default || writing);
            let row = frame.child(comments(look, &key, items.len(), authors, at, open));
            let said = items.iter().filter(|_| open);
            let said = said.filter_map(|item| said_at(look, main, detail, *item));
            under(row, said.collect())
        }
        Kind::Talk { item } => {
            let Some(Item::Thread(thread)) = item_at(main, *item) else {
                return frame;
            };
            let by = { thread.comments.first() }.map_or("ghost", |one| one.author.as_str());
            let (sign, did) = if thread.path.is_some() {
                (&icons::CODE, "commented on the code")
            } else {
                (&icons::MESSAGE_SQUARE, "started a conversation")
            };
            let mut words = vec![who(look, by), quiet(look, "did", did)];
            let replies = thread.count.saturating_sub(1);
            if replies > 0 {
                let count = if replies == 1 {
                    "1 reply".to_owned()
                } else {
                    format!("{replies} replies")
                };
                words.push(text(count).key("replies").font(TINY).color(look.muted));
            }
            let row = frame.child(line(look, sign, look.muted, words, at));
            under(
                row,
                said_at(look, main, detail, *item).into_iter().collect(),
            )
        }
        Kind::Review {
            author,
            body: said,
            url,
            outcome,
            threads,
        } => {
            let (sign, color) = match outcome {
                Outcome::Approved => (&icons::CIRCLE_CHECK, look.done),
                Outcome::ChangesRequested => (&icons::ERROR, look.failed),
                Outcome::Dismissed => (&icons::CIRCLE_DOT, look.muted),
            };
            let mut words = vec![
                who(look, name(author.as_deref())),
                quiet(look, "did", outcome.verb()),
            ];
            if stale {
                // The web app says this on hover.
                words.push(
                    text(outcome.stale_words())
                        .key("stale")
                        .font(TINY)
                        .color(look.faint),
                );
            }
            let color = if stale { look.faint } else { color };
            let row = frame.child(line(look, sign, color, words, at));
            let mut below = Vec::new();
            if let Some(said) = timeline::visible_body(said) {
                let open = main.pull_timeline_open(&key, by_default);
                below.push(body(look, &key, &said, open, "review text"));
                if open {
                    let name = format!("pull-timeline-said:{}", entry.id);
                    below.push(crate::pull_media_view::pulled(
                        look, main, detail, name, &said,
                    ));
                }
            }
            below.extend(crate::pull_ask_view::chat_review(
                look,
                main,
                detail,
                &entry.id,
                name(author.as_deref()),
                said,
            ));
            if let Some(first) = threads.first() {
                below.push(lines(look, detail, &entry.id, first, threads));
            }
            if let Some(url) = url.as_ref().filter(|url| url.starts_with("https://")) {
                below.push(on_host(look, detail, &entry.id, url.clone()));
            }
            under(row, below)
        }
    }
}

fn item_at(main: &Main, index: usize) -> Option<&Item> {
    main.pull_page()?.talk.as_ref()?.items.get(index)
}

/// A comment or a conversation as the Summary tab has it, with its reactions, "Resolve" and the
/// field for an answer.
fn said_at(look: &Look, main: &Main, detail: &Detail, index: usize) -> Option<El> {
    let item = item_at(main, index)?;
    let shown = crate::pull_talk_view::item(look, main, detail, item, index);
    let id = match pull_talk_order::id(item) {
        "" => index.to_string(),
        id => id.to_owned(),
    };
    Some(
        // By what it is of: a new comment gives the others another place, and a field in one stays.
        col()
            .key(format!("pull-timeline-item:{id}"))
            .py(4.0)
            .child(shown),
    )
}

/// The line of comments that followed each other, which opens them.
fn comments(look: &Look, key: &str, count: usize, authors: &[String], at: &When, open: bool) -> El {
    let count = many(count as u64, "comment");
    let by = match authors {
        [_] => None,
        all => Some(format!("{} authors", all.len())),
    };
    let mut words = vec![
        who(look, authors.first().map_or("ghost", String::as_str)),
        strong(look, "count", &count),
    ];
    words.extend(by.as_ref().map(|by| quiet(look, "authors", by)));
    let label = [Some(count), by].into_iter().flatten();
    let label = label.collect::<Vec<_>>().join(", ");
    let row_key = key.to_owned();
    line(look, &icons::MESSAGE_SQUARE, look.muted, words, at)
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
        .key(format!("pull-timeline-comments:{key}"))
        .role("button")
        .focusable(true)
        .expanded(open)
        .label(label)
        .radius(values::CHIP)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            act(app, |main| main.set_pull_timeline_open(&row_key, !open));
        })
}

#[allow(clippy::too_many_arguments)]
fn commit(
    look: &Look,
    detail: &Detail,
    frame: El,
    entry: &Entry,
    at: &When,
    headline: &str,
    author: Option<&str>,
    checks: Option<&timeline::Checks>,
    lines: Option<(u64, u64)>,
) -> El {
    let headline = if headline.is_empty() {
        "Untitled commit"
    } else {
        headline
    };
    let short: String = entry.id.chars().take(7).collect();
    let mut words = Vec::new();
    words.extend(author.map(|author| who(look, author)));
    words.push(
        text(headline.to_owned())
            .key("headline")
            .font(SMALL)
            .color(look.text)
            .wrap(),
    );
    words.push(text(short).key("sha").font(TINY).color(look.muted));
    words.extend(checks.map(|checks| {
        let (color, how) = match checks.state.as_str() {
            "passing" => (look.done, "checks passed"),
            "failing" => (look.failed, "checks, some failing"),
            _ => (look.waiting, "checks, some still running"),
        };
        let count = format!("{}/{}", checks.passed, checks.total);
        text(count.clone())
            .key("checks")
            .font(TINY_MEDIUM)
            .color(color)
            .label(format!("{count} {how}"))
    }));
    let sized = lines.and_then(|(more, less)| crate::diff_stat::any_lines(look, more, less));
    words.extend(sized.map(|sized| sized.key("lines")));
    let line = line(look, &icons::COMMIT, look.muted, words, at);
    if !detail.capabilities.diff {
        return frame.child(line);
    }
    let oid = entry.id.clone();
    frame.child(
        line.role("button")
            .focusable(true)
            .label(format!("View commit {oid}"))
            .radius(values::CHIP)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                let oid = oid.clone();
                act(app, |main| main.open_pull_commit(oid));
            }),
    )
}

/// The line threads a review opened: the first one's place, how many and whether any waits.
fn lines(look: &Look, detail: &Detail, id: &str, first: &Thread, threads: &[Thread]) -> El {
    let place = match first.line {
        Some(line) => format!("{}:{line}", first.path),
        None => first.path.clone(),
    };
    let count = threads.len();
    let count = if count == 1 {
        "1 thread".to_owned()
    } else {
        format!("{count} threads")
    };
    let (state, color) = if threads.iter().any(|thread| !thread.resolved) {
        ("Unresolved", look.waiting)
    } else {
        ("Resolved", look.done)
    };
    let row = row()
        .key(format!("pull-timeline-lines:{id}"))
        .w_full()
        .min_h(24.0)
        .gap(8.0)
        .items_center()
        .radius(values::CHIP)
        .child(
            text(place.clone())
                .key("place")
                .font(TINY)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .child(text(count).key("count").font(TINY).color(look.muted))
        .child(el().key("room").grow(1.0))
        .child(text(state).key("state").font(TINY_MEDIUM).color(color));
    if !detail.capabilities.diff {
        return row;
    }
    let path = first.path.clone();
    row.role("button")
        .focusable(true)
        .label(format!("Open {place} in Code"))
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            act(app, |main| {
                main.open_pull_path(&path);
                let files = main.pull_code().map_or(&[][..], Code::files);
                if let Some(at) = files.iter().position(|file| file.path == path) {
                    main.pick_pull_file(at, tx);
                }
            });
        })
}

fn on_host(look: &Look, detail: &Detail, id: &str, url: String) -> El {
    let words = format!("Open review on {}", host_label(&[], "", &detail.provider));
    Button::new(words)
        .size(Size::Compact)
        .variant(Variant::GhostMuted)
        .icon(&icons::EXTERNAL)
        .icon_size(12.0)
        .build(look.paint())
        .key(format!("pull-timeline-host:{id}"))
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
}
