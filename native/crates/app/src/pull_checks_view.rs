//! The top of a pull request's page: whether it can be merged, one row per thing that decides
//! it — checks, reviews, conflicts — each folded until it is pressed
//! (`PullRequestReadinessCard`). The merge button under them is `git_actions::pull`'s.

use rune::{Align, El, Side, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Spinner};
use talia_native_client::commits::pulls::{Check, Detail, method_words};
use talia_native_client::pull_branch;
use talia_native_client::pull_checks;
use talia_native_client::pull_reviews::Reviewer;

use crate::app::commits::pulls::Page;
use crate::app::notices::Notice;
use crate::app::pull_checks::{Part, Run};
use crate::app::{App, Main};
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY};
use crate::opened::opened;
use crate::{icons, pane_view};

/// A row and, where it is open, what it holds.
struct Shown {
    part: Part,
    key: &'static str,
    /// What a screen reader calls the row, before what it says.
    name: &'static str,
    sign: El,
    label: String,
    meta: Option<String>,
}

fn part(look: &Look, page: &str, open: bool, shown: Shown, body: impl FnOnce() -> El) -> El {
    let Shown {
        part,
        key,
        name,
        sign,
        label,
        meta,
    } = shown;
    let said = match &meta {
        Some(meta) => format!("{name}: {label}, {meta}"),
        None => format!("{name}: {label}"),
    };
    let chevron = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let page = page.to_owned();
    let head = row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(said)
        .expanded(open)
        .min_h(28.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(sign)
        .child(
            text(label)
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(meta.map(|meta| text(meta).font(TINY).color(look.muted)))
        .child(icon(chevron, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_pull_part(&page, part);
            }
        })
        .press_on_return();
    col()
        .key(format!("{key}-part"))
        .child(head)
        .children(open.then(|| body().pl(22.0).pt(4.0).pb(4.0)))
}

fn sign(shape: &'static rune::Icon, color: rune::Color) -> El {
    icon(shape, 14.0).color(color)
}

fn spinner(look: &Look) -> El {
    Spinner::new()
        .size(14.0)
        .color(look.waiting)
        .build(&look.kit)
}

fn line(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(TINY).color(look.muted).wrap()
}

/// The card with its rows; what is done about them is added below by the caller.
pub(crate) fn card(look: &Look, main: &Main, page: &Page, detail: &Detail) -> El {
    let key = main.pull_key().unwrap_or_default();
    let card = crate::git_actions::pull::card(look)
        .key("pull-ready-card")
        .gap(4.0)
        .child(checks(look, main, &key, page, detail))
        .child(reviews(look, main, &key, page, detail));
    card.children((detail.state == "open").then(|| conflicts(look, main, &key, page, detail)))
}

/// The sign of a run.
fn run_sign(look: &Look, status: &str) -> El {
    match status {
        "success" => sign(&icons::CIRCLE_CHECK, look.done),
        "failure" => sign(&icons::FAILED, look.failed),
        "cancelled" => sign(&icons::STOPPED, look.muted),
        "pending" => spinner(look),
        "action-required" => sign(&icons::CIRCLE_DOT, look.waiting),
        "skipped" => sign(&icons::CIRCLE_SLASH, look.muted),
        _ => sign(&icons::CIRCLE, look.muted),
    }
}

/// "Fix in this thread" beside a failing run.
fn fix(look: &Look, main: &Main, page: &str, index: usize, check: &Check) -> Option<El> {
    if !pull_checks::failed(check) {
        return None;
    }
    let here = main.hands_off();
    let words = if here { "Fix in this thread" } else { "Fix" };
    // A new thread gets a checkout of its own, which takes both rights.
    let may = main.pull_may_write() && main.pull_may_operate();
    let (page, run) = (page.to_owned(), Run::of(check));
    let button = Button::new(words)
        .variant(ButtonVariant::Ghost)
        .disabled(!here && (main.pull_preparing() || !may))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.fix_pull_check(&page, &run);
            }
        })
        .build(&look.kit)
        .key(format!("pull-fix:{index}"))
        .label(format!("{words}: {}", check.name));
    Some(button)
}

fn run(look: &Look, index: usize, check: &Check) -> El {
    let words = pull_checks::run_words(check);
    let state = pull_checks::status_words(check);
    let said = if words == state {
        format!("{}, {state}", check.name)
    } else {
        format!("{}, {state}, {words}", check.name)
    };
    let line = row()
        .key(format!("check:{index}"))
        .label(said)
        .min_h(26.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .child(run_sign(look, &check.status))
        .child(
            text(check.name.clone())
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(text(words).font(TINY).color(look.muted));
    let web = |url: &&String| url.starts_with("https://") || url.starts_with("http://");
    match check.url.as_ref().filter(web) {
        Some(url) => {
            let url = url.clone();
            line.role("link")
                .focusable(true)
                .hover_fill(look.hover)
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    if tx.open_url(&url).is_err()
                        && let Some(main) = app.main_mut()
                    {
                        main.notify(Notice::error("Unable to open link").text(url.to_string()));
                    }
                })
        }
        None => line,
    }
}

