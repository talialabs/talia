//! What a row of the pull request list says at its end, and a stack in that list: its mark, its
//! rows folded into one, its layers and a row's checks (`pullRequestRowStatus`,
//! `PullRequestStackGroup`, `PullRequestStackPopover`, `PullRequestChecksPopover`).

use rune::{Align, Color, El, Icon, Tx, col, el, icon, row, text};
use talia_native_client::commits::pulls::Check;
use talia_native_client::issues::{ago, ago_millis};
use talia_native_client::pull_list::{Entry, Label};
use talia_native_client::pull_list_stack::{self, Link};
use talia_native_client::pull_review;
use talia_native_client::pull_stack::Layer;

use crate::app::notices::Notice;
use crate::app::pull_stacks::About;
use crate::app::pulls::Dropdown;
use crate::app::{App, Main};
use crate::git_actions::pull::web;
use crate::icons;
use crate::issues_view::{chevron, entry};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pane_view;
use crate::pulls_view::{Lines, act, floating, lines, sized};

const LAYERS_WIDE: f32 = 340.0;
const CHECKS_WIDE: f32 = 360.0;

/// The colour of a layer's node: hollow while it is a draft.
fn node(look: &Look, one: &Entry, size: f32) -> El {
    let node = el().size(size, size).radius(size / 2.0);
    match one.state.as_str() {
        "merged" => node.fill(look.project(13)),
        "closed" => node.fill(look.faint),
        _ if one.is_draft => node.border(1.5, look.faint),
        _ if pull_list_stack::blocks(one) => node.fill(look.failed),
        _ if one.checks_state.as_deref() == Some("pending") => node.fill(look.waiting),
        _ => node.fill(look.done),
    }
}

fn small(words: impl Into<String>, color: Color) -> El {
    text(words.into()).font(TINY).color(color).truncate()
}

/// Where it stands, as a sign and words: the first that is so. `place` tells apart two rows that
/// show the same pull request; `prefix` names the layer of a folded stack.
pub(crate) fn standing(
    look: &Look,
    main: &Main,
    one: &Entry,
    place: &str,
    prefix: &str,
) -> Option<El> {
    if one.state != "open" {
        return None;
    }
    let state = one.checks_state.as_deref();
    let review = one.review_decision.as_deref();
    let marked = |sign: Option<(&'static Icon, Color)>, color: Color, words: &str| {
        let words = format!("{prefix}{words}");
        row()
            .role("img")
            .label(words.clone())
            .gap(5.0)
            .items_center()
            .min_w(0.0)
            .children(sign.map(|(sign, tone)| icon(sign, 12.0).color(tone)))
            .child(small(words, color))
    };
    let checks = |color: Color, words: &str| {
        let state = state?;
        let (sign, tone, whole) = checks_state(look, state);
        let key = format!("pull-checks-of:{place}{}", one.key());
        let (anchor, about) = (key.clone(), one.clone());
        let button = marked(Some((sign, tone)), color, words)
            .key(key.clone())
            .role("button")
            .focusable(true)
            .label(format!("{prefix}{words}, Checks: {whole}"))
            .radius(5.0)
            .hover_fill(look.hover)
            .expanded(is_open(main, Dropdown::Checks, &key))
            .on_press(move |app: &mut App| {
                act(app, |main| {
                    main.toggle_pull_row_menu(Dropdown::Checks, &anchor, &about);
                });
            });
        Some(pane_view::opens(main, &key, button))
    };
    if state == Some("failing") {
        checks(look.failed, "Checks failing")
    } else if one.mergeability == "conflicting" {
        let words = format!("Conflicts with {}", one.base_branch);
        Some(marked(
            Some((&icons::WARNING, look.waiting)),
            look.waiting,
            &words,
        ))
    } else if review == Some("changes-requested") {
        let sign = Some((&icons::USER_ALERT, look.failed));
        Some(marked(sign, look.failed, "Changes requested"))
    } else if one.is_draft {
        Some(marked(
            Some((&icons::PULL_REQUEST, look.muted)),
            look.muted,
            "Draft",
        ))
    } else if one.viewer_review_requested {
        Some(marked(
            Some((&icons::EYE, look.waiting)),
            look.waiting,
            "Your review",
        ))
    } else if state == Some("pending") {
        checks(look.muted, "Checks running")
    } else if review == Some("review-required") {
        Some(marked(None, look.muted, "Review required"))
    } else if review == Some("approved") {
        let ready = checks(look.done, "Ready to merge");
        ready.or_else(|| Some(marked(None, look.done, "Approved")))
    } else {
        checks(look.muted, "Checks passing")
    }
}

