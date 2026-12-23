//! The links of an answer: what a press does, the chip of a thread link and the card under the
//! pointer (`MarkdownAnchor`, `MarkdownThreadLink`, `PullRequestLinkPreview`, `IssueLinkPreview`,
//! `ThreadChipHoverCard`). The state is [`crate::app::links`].

use std::collections::{BTreeSet, hash_map::DefaultHasher};
use std::hash::{Hash as _, Hasher as _};

use rune::{Color, El, Icon, PillStyle, PointerPress, Tx, col, icon, row, text};
use rune_kit::{HoverCard, Markdown, Placement};
use talia_native_client::issues::{Actor, ago};
use talia_native_client::links::{self as read, Preview};

use crate::app::links::{Followed, Named, Read, WAKE};
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::icons;
use crate::issues_view::{avatar, state_sign};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

/// The key of the card.
const CARD: &str = "link-card";

/// The link's handlers and the chips of thread links, on a message's words.
pub fn wire(look: &Look, main: &Main, words: &str, markdown: Markdown) -> Markdown {
    let origin = Some(main.origin.clone()).filter(|origin| !origin.is_empty());
    let origins: Vec<String> = origin.into_iter().collect();
    let named: Vec<&str> = origins.iter().map(String::as_str).collect();
    let gone: BTreeSet<String> = read::thread_links(words, &named)
        .iter()
        .filter(|link| main.thread_chip(link, None).1)
        .map(|link| link.thread.clone())
        .collect();
    let markdown = markdown
        .on_link_tx(press)
        .on_link_hover(hover)
        .on_link_secondary(secondary);
    if !words.contains("t3-thread:")
        && !words.contains("/threads/")
        && !origins.iter().any(|origin| words.contains(origin))
    {
        return markdown;
    }
    let mut key = DefaultHasher::new();
    (&origins, &gone, look.kit.dark).hash(&mut key);
    let (bg, ring, muted) = (look.bubble, look.edge, look.muted);
    markdown
        .link_pill(move |url| {
            let origins: Vec<&str> = origins.iter().map(String::as_str).collect();
            let link = read::thread_link(url, &origins)?;
            let style = PillStyle::new()
                .bg(bg)
                .ring(ring, 1.0)
                .radius(6.0)
                .icon(&icons::MESSAGES);
            let style = if gone.contains(&link.thread) {
                style.fg(muted)
            } else {
                style
            };
            Some((style, None))
        })
        .link_pill_key(key.finish())
}

/// With ⌘ or another of the keys, a web page goes to the browser.
pub(crate) fn press(app: &mut App, url: &str, tx: &mut Tx) {
    let held = tx.mods();
    let browser = held.cmd || held.ctrl || held.shift || held.alt;
    let Some(main) = app.main_mut() else { return };
    let opened = match main.follow_link(url, browser) {
        Followed::Done => true,
        Followed::Browser(url) => tx.open_url(&url).is_ok(),
        Followed::Nothing => false,
    };
    if !opened {
        main.notify(Notice::error("Unable to open link").text(url.to_string()));
    }
}

fn secondary(app: &mut App, url: &str, at: PointerPress, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.open_link_menu(url, at);
    }
}

/// Keeps the wake the card's wait asks for.
fn keep(app: &mut App, tx: &mut Tx, told: impl FnOnce(&mut Main, i64) -> Option<i64>) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| told(main, now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

fn hover(app: &mut App, url: Option<&str>, rect: Option<[f32; 4]>, tx: &mut Tx) {
    keep(app, tx, |main, now| main.point_link(url.zip(rect), now));
}

/// The card of the link the pointer rests on, pushed into `layer`.
pub fn card(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((url, rect, named)) = main.link_card() else {
        return;
    };
    let look = app.look(dark);
    let body = match named {
        Named::Thread(link) => thread(look, main, &link),
        Named::Pull(pull) => match main.pull_preview(&pull) {
            Some(Read::Ready(preview)) => Some(pull_body(look, preview, app.now)),
            Some(Read::Failed) => Some(address(look, url)),
            _ => None,
        },
        Named::Issue(reference) => match main.issue_preview(&reference) {
            Some(Read::Ready(detail)) => {
                let entry = &detail.entry;
                let (sign, color) = state_sign(look, &entry.state);
                let state = state_words(look, sign, color, &entry.state.name, true);
                Some(work(
                    look,
                    &entry.scope,
                    &entry.display_key,
                    state,
                    &entry.title,
                    entry.author.as_ref(),
                    &entry.created_at,
                    app.now,
                ))
            }
            Some(Read::Failed) => Some(address(look, url)),
            _ => None,
        },
        Named::Plain(shown) => Some(address(look, &shown)),
    };
    let Some(body) = body else { return };
    HoverCard::new(CARD)
        .anchor_rect(rect)
        .open(true)
        .placement(Placement::Top)
        .width(320.0)
        .label("Link preview")
        .on_hover_tx(|app: &mut App, on: bool, tx: &mut Tx| {
            keep(app, tx, |main, now| {
                if on {
                    main.point_link_card();
                    None
                } else {
                    main.leave_link_card(now)
                }
            });
        })
        .child(body.px(6.0).py(4.0))
        .build_overlay(&look.kit, layer);
}

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted)
}