fn checks(look: &Look, main: &Main, key: &str, page: &Page, detail: &Detail) -> El {
    let checks = detail.checks.as_slice();
    let said = pull_checks::checks_row(checks, main.pull_listed_checks().as_deref());
    let drawn = match said.state.as_deref() {
        Some("passing") => sign(&icons::CIRCLE_CHECK, look.done),
        Some("failing") => sign(&icons::FAILED, look.failed),
        Some("pending") => spinner(look),
        _ => sign(&icons::CIRCLE, look.muted),
    };
    let stale = said.stale;
    let shown = Shown {
        part: Part::Checks,
        key: "pull-checks",
        name: "Checks",
        sign: drawn,
        label: said.label,
        meta: said.meta,
    };
    let open = main.pull_part_open(Part::Checks);
    part(look, key, open, shown, || {
        if stale {
            let refresh = Button::new("Refresh")
                .variant(ButtonVariant::Ghost)
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.refresh_pull();
                    }
                })
                .build(&look.kit)
                .key("pull-checks-refresh");
            return row()
                .gap(8.0)
                .items_center()
                .child(line(look, "Check details are out of date."))
                .child(refresh);
        }
        let approve = crate::pull_branch_view::approve(look, main, page, detail);
        if checks.is_empty() {
            let none = line(look, "No checks reported.");
            return col().gap(4.0).children(approve).child(none);
        }
        let runs = checks.iter().enumerate();
        col()
            .gap(4.0)
            .children(approve)
            .children(runs.map(|(index, check)| {
                // The button beside the line, not in it: the line is a press of its own.
                row()
                    .key(format!("check-line:{index}"))
                    .gap(6.0)
                    .items_center()
                    .child(run(look, index, check).grow(1.0).min_w(0.0))
                    .children(fix(look, main, key, index, check))
            }))
    })
}

fn verdict_sign(look: &Look, outcome: Option<&str>, stale: bool) -> El {
    match outcome {
        Some("approved") if stale => sign(&icons::CIRCLE_CHECK, look.muted),
        Some("approved") => sign(&icons::CIRCLE_CHECK, look.done),
        Some(_) if stale => sign(&icons::FAILED, look.muted),
        Some(_) => sign(&icons::FAILED, look.failed),
        None => sign(&icons::CIRCLE, look.muted),
    }
}

/// One reviewer; `verdict`: none while the reviews are not read.
fn person(look: &Look, login: &str, read: Option<&Reviewer>) -> El {
    let verdict = read.map(|read| read.verdict);
    let said = match verdict {
        Some(verdict) => format!("{login}, {verdict}"),
        None => login.to_owned(),
    };
    let shown = row()
        .key(format!("pull-reviewer:{login}"))
        .label(said)
        .gap(4.0)
        .items_center()
        .children(read.map(|read| verdict_sign(look, read.outcome, read.stale)))
        .child(text(login.to_owned()).font(TINY).color(look.text));
    match verdict {
        Some(verdict) => shown.help(verdict),
        None => shown,
    }
}

fn reviews(look: &Look, main: &Main, key: &str, page: &Page, detail: &Detail) -> El {
    let talk = page.talk.as_ref();
    let said = talk.map(|talk| (&talk.reviewed, talk.outcomes.as_slice()));
    let standing = pull_checks::reviews(said, detail);
    let failed = talk.is_none() && page.said_error.is_some();
    let drawn = match standing.outcome {
        Some(outcome) => verdict_sign(look, Some(outcome), false),
        None if talk.is_some() => sign(&icons::CIRCLE_SLASH, look.muted),
        None => sign(&icons::CIRCLE, look.muted),
    };
    let label = if failed {
        "Reviews could not be read".to_owned()
    } else {
        standing.label.clone()
    };
    let meta = standing.meta.clone();
    let shown = Shown {
        part: Part::Reviews,
        key: "pull-reviews",
        name: "Reviews",
        sign: drawn,
        label,
        meta,
    };
    // The list of those who can be asked hangs from the button inside.
    let picking = main
        .pull_picker()
        .is_some_and(|picker| picker.kind == crate::app::pull_edit::Kind::Reviewers);
    let open = main.pull_part_open(Part::Reviews) || picking;
    part(look, key, open, shown, || {
        // Until the conversation is read, the names alone.
        let people: Vec<El> = { standing.reviewers.iter() }
            .map(|one| person(look, &one.login, talk.map(|_| one)))
            .collect();
        let nobody =
            (talk.is_some() && people.is_empty()).then(|| line(look, "Nobody has been asked yet."));
        let (ask, why) = crate::pull_edit_view::ask(look, main, detail);
        let truncated = talk.is_some_and(|talk| talk.truncated);
        let truncated = truncated.then(|| {
            line(
                look,
                "Only the recent conversation was read, so older reviews may be missing here.",
            )
        });
        col()
            .gap(4.0)
            .child(
                row()
                    .flex_wrap()
                    .gap(10.0)
                    .items_center()
                    .children(nobody)
                    .children(people)
                    .children(ask),
            )
            .children(why)
            .children(truncated)
    })
}