/// The sign and the words of all the checks together (`CHECKS_STATE_PRESENTATION`).
fn checks_state(look: &Look, state: &str) -> (&'static Icon, Color, &'static str) {
    match state {
        "failing" => (
            &icons::CLOSE,
            look.failed,
            "Some checks were not successful",
        ),
        "pending" => (
            &icons::TIMER,
            look.waiting,
            "Some checks haven't completed yet",
        ),
        _ => (&icons::CHECK, look.done, "All checks have passed"),
    }
}

fn is_open(main: &Main, menu: Dropdown, anchor: &str) -> bool {
    main.pulls.menu() == Some(menu) && { main.pulls.stacks.about() }
        .is_some_and(|about| about.anchor == anchor)
}

/// "1/2" with the sign of a stack, which opens its layers.
pub(crate) fn chip(look: &Look, main: &Main, one: &Entry) -> Option<El> {
    let stack = one.stack?;
    let key = format!("pull-stack:{}", one.key());
    let (anchor, about) = (key.clone(), one.clone());
    let (number, position, size) = (stack.number, stack.position, stack.size);
    let button = row()
        .key(key.clone())
        .role("button")
        .focusable(true)
        .label(format!("Stack {number}, layer {position} of {size}"))
        .help(format!("View stack #{number}, layer {position} of {size}"))
        .gap(4.0)
        .px(4.0)
        .radius(5.0)
        .items_center()
        .hover_fill(look.hover)
        .expanded(is_open(main, Dropdown::Stack, &key))
        .on_press(move |app: &mut App| {
            act(app, |main| {
                main.toggle_pull_row_menu(Dropdown::Stack, &anchor, &about);
            });
        })
        .child(icon(&icons::LAYERS, 12.0).color(look.muted))
        .child(small(format!("{position}/{size}"), look.muted));
    Some(pane_view::opens(main, &key, button))
}

/// The line up the stack with this layer's node on it; it ends at the top layer's node.
pub(crate) fn rail(look: &Look, one: &Entry, last: bool) -> El {
    let line = |shown: bool| {
        let line = el().w(1.0).grow(1.0);
        if shown { line.fill(look.line) } else { line }
    };
    col()
        .a11y_hidden()
        .absolute(10.0, 0.0)
        .w(16.0)
        .h_full()
        .items_center()
        .child(line(true))
        .child(node(look, one, 8.0))
        .child(line(!last))
}

/// The layers in a folded row, from the bottom up.
fn chain(look: &Look, layers: &[&Entry]) -> El {
    let worst = pull_list_stack::worst(layers).filter(|worst| pull_list_stack::blocks(worst));
    let mut links = Vec::new();
    for link in pull_list_stack::chain(layers) {
        if !links.is_empty() {
            links.push(icon(&icons::FORWARD, 11.0).color(look.faint));
        }
        links.push(match link {
            Link::More(hidden) => small(format!("+{hidden}"), look.faint),
            Link::Layer(layer) => {
                let holds = worst.is_some_and(|worst| worst.number == layer.number);
                let color = if holds { look.text } else { look.muted };
                row()
                    .gap(4.0)
                    .items_center()
                    .child(node(look, layer, 6.0))
                    .child(small(format!("#{}", layer.number), color))
            }
        });
    }
    row().gap(6.0).items_center().children(links)
}

/// Two or more layers as one row, which `rows` are under while it is open.
pub(crate) fn stack(
    look: &Look,
    main: &Main,
    key: &str,
    layers: &[&Entry],
    now: i64,
    wide: f32,
    rows: impl FnOnce() -> Vec<El>,
) -> Option<El> {
    let bottom = *layers.first()?;
    let worst = pull_list_stack::worst(layers)?;
    let open = main.pulls.stacks.is_open(key);
    let count = layers.len();
    let drafts = layers.iter().all(|one| one.state == "open" && one.is_draft);
    let color = if pull_list_stack::blocks(worst) {
        look.waiting
    } else if drafts {
        look.faint
    } else {
        look.done
    };
    let alike =
        { layers.iter() }.all(|one| pull_list_stack::rank(one) == pull_list_stack::rank(worst));
    let state = if drafts {
        let words = if count == 2 {
            "Both drafts".to_owned()
        } else {
            format!("All {count} drafts")
        };
        let said = row().role("img").label(words.clone()).gap(5.0);
        Some(
            said.items_center()
                .child(icon(&icons::PULL_REQUEST, 12.0).color(look.muted))
                .child(small(words, look.muted)),
        )
    } else {
        let prefix = if alike {
            String::new()
        } else {
            format!("#{}: ", worst.number)
        };
        standing(look, main, worst, "stack:", &prefix)
    };
    let mut labels: Vec<&Label> = Vec::new();
    for label in layers.iter().flat_map(|one| &one.labels) {
        if !labels.iter().any(|held| held.name == label.name) {
            labels.push(label);
        }
    }
    let updated = layers.iter().map(|one| one.updated_at.as_str()).max();
    let shown = lines(
        look,
        Lines {
            of: bottom,
            number: row()
                .gap(6.0)
                .items_center()
                .child(chain(look, layers))
                .child(chevron(look)),
            marks: sized(
                look,
                layers.iter().map(|one| one.additions).sum(),
                layers.iter().map(|one| one.deletions).sum(),
            ),
            labels,
            key: key.to_owned(),
            wide,
            state,
            time: ago(updated.unwrap_or_default(), now),
        },
    );
    let pressed = key.to_owned();
    let term = pull_review::term(&bottom.provider);
    let summary = row()
        .key(format!("pull-fold:{key}"))
        .role("button")
        .focusable(true)
        .expanded(open)
        .label(format!("Stack of {count} {term}s from #{}", bottom.number))
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .radius(8.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_stack(&pressed)))
        .child(el().pt(2.0).child(icon(&icons::LAYERS, 16.0).color(color)))
        .child(shown);
    let whole = col().key(format!("pull-stacked:{key}")).child(summary);
    if !open {
        return Some(whole);
    }
    Some(
        whole
            .radius(8.0)
            .border(1.0, look.line)
            .child(el().h(1.0).fill(look.line))
            .children(rows()),
    )
}

