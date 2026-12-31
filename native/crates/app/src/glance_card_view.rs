//! The hover card of a row and of its badges: what is drawn (`SidebarThreadTooltip`,
//! `ThreadPullRequestsMiniList`, `ThreadLinkBadge`).

use std::sync::Arc;

use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{HoverCard, Placement};
use talia_native_client::glance::card::{Group, PREVIEW, pressure_note, preview, stack_words};
use talia_native_client::glance::{Link as Connection, Mark};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_pulls::{Line, Link};

use crate::agent_sign;
use crate::app::glance::card::{Part, WAKE};
use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::composer;
use crate::floats::Floats as _;
use crate::glance_view;
use crate::icons;
use crate::issues_view::state_sign;
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::project_setup_view::icon::of as project_icon;

fn hover(app: &mut App, tx: &mut Tx, told: impl FnOnce(&mut Main, i64) -> Option<i64>) {
    // What is passed over with something on the pointer is not pointed at.
    if app.is_dragging_row() {
        return;
    }
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| told(main, now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

/// Makes a row, or a badge of it, one that the pointer can rest on for a card. The element the
/// card hangs on has no height, so that it takes nothing from what lies under it.
pub(crate) fn pointed(el_: El, server: &Arc<str>, thread: &str, part: Part) -> El {
    let anchor = el()
        .key(part.anchor(server, thread))
        .absolute(0.0, 0.0)
        .w_full()
        .h(0.0);
    let (server, thread) = (Arc::clone(server), thread.to_owned());
    // The web app's tooltip on a subagent's row comes with the keyboard's focus too.
    let el_ = match part {
        Part::Agent => {
            let (of, row) = (Arc::clone(&server), thread.clone());
            el_.on_focus_change(move |app: &mut App, on: bool, tx: &mut Tx| {
                let keys = on && tx.focus_visible();
                hover(app, tx, |main, now| main.point_agent(&of, &row, keys, now));
            })
        }
        _ => el_,
    };
    // It loads before it is opened.
    let el_ = match part {
        Part::Row => {
            let (of, row) = (Arc::clone(&server), thread.clone());
            el_.on_pressing_change(move |app: &mut App, on: bool, tx: &mut Tx| {
                if on {
                    app.press_ahead(&of, &row, tx);
                }
            })
        }
        _ => el_,
    };
    el_.on_hover_change(move |app: &mut App, on: bool, tx: &mut Tx| {
        if part == Part::Row {
            app.point_ahead(&server, &thread, on, tx);
        }
        hover(app, tx, |main, now| match part {
            Part::Row => main.point_row(&server, &thread, on, now),
            Part::Agent => main.point_agent(&server, &thread, on, now),
            part => main.point_badge(&server, &thread, part, on, now),
        });
    })
    .child(anchor)
}

/// The pointer came into an open card or left it.
pub(crate) fn hover_card_itself(app: &mut App, on: bool, tx: &mut Tx) {
    hover(app, tx, |main, now| main.point_thread_card(on, now));
}

/// What a hover card holds, so that the card keeps every press: without this one goes on to what
/// lies under it, such as an "Approve". It reaches over the padding Rune puts around the content.
pub(crate) fn keeps_presses(body: El) -> El {
    col()
        .mx(-PADDING)
        .my(-PADDING)
        .padding(PADDING)
        .hit()
        .surface("group")
        .child(body)
}

/// What Rune's hover card has around its content.
const PADDING: f32 = 4.0;

/// The card that is up, pushed into `layer`.
pub(crate) fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((server, thread, part)) = main.thread_card() else {
        return;
    };
    if part == Part::Agent {
        // Of a row of the details card, which is named by its thread and not by its server.
        crate::forks_view::agent_card(app, main, dark, server, thread, layer);
        return;
    }
    let found = app.every_screen(main).find(|(id, _)| *id == &**server);
    let Some((_, screen)) = found else { return };
    // A row that is gone, such as a deleted thread's, has no card.
    let Some(row_) = screen.view.shell.thread(thread) else {
        return;
    };
    let look = app.look(dark);
    let body = match part {
        Part::Row => Some(details(look, screen, row_)),
        Part::Pulls => pulls_card(look, screen, server, row_),
        Part::Issues => issues_card(look, screen, server, row_),
        Part::Agent => None,
    };
    let Some(body) = body else { return };
    HoverCard::new("thread-card")
        .anchor_key(part.anchor(server, thread))
        .open(true)
        .placement(Placement::RightStart)
        .width(320.0)
        .label(match part {
            Part::Row => "About this thread",
            Part::Pulls => "Pull requests",
            Part::Issues => "Linked issues",
            Part::Agent => "About this subagent",
        })
        .on_hover_tx(hover_card_itself)
        .child(keeps_presses(body))
        .build_overlay(&look.kit, layer);
}

/// A line of the card: a sign and words.
fn line(sign: &'static Icon, color: Color, words: El) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(icon(sign, 12.0).color(color))
        .child(words.grow(1.0).min_w(0.0))
}

fn words(look: &Look, said: impl Into<String>) -> El {
    text(said.into()).font(TINY).color(look.muted).truncate()
}

/// The words of something that stands for trouble, which may take several lines.
fn warning(sign: &'static Icon, color: Color, said: impl Into<String>) -> El {
    row().gap(8.0).child(icon(sign, 12.0).color(color)).child(
        text(said.into())
            .font(TINY)
            .color(color)
            .grow(1.0)
            .min_w(0.0),
    )
}

fn details(look: &Look, screen: &Main, it: &ThreadRow) -> El {
    let title = text(it.title.clone())
        .font(SMALL_MEDIUM)
        .color(look.title)
        .truncate();
    // What the user has to do for it, whole.
    let step = { it.glance.step() }.map(|step| {
        let mark = Mark::NeedsYou;
        row()
            .gap(8.0)
            .child(glance_view::sign_of(look, mark))
            .child(
                text(step)
                    .font(TINY)
                    .color(look.title)
                    .wrap_anywhere()
                    .min_w(0.0)
                    .grow(1.0),
            )
    });
    let project = (!it.project.is_empty()).then(|| {
        row()
            .gap(8.0)
            .items_center()
            .child(project_icon(look, screen, &it.project_id, 16.0))
            .child(words(look, it.project.clone()).color(look.title))
    });
    let machine = {
        let name = screen.environment.clone();
        let kind = screen.drawn_config().machine();
        (!name.is_empty()).then(|| {
            row()
                .gap(8.0)
                .items_center()
                .child(glance_view::machine(look, kind))
                .child(words(look, name).color(look.title))
        })
    };
    let away = { screen.why_in_short() }.map(|why| warning(&icons::CLOUD, look.waiting, why));
    let branch = it
        .branch
        .clone()
        .map(|branch| line(&icons::BRANCH, look.muted, words(look, branch)));
    let folder = it.cwd.trim_end_matches('/');
    let folder = folder.rsplit('/').next().unwrap_or(folder);
    let worktree = (it.worktree && !folder.is_empty())
        .then(|| line(&icons::FOLDER, look.muted, words(look, folder.to_owned())));
    let connected = Connection::of(&screen.view.connection).is_none();
    let pressure = connected
        .then(|| pressure_note(&screen.server_config().value()["hostPressure"], &it.id))
        .flatten()
        .map(|note| warning(&icons::WARNING, look.waiting, note));
    let elsewhere = screen
        .git_of(&it.cwd)
        .and_then(|git| git.ref_name.as_deref());
    let mismatch = (!it.worktree
        && it.branch.is_some()
        && elsewhere.is_some_and(|now| Some(now) != it.branch.as_deref()))
    .then(|| {
        warning(
            &icons::FAILED,
            look.waiting,
            "You're currently checked out on another branch.",
        )
    });
    let agent = provider(look, screen, it);
    let handed = (!it.handed_off_from.is_empty()).then(|| {
        let names = it.handed_off_from.iter().map(|id| {
            let entry = screen.catalog().provider(id);
            entry.map_or_else(|| id.clone(), |entry| entry.name.clone())
        });
        let names = names.collect::<Vec<_>>().join(", ");
        let said = words(look, format!("Handed off from {names}"));
        line(&icons::ARROWS_RIGHT_LEFT, look.muted, said)
    });
    let count = screen.row_marks(it).terminals;
    let terminals = (count > 0).then(|| {
        let es = if count == 1 { "" } else { "es" };
        line(
            &icons::TERMINAL,
            look.added,
            words(look, format!("{count} process{es} running")),
        )
    });
    let failed = it.error.is_some().then(|| {
        let (said, color) = if it.limited.is_some() {
            ("Usage limit reached", look.waiting)
        } else {
            ("Error occurred", look.failed)
        };
        warning(&icons::FAILED, color, said)
    });
    let pulls = listed(look, &it.pulls, None).map(|list| {
        col()
            .gap(6.0)
            .child(el().h(1.0).fill(look.line))
            .child(list)
    });
    col()
        .key("thread-details")
        .px(10.0)
        .py(8.0)
        .gap(6.0)
        .child(title)
        .children(
            it.pending
                .then(|| words(look, "Waiting to sync with its environment").color(look.title)),
        )
        .children(step)
        .children(project)
        .children(machine)
        .children(away)
        .children(branch)
        .children(worktree)
        .children(pressure)
        .children(mismatch)
        .children(agent)
        .children(handed)
        .children(terminals)
        .children(failed)
        .children(pulls)
}

/// The agent's sign, the model, and the account where it has to be told from another.
fn provider(look: &Look, screen: &Main, it: &ThreadRow) -> Option<El> {
    let entry = screen.catalog().provider(&it.provider)?;
    let model = screen.catalog().model(&it.selection);
    let model = model.map_or_else(|| it.model.clone(), |model| model.short.clone());
    let sign = agent_sign::of_agent(look, screen, Some(&it.provider), &entry.driver, 12.0);
    // A dot of the account's colour on the sign, where it has one.
    let accent = screen.catalog().list.provider(&it.provider);
    let accent = accent.and_then(|one| agent_sign::colour(one.accent.as_deref()?));
    let sign = match accent {
        Some(accent) => el().size(12.0, 12.0).child(sign).child(
            el().key("provider-dot")
                .role("img")
                .label("Account colour")
                .absolute(7.0, 7.0)
                .size(8.0, 8.0)
                .radius(4.0)
                .border(1.0, look.raised)
                .fill(accent),
        ),
        None => sign,
    };
    let account = entry
        .badge
        .is_some()
        .then(|| words(look, entry.name.clone()));
    Some(
        row().gap(8.0).child(sign).child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(words(look, model))
                .children(account),
        ),
    )
}

