//! The Artifacts tab of a pull request's page (the web app's `PullRequestArtifactsTab`).
//!
//! An HTML report is a stranger's page. Its source is shown; the app runs nothing of it and has no
//! sandbox that takes a page of its own.

use rune::{El, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::commits::pulls::Detail;
use talia_native_client::pull_artifacts::Artifact;
use talia_native_client::pull_review::host_label;

use crate::app::notices::Notice;
use crate::app::pull_artifacts::{Report, View};
use crate::app::pull_code::Tab;
use crate::app::{App, Main};
use crate::git_actions::pull::{card, heading, quiet, waiting};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

pub fn tab(app: &App, main: &Main, dark: bool, detail: &Detail) -> El {
    let look = app.look(dark);
    let host = format!("Open on {}", host_label(&[], "", &detail.provider));
    let address = main.pull_artifacts_address().unwrap_or_default();
    let body = col()
        .key("pull-artifacts")
        .role("region")
        .label("Artifacts")
        .grow(1.0)
        .min_h(0.0)
        .px(14.0)
        .py(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    // Once all that is read is in it.
    let folds = |body| crate::pull_head_view::folds(main, Tab::Artifacts, "pull-artifacts", body);
    let Some(view) = main
        .pull_artifacts()
        .filter(|view| view.listing.is_some() || view.error.is_some())
    else {
        return folds(body.child(waiting(look, "Loading…").key("pull-artifacts-wait")));
    };
    let items = view.listing.as_ref().map_or(&[][..], |one| &one.items);
    if view.error.is_none() && items.is_empty() && view.page == 1 {
        return folds(
            body.child(
                col()
                    .key("pull-artifacts-none")
                    .py(24.0)
                    .gap(8.0)
                    .items_center()
                    .child(icon(&icons::ARCHIVE, 20.0).color(look.muted))
                    .child(heading(look, "No artifacts for this revision")),
            ),
        );
    }
    let failed = view
        .error
        .as_ref()
        .map(|words| failure(look, view, words, &host, &address));
    let rows = items.iter().map(|item| {
        let url = format!("{address}/{}", item.number);
        section(look, main, detail, view, item, &host, url)
    });
    let next = view.listing.as_ref().is_some_and(|one| one.has_next_page);
    folds(
        body.children(failed)
            .children(rows)
            .children((view.page > 1 || next).then(|| paging(look, view.page, next))),
    )
}

fn failure(look: &Look, view: &View, words: &str, host: &str, address: &str) -> El {
    let retry = (!view.reading()).then(|| {
        plain(look, "pull-artifacts-retry", "Retry")
            .on_press(|app: &mut App| act(app, Main::retry_pull_artifacts))
    });
    card(look)
        .key("pull-artifacts-failed")
        .role("alert")
        .child(heading(look, "Could not load artifacts"))
        .child(quiet(look, words.to_owned()))
        .child(row().gap(8.0).children(retry).child(on_host(
            look,
            "pull-artifacts-host",
            host,
            address.to_owned(),
        )))
}

/// A button of words.
fn plain(look: &Look, key: &str, words: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(words.to_owned())
        .h(26.0)
        .px(10.0)
        .radius(7.0)
        .border(1.0, look.line)
        .items_center()
        .hover_fill(look.hover)
        .child(text(words.to_owned()).font(TINY_MEDIUM).color(look.text))
}

/// Opens an address of the host in the system's browser.
fn leads(element: El, url: String) -> El {
    element.on_press(move |app: &mut App, tx: &mut Tx| {
        if tx.open_url(&url).is_err() {
            act(app, |main| {
                main.notify(Notice::error("Unable to open link").text(url.clone()));
            });
        }
    })
}

fn on_host(look: &Look, key: &str, words: &str, url: String) -> El {
    let link = row()
        .key(key.to_owned())
        .role("link")
        .focusable(true)
        .label(words.to_owned())
        .h(26.0)
        .px(4.0)
        .gap(4.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(text(words.to_owned()).font(TINY).color(look.muted))
        .child(icon(&icons::EXTERNAL, 12.0).color(look.muted));
    leads(link, url)
}

fn section(
    look: &Look,
    main: &Main,
    detail: &Detail,
    view: &View,
    item: &Artifact,
    host: &str,
    url: String,
) -> El {
    let number = item.number;
    let expandable = item.expandable();
    let open = expandable && view.open == Some(number);
    let sign = if item.html_updated_at.is_some() {
        &icons::CODE
    } else {
        &icons::FILE
    };
    let author = item.author.as_ref().map(|login| format!("@{login}"));
    let by = [author, item.commit()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let turn = match (expandable, open) {
        (false, _) => &icons::EXTERNAL,
        (true, true) => &icons::CHEVRON_DOWN,
        (true, false) => &icons::CHEVRON,
    };
    let spoken = [item.name.as_str(), by.as_str()]
        .into_iter()
        .filter(|words| !words.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let head = row()
        .key(format!("pull-artifact:{number}"))
        .focusable(true)
        .label(spoken)
        .w_full()
        .px(6.0)
        .py(6.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(sign, 16.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(item.name.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .wrap(),
                )
                .children((!by.is_empty()).then(|| text(by).font(TINY).color(look.muted))),
        )
        .child(icon(turn, 14.0).color(look.muted));
    let head = if expandable {
        head.role("button")
            .expanded(open)
            .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_artifact(number)))
    } else {
        leads(head.role("link"), url.clone())
    };
    let shown = open.then(|| {
        let key = format!("pull-artifact-text:{number}");
        let words = item
            .markdown
            .as_ref()
            .map(|words| crate::pull_media_view::pulled(look, main, detail, key, words));
        let report = item
            .html_updated_at
            .is_some()
            .then(|| html(look, number, view.report.as_ref()));
        col()
            .key("open")
            .w_full()
            .px(6.0)
            .py(6.0)
            .gap(8.0)
            .children(words)
            .children(report)
            .child(on_host(
                look,
                &format!("pull-artifact-host:{number}"),
                host,
                url,
            ))
    });
    col()
        .key(format!("pull-artifact-row:{number}"))
        .w_full()
        .py(2.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(head)
        .children(shown)
}

/// The source of a report, never the page itself.
fn html(look: &Look, number: u64, report: Option<&Report>) -> El {
    match report.and_then(|report| report.source.as_ref()) {
        None => waiting(look, "Loading…").key(format!("pull-artifact-wait:{number}")),
        Some(Err(words)) => quiet(look, words.clone())
            .key(format!("pull-artifact-failed:{number}"))
            .role("alert"),
        Some(Ok(source)) => {
            let source: String = source.chars().take(SOURCE).collect();
            card(look)
                .key(format!("pull-artifact-source:{number}"))
                .child(text("HTML source").font(TINY_MEDIUM).color(look.muted))
                .child(
                    col()
                        .key("source")
                        .role("region")
                        .label("HTML source")
                        .w_full()
                        .max_h(320.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(el().child(text(source).font(TINY.mono()).color(look.text).wrap())),
                )
        }
    }
}

/// As much of a report's source as is drawn.
const SOURCE: usize = 100_000;

fn paging(look: &Look, page: u64, next: bool) -> El {
    let one = |key: &str, words: &str, on: bool, to: u64| {
        let button = plain(look, key, words);
        if on {
            button.on_press(move |app: &mut App| act(app, |main| main.turn_pull_artifacts(to)))
        } else {
            button.focusable(false).disabled(true).opacity(0.5)
        }
    };
    row()
        .key("pull-artifacts-pages")
        .w_full()
        .py(10.0)
        .justify_between()
        .child(one(
            "pull-artifacts-previous",
            "Previous",
            page > 1,
            page - 1,
        ))
        .child(one("pull-artifacts-next", "Next", next, page + 1))
}