fn words(look: &Look, said: &str) -> El {
    row().px(8.0).py(5.0).child(
        text(said.to_owned())
            .font(SMALL)
            .color(look.muted)
            .wrap()
            .grow(1.0)
            .min_w(0.0),
    )
}

/// The layers of a row's stack, the top one first.
pub(crate) fn layers(look: &Look, main: &Main, now: i64) -> Option<[El; 2]> {
    let About { anchor, entry: one } = main.pulls.stacks.about()?;
    let read = main.pulls.stacks.layers(one);
    let stack = read.and_then(|read| read.data.as_ref()?.as_ref());
    let term = pull_review::term(&one.provider);
    let count = stack.map(|stack| stack.layers.len());
    let size = match count {
        Some(1) => format!("1 {term}"),
        Some(count) => format!("{count} {term}s"),
        None => format!("#{}", one.stack.unwrap_or_default().number),
    };
    let error = read.and_then(|read| read.error.as_deref());
    let loading = read.is_some_and(|read| read.loading);
    let notice = stack.and(match (error, loading) {
        (Some(_), _) => Some((
            "May be stale",
            "Stack data may be stale. We couldn’t refresh it.",
        )),
        (None, true) => Some(("Refreshing…", "Refreshing stack… Showing saved data.")),
        (None, false) => None,
    });
    let mut rows =
        vec![
            row()
                .key("pull-layers-head")
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .child(icon(&icons::LAYERS, 14.0).color(look.muted))
                .child(text("Stack").font(SMALL_MEDIUM).color(look.text))
                .child(small(size, look.muted))
                .child(col().grow(1.0))
                .children(notice.map(|(said, why)| {
                    small(said, look.muted).role("status").label(said).help(why)
                })),
        ];
    if let Some(stack) = stack {
        if error.is_some() {
            let again = one.clone();
            rows.push(
                entry(
                    look,
                    "pull-layers-retry".to_owned(),
                    "Retry stack refresh",
                    None,
                )
                .on_press(move |app: &mut App| {
                    act(app, |main| main.read_pull_layers(&again));
                }),
            );
        }
        rows.extend({ stack.layers.iter().rev() }.map(|layer| layer_row(look, one, layer)));
        rows.push(
            row()
                .px(32.0)
                .h(24.0)
                .items_center()
                .child(small(stack.base.clone(), look.muted)),
        );
        if let Some(at) = read.map(|read| read.at).filter(|at| *at > 0) {
            rows.push(el().h(1.0).fill(look.line));
            rows.push(
                row()
                    .h(28.0)
                    .px(8.0)
                    .gap(8.0)
                    .items_center()
                    .child(icon(&icons::RESET, 14.0).color(look.muted))
                    .child(small(format!("Synced {}", ago_millis(at, now)), look.muted)),
            );
        }
    } else if let Some(error) = error {
        rows.push(words(look, error));
    } else if loading {
        rows.push(words(look, "Loading stack…"));
    } else {
        rows.push(words(
            look,
            &format!("This {term} is no longer in a stack."),
        ));
    }
    Some(floating(
        look,
        main,
        anchor,
        "Stack",
        rows,
        (LAYERS_WIDE, Align::Start),
    ))
}