/// What a press on a line of a badge's card does.
#[derive(Clone)]
struct Opens {
    server: Arc<str>,
    thread: String,
}

/// The pull requests of the thread, a stack in a frame of its own. None for none.
fn listed(look: &Look, links: &[Link], opens: Option<&Opens>) -> Option<El> {
    let (groups, hidden) = preview(links);
    if groups.is_empty() {
        return None;
    }
    let mut rows: Vec<El> = Vec::new();
    for Group { size, lines } in &groups {
        if *size < 2 {
            rows.extend(lines.iter().map(|one| pull_line(look, one, opens)));
            continue;
        }
        let first = lines.first()?.link;
        let head = row()
            .gap(8.0)
            .items_center()
            .child(icon(&icons::LAYERS, 12.0).color(look.muted))
            .child(text("Stack").font(TINY).color(look.title))
            .child(words(look, stack_words(*size, &first.url)));
        rows.push(
            col()
                .key(plain(format!(
                    "stack:{}:{}",
                    first.repository, first.number
                )))
                .role("group")
                .label(format!("Stack of {}", stack_words(*size, &first.url)))
                .px(6.0)
                .py(6.0)
                .gap(4.0)
                .radius(6.0)
                .border(1.0, look.line)
                .child(head)
                .children(lines.iter().map(|one| pull_line(look, one, opens))),
        );
    }
    let more = (hidden > 0).then(|| overflow(look, hidden, opens));
    Some(col().gap(4.0).children(rows).children(more))
}