fn address(look: &Look, url: &str) -> El {
    col().child(small(look, url).wrap_anywhere())
}

fn state_words(look: &Look, sign: &'static Icon, color: Color, label: &str, said: bool) -> El {
    let state = row()
        .gap(4.0)
        .items_center()
        .role("img")
        .label(label)
        .help(label)
        .child(icon(sign, 12.0).color(color));
    if said {
        state.child(small(look, label))
    } else {
        state
    }
}

/// The web app's `resolvePullRequestState`.
fn pull_state(look: &Look, state: &str, draft: bool) -> (&'static Icon, Color, &'static str) {
    match state {
        "merged" => (&icons::MERGE, look.project(13), "Merged"),
        "closed" => (&icons::PULL_REQUEST, look.failed, "Closed"),
        _ if draft => (&icons::PULL_REQUEST, look.muted, "Draft"),
        _ => (&icons::PULL_REQUEST, look.done, "Open"),
    }
}

fn pull_body(look: &Look, one: &Preview, now: i64) -> El {
    let (sign, color, label) = pull_state(look, &one.state, one.is_draft);
    let author = one.author.as_ref().map(|author| Actor {
        login: author.login.clone(),
        name: author.name.clone(),
    });
    work(
        look,
        &one.repository,
        &format!("#{}", one.number),
        state_words(look, sign, color, label, false),
        &one.title,
        author.as_ref(),
        &one.created_at,
        now,
    )
}

/// What the cards of a pull request and an issue share.
#[allow(clippy::too_many_arguments)]
fn work(
    look: &Look,
    scope: &str,
    key: &str,
    state: El,
    title: &str,
    author: Option<&Actor>,
    created: &str,
    now: i64,
) -> El {
    let head = row()
        .gap(6.0)
        .items_center()
        .child(small(look, scope).truncate())
        .child(small(look, key))
        .child(state);
    let who = author.map_or_else(
        || "ghost".to_owned(),
        |actor| match &actor.name {
            Some(name) if !name.is_empty() && *name != actor.login => {
                format!("{name} (@{})", actor.login)
            }
            _ => actor.login.clone(),
        },
    );
    let ghost = Actor {
        login: "ghost".to_owned(),
        name: None,
    };
    let opened = row()
        .gap(6.0)
        .items_center()
        .child(avatar(look, author.unwrap_or(&ghost)))
        .child(
            col()
                .min_w(0.0)
                .child(small(look, who).truncate())
                .child(small(look, format!("opened {}", ago(created, now)))),
        );
    col()
        .gap(6.0)
        .child(head)
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.title))
        .child(opened)
}

fn line(look: &Look, sign: &'static Icon, words: impl Into<String>) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(icon(sign, 12.0).color(look.muted))
        .child(text(words.into()).font(TINY).color(look.text).truncate())
}

/// The thread's title, project, branch, model and linked pull requests. A thread that is not in
/// the list only has its title.
fn thread(look: &Look, main: &Main, link: &read::ThreadLink) -> Option<El> {
    let Some((id, title, project)) = main.card_thread(link) else {
        let (words, _) = main.thread_chip(link, None);
        return Some(col().child(text(words).font(SMALL).color(look.muted)));
    };
    let row_of = main.view.shell.thread(&id);
    let project = project.and_then(|project| {
        let mut projects = main.view.shell.projects.iter();
        projects
            .find(|one| one.id == project)
            .map(|one| one.title.clone())
    });
    let branch = row_of.and_then(|row| row.branch.clone());
    let model = row_of.map(|row| {
        let known = main.view.catalog.model(&row.selection);
        known.map_or_else(|| row.model.clone(), |model| model.short.clone())
    });
    let pulls = row_of.map(|row| {
        let linked = row
            .pulls
            .iter()
            .filter(|one| one.source != "stack-dismissed");
        linked
            .map(|one| {
                let title = one.snapshot.as_ref().map(|s| s.title.clone());
                format!("#{} {}", one.number, title.unwrap_or_default())
            })
            .collect::<Vec<_>>()
    });
    Some(
        col()
            .gap(6.0)
            .child(text(title).font(SMALL_MEDIUM).color(look.title).truncate())
            .children(project.map(|words| line(look, &icons::FOLDER, words)))
            .children(branch.map(|words| line(look, &icons::BRANCH, words)))
            .children(
                model
                    .filter(|words| !words.is_empty())
                    .map(|words| line(look, &icons::AGENT, words)),
            )
            .children(pulls.filter(|pulls| !pulls.is_empty()).map(|pulls| {
                col().pt(6.0).gap(4.0).children(
                    pulls
                        .into_iter()
                        .map(|words| line(look, &icons::PULL_REQUEST, words)),
                )
            })),
    )
}