fn layer_row(look: &Look, from: &Entry, layer: &Layer) -> El {
    let current = layer.number == from.number;
    let state = layer.state_words();
    let (sign, color) = match state {
        "Merged" => (&icons::MERGE, look.project(13)),
        "Closed" => (&icons::PULL_REQUEST, look.failed),
        "Draft" => (&icons::PULL_REQUEST, look.muted),
        _ => (&icons::PULL_REQUEST, look.done),
    };
    let badge = if current {
        Some(match pull_review::term(&from.provider) {
            "merge request" => "This MR",
            "change request" => "This change request",
            _ => "This PR",
        })
    } else {
        (state != "Open").then_some(state)
    };
    let (entry, number) = (from.clone(), layer.number);
    let line = row()
        .key(format!("pull-layer:{number}"))
        .role("menuitem")
        .focusable(true)
        .label(format!("#{number}: {}, {state}", layer.name()))
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| act(app, |main| main.select_pull_layer(&entry, number)))
        .child(icon(sign, 16.0).color(color))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(layer.name().to_owned())
                        .font(SMALL)
                        .color(look.text)
                        .truncate(),
                )
                .child(small(
                    format!("#{number}  {}", layer.head_branch),
                    look.muted,
                )),
        )
        .children(badge.map(|words| {
            row()
                .h(18.0)
                .px(6.0)
                .radius(9.0)
                .items_center()
                .fill(look.hover)
                .child(text(words).font(TINY_MEDIUM).color(if current {
                    look.done
                } else {
                    look.muted
                }))
        }));
    if current {
        line.a11y_selected(true).fill(look.hover)
    } else {
        line
    }
}

/// What checks a row's pull request, those first that need a person.
pub(crate) fn checks(look: &Look, main: &Main) -> Option<[El; 2]> {
    let About { anchor, entry: one } = main.pulls.stacks.about()?;
    let (_, _, whole) = checks_state(look, one.checks_state.as_deref().unwrap_or_default());
    let read = main.pulls.stacks.checks(one);
    let mut rows = vec![
        row()
            .px(8.0)
            .h(28.0)
            .items_center()
            .child(text(whole).font(SMALL_MEDIUM).color(look.text)),
    ];
    match read {
        Some(read) if read.error.is_some() => {
            rows.push(words(look, read.error.as_deref().unwrap_or_default()));
        }
        Some(read) if read.data.is_some() => {
            let checks = read.data.as_deref().unwrap_or_default();
            if checks.is_empty() {
                rows.push(words(look, "No checks reported"));
            }
            let over = checks.iter().filter(|check| check.stage() == 2).count();
            let folds = over > 0 && over < checks.len();
            let every = main.pulls.stacks.every_check();
            let mut shown: Vec<&Check> = { checks.iter() }
                .filter(|check| !folds || every || check.stage() < 2)
                .collect();
            shown.sort_by_key(|check| check.stage());
            let lines = shown.into_iter().enumerate();
            rows.extend(lines.map(|(index, check)| check_row(look, index, check)));
            if folds {
                let words = if every { "Show less" } else { "Show all" };
                let button = entry(look, "pull-checks-all".to_owned(), words, None);
                rows.push(
                    button
                        .role("button")
                        .expanded(every)
                        .on_press(|app: &mut App| act(app, Main::toggle_every_check)),
                );
            }
        }
        Some(read) if !read.loading => rows.push(words(look, "No checks reported")),
        _ => rows.push(words(look, "Loading checks…")),
    }
    let [scrim, list] = floating(
        look,
        main,
        anchor,
        "Checks",
        rows,
        (CHECKS_WIDE, Align::Start),
    );
    Some([scrim, list.role("dialog")])
}

fn check_row(look: &Look, index: usize, check: &Check) -> El {
    let (sign, color) = match check.status.as_str() {
        "success" => (&icons::CHECK, look.done),
        "failure" => (&icons::CLOSE, look.failed),
        "pending" | "action-required" => (&icons::TIMER, look.waiting),
        _ => (&icons::CIRCLE_SLASH, look.faint),
    };
    let more = check.description.as_deref().unwrap_or(&check.name);
    let url = check.url.clone().filter(|url| web(url));
    row()
        .key(format!("pull-check:{index}"))
        .role("listitem")
        .label(format!("{}, {}", check.name, check.status_words()))
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .child(icon(sign, 14.0).color(color))
        .child(
            text(check.name.clone())
                .font(SMALL)
                .color(look.text)
                .truncate()
                .min_w(0.0)
                .grow(1.0)
                .help(more.to_owned()),
        )
        .child(small(check.status_words(), look.muted))
        .children(url.map(|url| {
            row()
                .key(format!("pull-check-details:{index}"))
                .role("link")
                .focusable(true)
                .label(format!("Details of {}", check.name))
                .px(5.0)
                .radius(5.0)
                .hover_fill(look.hover)
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    if tx.open_url(&url).is_err() {
                        act(app, |main| {
                            let notice = Notice::error("Unable to open check details");
                            main.notify(notice.text(url.clone()));
                        });
                    }
                })
                .child(text("Details").font(TINY_MEDIUM).color(look.link))
        }))
}