fn overflow(look: &Look, hidden: usize, opens: Option<&Opens>) -> El {
    let Some(opens) = opens.cloned() else {
        return words(look, format!("+{hidden} more"));
    };
    let said = format!("+{hidden} more in Linked items");
    row()
        .key("thread-card-more")
        .role("button")
        .focusable(true)
        .label(said.clone())
        .h(22.0)
        .px(4.0)
        .items_center()
        .radius(4.0)
        .hover_fill(look.hover)
        .child(words(look, said))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            press(app, tx, &opens, |main| main.open_card_list(&opens.thread));
        })
}

/// Puts the card away and does something on the screen of the row's server.
fn press(app: &mut App, tx: &mut Tx, opens: &Opens, act: impl FnOnce(&mut Main)) {
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.close_thread_card(now);
    }
    app.open_there(&opens.server, tx, act);
    composer::focus_shown(app, tx);
}

/// The sign and colour of a pull request's state.
fn state(look: &Look, state: Option<(&str, bool)>) -> (&'static Icon, Color) {
    match state {
        None => (&icons::PULL_REQUEST, look.muted),
        Some(("merged", _)) => (&icons::MERGE, glance_view::merged(look)),
        Some(("closed", _)) => (&icons::PULL_REQUEST, look.failed),
        Some((_, true)) => (&icons::PULL_REQUEST, look.faint),
        Some(_) => (&icons::PULL_REQUEST, look.added),
    }
}

/// A key without the signs that part the names in an element's path.
fn plain(key: String) -> String {
    key.replace(['/', '#'], "~")
}