fn conflicts(look: &Look, main: &Main, key: &str, page: &Page, detail: &Detail) -> El {
    let base = &detail.base_branch;
    let conflicting = detail.mergeability == "conflicting";
    let unknown = detail.mergeability == "unknown";
    let behind = pull_branch::behind(detail);
    let label = match &behind {
        Some(behind) => pull_branch::behind_words(behind.by, base),
        None => detail.conflicts_words(),
    };
    let meta = if behind.is_some() {
        Some("no conflicts".to_owned())
    } else {
        let read = page.talk.as_ref();
        read.map(|talk| pull_checks::commit_words(talk.reviewed.commits))
    };
    let drawn = if conflicting {
        sign(&icons::WARNING, look.failed)
    } else if unknown {
        spinner(look)
    } else if behind.is_some() {
        sign(&icons::ARROWS_RIGHT_LEFT, look.waiting)
    } else {
        sign(&icons::CIRCLE_CHECK, look.done)
    };
    let shown = Shown {
        part: Part::Conflicts,
        key: "pull-conflicts",
        name: "Conflicts",
        sign: drawn,
        label,
        meta,
    };
    let open = main.pull_part_open(Part::Conflicts);
    part(look, key, open, shown, || {
        if conflicting {
            col().child(line(look, &format!("These changes conflict with {base}.")))
        } else if let Some(behind) = crate::pull_branch_view::behind(look, main, page, detail) {
            behind
        } else if unknown {
            col().child(line(
                look,
                "The host is still working out whether this merges cleanly.",
            ))
        } else {
            col().child(line(look, "Changes can be cleanly merged."))
        }
    })
}

/// What the host is going to do by itself, or where the queue has it.
pub(crate) fn waits(look: &Look, detail: &Detail, words: Option<&str>) -> Option<El> {
    let words = words?;
    if detail.merge_queue.is_some() {
        return Some(crate::git_actions::pull::heading(look, words));
    }
    let said = format!("{words} is on: the host merges this once its requirements are met");
    Some(
        row()
            .key("pull-auto-on")
            .label(said.clone())
            .gap(6.0)
            .items_center()
            .child(sign(&icons::MERGE, look.working))
            .child(
                text(said)
                    .font(SMALL)
                    .color(look.working)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            ),
    )
}

const WAYS: &str = "pull-methods";

/// The button beside the merge button under which the ways of merging are listed.
pub(crate) fn methods_button(look: &Look, main: &Main, chosen: &str, merging: bool) -> El {
    let page = main.pull_key().unwrap_or_default();
    let said = format!("Merge method: {}", method_words(chosen));
    let button = Button::new("")
        .variant(ButtonVariant::Neutral)
        .icon(&icons::CHEVRON_DOWN)
        .disabled(merging)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_pull_methods(&page);
            }
        })
        .build(&look.kit)
        .key(WAYS)
        .label(said)
        .opens_list(
            main.pull_methods_open(),
            "pull-methods-menu",
            |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.close_pull_methods();
                }
            },
        );
    pane_view::opens(main, WAYS, button)
}

/// The open list of the ways of merging, and what closes it on a press beside it. It is mounted
/// at the window's root, like the other lists of the page.
pub(crate) fn overlay(look: &Look, main: &Main) -> Option<[El; 2]> {
    if !main.pull_methods_open() {
        return None;
    }
    let page = main.pull_page()?;
    let detail = page.detail.as_ref().filter(|_| !page.merging)?;
    let chosen = main.merge_method()?;
    let rows = detail.merge_methods().into_iter().map(|method| {
        let on = method == chosen;
        let method = method.to_owned();
        let words = method_words(&method);
        let key = format!("pull-method:{method}");
        let choice = row()
            .key(key.clone())
            .role("menuitemradio")
            .checked(on)
            .focusable(true)
            .label(words)
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .child(text(words).font(SMALL).color(look.text).grow(1.0))
            .children(on.then(|| sign(&icons::CHECK, look.text)))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.choose_merge_method(&method);
                    main.close_pull_methods();
                }
            });
        // The keys go to the one that is chosen.
        if on { opened(choice, key) } else { choice }
    });
    let scrim = el()
        .key("pull-methods-scrim")
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .anchored_backdrop(pane_view::way_back(main, WAYS))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_pull_methods();
            }
        });
    let list = col()
        .key("pull-methods-menu")
        .role("menu")
        .label("Merge method")
        .w(220.0)
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .closes(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_pull_methods();
            }
        })
        .children(rows)
        .anchored(
            pane_view::way_back(main, WAYS),
            Side::Bottom,
            Align::Start,
            4.0,
        );
    Some([scrim, list])
}
