//! A row's quick actions (`PullRequestSpeedActions`) and the menu of forges beside the search.

use rune::{El, Icon, col, el, icon, row, text};
use rune_kit::Spinner;
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_review;

use crate::app::pulls::Dropdown;
use crate::app::{App, Main};
use crate::icons;
use crate::issues_view::{chevron, entry};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY_MEDIUM};
use crate::pulls_view::{dropdown, dropper};

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn words(action: &str) -> (&'static str, &'static str, &'static Icon) {
    match action {
        "close" => ("Close", "Close", &icons::CLOSE),
        "merge" => ("Merge", "Merge", &icons::MERGE),
        "ready" => ("Ready for review", "Ready for review", &icons::PULL_REQUEST),
        _ => ("Reopen", "Reopen", &icons::PULL_REQUEST),
    }
}

/// The buttons at a row's end while Shift is held, or while one of them runs.
pub(crate) fn quick(look: &Look, main: &Main, one: &Entry) -> Option<El> {
    let key = one.key();
    let running = main.pull_review.running(&key);
    if !main.pull_review.speed() && running.is_none() {
        return None;
    }
    let offered = main.pull_review.offered(one);
    if offered.is_empty() || !main.pull_may_write() {
        return None;
    }
    let buttons = offered.into_iter().map(|action| {
        let (label, numbered, sign) = words(action);
        let entry = one.clone();
        let busy = running == Some(action);
        let color = if action == "close" {
            look.failed
        } else {
            look.text
        };
        let button = row()
            .key(format!("pull-quick:{action}:{key}"))
            .role("button")
            .focusable(true)
            .label(format!("{numbered} #{}", one.number))
            .h(24.0)
            .px(8.0)
            .gap(5.0)
            .radius(7.0)
            .items_center()
            .fill(look.raised)
            .border(1.0, look.line)
            .child(if busy {
                Spinner::new().size(12.0).color(look.muted).build(&look.kit)
            } else {
                icon(sign, 12.0).color(color)
            })
            .child(text(label).font(TINY_MEDIUM).color(color));
        if running.is_some() {
            return button.aria_disabled(true);
        }
        button
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                let now = app.time();
                act(app, |main| main.quick_pull(&entry, action, now));
            })
    });
    Some(
        row()
            .key(format!("pull-quick:{key}"))
            .role("group")
            .label(format!("Quick actions for pull request #{}", one.number))
            .gap(4.0)
            .items_center()
            .self_center()
            .children(buttons),
    )
}

fn chosen_label(main: &Main) -> Option<String> {
    let host = main.pulls.filter().host.as_deref()?;
    let hosts = main.pull_review.hosts();
    let found = hosts.iter().find(|one| one.host.eq_ignore_ascii_case(host));
    Some(found.map_or_else(
        || host.to_owned(),
        |one| pull_review::host_label(hosts, &one.host, &one.kind),
    ))
}

/// "All", or the forge the list is narrowed to.
pub(crate) fn host_button(look: &Look, main: &Main) -> El {
    let chosen = chosen_label(main);
    let words = chosen.clone().unwrap_or_else(|| "All".to_owned());
    let label = format!(
        "Filter by provider: {}",
        chosen.unwrap_or_else(|| "All forges".to_owned())
    );
    let button = row()
        .key("pull-host")
        .role("button")
        .focusable(true)
        .label(label)
        .h(32.0)
        .px(10.0)
        .gap(7.0)
        .radius(8.0)
        .items_center()
        .fill(look.raised)
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(icon(&icons::PLUG, 14.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(look.text))
        .child(chevron(look));
    let button = dropper(button, Dropdown::Host, main.pulls.menu());
    crate::pane_view::opens(main, "pull-host", button)
}

/// The forges, and one that could not be read with why.
pub(crate) fn hosts(look: &Look, main: &Main) -> [El; 2] {
    let chosen = main.pulls.filter().host.clone();
    let hosts = main.pull_review.hosts();
    let mut rows = vec![
        entry(
            look,
            "pull-host:all".to_owned(),
            "All forges",
            Some(chosen.is_none()),
        )
        .on_press(|app: &mut App| act(app, |main| main.set_pull_host(None))),
    ];
    for one in hosts {
        let on = chosen
            .as_deref()
            .is_some_and(|chosen| chosen.eq_ignore_ascii_case(&one.host));
        let name = pull_review::host_label(hosts, &one.host, &one.kind);
        let key = format!("pull-host:{}", one.host);
        let line = entry(look, key, &name, Some(on));
        if one.configured {
            let host = one.host.clone();
            rows.push(line.on_press(move |app: &mut App| {
                act(app, |main| main.set_pull_host(Some(host.clone())));
            }));
        } else {
            let why = one.detail.as_deref();
            let why = why.unwrap_or("This host could not be read.");
            rows.push(
                col()
                    .key(format!("pull-host-off:{}", one.host))
                    .child(line.aria_disabled(true))
                    .child(
                        el().px(30.0)
                            .pb(4.0)
                            .child(text(why.to_owned()).font(SMALL).color(look.muted).wrap()),
                    ),
            );
        }
    }
    dropdown(look, main, "pull-host", "Filter by provider", rows)
}