/// `#12` and the words of it, pressable where the card is a badge's.
fn entry(look: &Look, sign: (&'static Icon, Color), key: String, title: &str) -> El {
    row()
        .gap(8.0)
        .items_center()
        .child(icon(sign.0, 12.0).color(sign.1))
        .child(text(key).font(TINY.mono()).color(look.title))
        .child(words(look, title.to_owned()).grow(1.0).min_w(0.0))
}

fn pressable(look: &Look, row_: El, id: String, label: String) -> El {
    row_.key(id)
        .role("button")
        .focusable(true)
        .label(label)
        .h(22.0)
        .px(4.0)
        .radius(4.0)
        .hover_fill(look.hover)
}

fn pull_line(look: &Look, one: &Line<'_>, opens: Option<&Opens>) -> El {
    let link = one.link;
    let snapshot = link.snapshot.as_ref();
    let sign = state(look, snapshot.map(|it| (it.state.as_str(), it.is_draft)));
    let id = plain(format!("card-pull:{}:{}", link.repository, link.number));
    let line = entry(look, sign, format!("#{}", link.number), link.title());
    let Some(opens) = opens.cloned() else {
        return line.key(id);
    };
    let (host, repository) = (link.host.clone(), link.repository.clone());
    let (number, url) = (link.number, link.url.clone());
    let label = format!("#{number} {}", link.title());
    pressable(look, line, id, label).on_press(move |app: &mut App, tx: &mut Tx| {
        open_pull(app, tx, &opens, &url, |main| {
            main.open_card_pull(&opens.thread, &host, &repository, number);
        });
    })
}

/// In talia, or at the host with "Open pull requests in talia" off.
fn open_pull(app: &mut App, tx: &mut Tx, opens: &Opens, url: &str, act: impl FnOnce(&mut Main)) {
    if app.main().is_none_or(Main::opens_pulls_here) {
        press(app, tx, opens, act);
    } else if tx.open_url(url).is_err()
        && let Some(main) = app.main_mut()
    {
        main.notify(Notice::error("Unable to open link").text(url.to_owned()));
    }
}

fn frame(rows: El) -> El {
    col().px(6.0).py(6.0).child(rows)
}

fn pulls_card(look: &Look, screen: &Main, server: &Arc<str>, it: &ThreadRow) -> Option<El> {
    let opens = Opens {
        server: Arc::clone(server),
        thread: it.id.clone(),
    };
    if let Some(list) = listed(look, &it.pulls, Some(&opens)) {
        return Some(frame(list));
    }
    // The one of the thread's branch, which no link names.
    let marked = screen.row_marks(it).pull?;
    let target = marked.target;
    let sign = state(
        look,
        marked.state.map(|state| match state {
            talia_native_client::glance::marks::State::Merged => ("merged", false),
            talia_native_client::glance::marks::State::Closed => ("closed", false),
            talia_native_client::glance::marks::State::Draft => ("open", true),
            talia_native_client::glance::marks::State::Open => ("open", false),
        }),
    );
    let number = target.number;
    let line = entry(look, sign, format!("#{number}"), &marked.label);
    let (host, repository, url) = (
        target.host.unwrap_or_default(),
        target.repository,
        target.url,
    );
    let line = pressable(look, line, "card-branch-pull".into(), marked.label.clone()).on_press(
        move |app: &mut App, tx: &mut Tx| {
            open_pull(app, tx, &opens, &url, |main| {
                main.open_card_pull(&opens.thread, &host, &repository, number);
            });
        },
    );
    Some(frame(line))
}

fn issues_card(look: &Look, screen: &Main, server: &Arc<str>, it: &ThreadRow) -> Option<El> {
    if it.issues.is_empty() {
        return None;
    }
    let opens = Opens {
        server: Arc::clone(server),
        thread: it.id.clone(),
    };
    let rows = it.issues.iter().take(PREVIEW).map(|link| {
        screen.sees_issue(&link.reference(), false);
        let (sign, color) = screen
            .row_issue_state(link)
            .map_or((&icons::CIRCLE_DOT, look.muted), |state| {
                state_sign(look, state)
            });
        let line = entry(look, (sign, color), link.display_key.clone(), &link.title);
        let label = format!("{} {}", link.display_key, link.title);
        let id = plain(format!("card-row-issue:{}:{}", link.scope, link.key));
        let (opens, link) = (opens.clone(), link.clone());
        pressable(look, line, id, label).on_press(move |app: &mut App, tx: &mut Tx| {
            press(app, tx, &opens, |main| {
                main.open_card_issue(&opens.thread, &link);
            });
        })
    });
    let hidden = it.issues.len().saturating_sub(PREVIEW);
    let more = (hidden > 0).then(|| overflow(look, hidden, Some(&opens)));
    Some(frame(col().gap(4.0).children(rows).children(more)))
}
