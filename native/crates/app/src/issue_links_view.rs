//! The issues linked to a thread: their rows in the details card (`ThreadDetailsIssueRows`), the
//! link button of an issue, and the picker of a thread (`IssueThreadLinks`, `ThreadLinkPicker`).

use crate::app::notices::Notice;
use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, icon, row, text};
use rune_kit::{HoverCard, Placement, TextInput};
use talia_native_client::issues::{Detail, Link, ago, provider_name};
use talia_native_client::pull_ask;
use talia_native_client::shell::ThreadRow;
use talia_native_client::time::Millis;

use crate::app::issue_links::WAKE;
use crate::app::issues::{Opened, id as issue_id};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::issues_view::{avatar, person, state_sign, tool};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};

/// The key of the picker's field.
const FIELD: &str = "issue-link-search";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// The rows of the details card: the first issue of the open thread, and the others on asking.
pub fn card(look: &Look, main: &Main) -> Vec<El> {
    let Some((first, rest)) = main.linked_issues().split_first() else {
        return Vec::new();
    };
    let mut rows = vec![line(look, main, first)];
    if !rest.is_empty() {
        let expanded = main.issues_expanded();
        if expanded {
            rows.extend(rest.iter().map(|link| line(look, main, link)));
        }
        rows.push(more(look, expanded, rest.len()));
    }
    rows
}

/// The rows of the "Linked items" tab: every issue of the open thread.
pub fn panel(look: &Look, main: &Main) -> Vec<El> {
    let links = main.linked_issues().iter();
    links
        .map(|link| {
            let id = issue_id(&link.reference());
            line(look, main, link).key(format!("panel-issue:{id}"))
        })
        .collect()
}

/// What a row and its hover card show of an issue: from the read one where it is here, else from
/// the link.
struct Shown<'a> {
    detail: Option<&'a Detail>,
    title: &'a str,
    glyph: El,
}

fn shown<'a>(look: &Look, main: &'a Main, link: &'a Link, id: &str) -> Shown<'a> {
    main.sees_issue(&link.reference(), true);
    let detail = main.issues.opened(id).and_then(|one| one.detail.as_ref());
    let state = main.issue_state(id);
    let (sign, color) = state.map_or((&icons::CIRCLE_DOT, look.muted), |state| {
        state_sign(look, state)
    });
    Shown {
        detail,
        title: detail.map_or(&link.title, |detail| &detail.entry.title),
        glyph: icon(sign, 16.0).color(color),
    }
}

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted)
}

/// Who it is given to and how much was said about it.
fn status(look: &Look, detail: Option<&Detail>) -> Vec<El> {
    let Some(detail) = detail else {
        return Vec::new();
    };
    let assignees = &detail.entry.assignees;
    let comments = detail.entry.comment_count;
    let mut parts = Vec::new();
    if !assignees.is_empty() {
        let names: Vec<&str> = assignees.iter().map(|one| one.login.as_str()).collect();
        let faces = assignees.iter().take(3).map(|one| avatar(look, one));
        let over = assignees.len().saturating_sub(3);
        parts.push(
            row()
                .role("img")
                .label(format!("Assignees: {}", names.join(", ")))
                .gap(2.0)
                .items_center()
                .children(faces)
                .children((over > 0).then(|| small(look, format!("+{over}")))),
        );
    }
    if comments > 0 {
        let words = if comments == 1 { "comment" } else { "comments" };
        parts.push(
            row()
                .role("img")
                .label(format!("{comments} {words}"))
                .gap(3.0)
                .items_center()
                .child(icon(&icons::COMMENT, 11.0).color(look.muted))
                .child(small(look, comments.to_string())),
        );
    }
    parts
}

fn line(look: &Look, main: &Main, link: &Link) -> El {
    let id = issue_id(&link.reference());
    let Shown {
        detail,
        title,
        glyph,
    } = shown(look, main, link, &id);
    let under = row()
        .gap(6.0)
        .items_center()
        .child(small(look, link.display_key.clone()))
        .child(small(look, provider_name(&link.tracker)))
        .children(status(look, detail));
    let pressed = link.clone();
    let over = id.clone();
    row()
        .key(row_of(&id))
        .role("link")
        .focusable(true)
        .label(format!("Issue {}: {title}", link.display_key))
        .min_h(36.0)
        .pl(10.0)
        .pr(6.0)
        .py(3.0)
        .gap(10.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .on_hover_change(move |app: &mut App, on: bool, tx: &mut Tx| {
            hover(app, tx, |main, now| {
                if on {
                    main.point_at_issue(&over, now)
                } else {
                    main.leave_issue(&over, now)
                }
            });
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let now = app.time();
            act(app, |main| main.close_issue_card(now));
            open(app, tx, &pressed);
        })
        .child(glyph)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(title.to_owned())
                        .font(SMALL_MEDIUM)
                        .color(look.title)
                        .truncate(),
                )
                .child(under),
        )
}

fn row_of(id: &str) -> String {
    format!("card-issue:{id}")
}

/// Tells the screen where the pointer is and keeps the wake it asks for.
fn hover(app: &mut App, tx: &mut Tx, told: impl FnOnce(&mut Main, Millis) -> Option<Millis>) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| told(main, now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

/// The card over the row the pointer rests on, pushed into `layer`.
pub fn hover_card(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(at) = main.issue_card() else { return };
    let mut links = main.linked_issues().iter().enumerate();
    let found = links.find(|(_, link)| issue_id(&link.reference()) == at);
    // A row that is folded away or belongs to another thread has no card.
    let Some((_, link)) = found.filter(|(index, _)| *index == 0 || main.issues_expanded()) else {
        return;
    };
    let look = app.look(dark);
    let Shown {
        detail,
        title,
        glyph,
    } = shown(look, main, link, at);
    let first = row()
        .gap(6.0)
        .items_center()
        .child(small(look, link.display_key.clone()))
        .child(
            text(title.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        .child(col().grow(1.0))
        .children(status(look, detail));
    let author = detail.and_then(|detail| detail.entry.author.as_ref());
    let updated = detail.map_or(&link.linked_at, |detail| &detail.entry.updated_at);
    let second = row()
        .gap(6.0)
        .items_center()
        .children(author.map(|author| person(look, Some(author))))
        .child(small(look, provider_name(&link.tracker)))
        .child(small(look, link.scope.clone()).truncate())
        .child(col().grow(1.0))
        .child(small(look, ago(updated, app.now)));
    let body = row().px(6.0).py(4.0).gap(8.0).child(glyph).child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(3.0)
            .child(first)
            .child(second),
    );
    let over = at.to_owned();
    HoverCard::new("issue-card")
        .anchor_key(row_of(at))
        .open(true)
        .placement(Placement::TopStart)
        .width(320.0)
        .label(format!("Issue {}", link.display_key))
        .on_hover_tx(move |app: &mut App, on: bool, tx: &mut Tx| {
            hover(app, tx, |main, now| {
                if on {
                    main.point_at_issue_card();
                    None
                } else {
                    main.leave_issue(&over, now)
                }
            });
        })
        .child(crate::glance_card_view::keeps_presses(body))
        .build_overlay(&look.kit, layer);
}

/// Shows the issue beside the thread; where the server reads no issues, opens it on its tracker.
fn open(app: &mut App, tx: &mut Tx, link: &Link) {
    let Some(main) = app.main_mut() else { return };
    let offered = main.server_config().value()["environment"]["capabilities"]["issues"].as_bool();
    if offered != Some(false) {
        main.open_linked_issue(link);
    } else if tx.open_url(&link.url).is_err() {
        main.notify(Notice::error("Unable to open link").text(link.url.clone()));
    }
}

fn more(look: &Look, expanded: bool, rest: usize) -> El {
    let (sign, words) = if expanded {
        (&icons::CHEVRON_UP, "Show less".to_owned())
    } else {
        (&icons::CHEVRON_DOWN, format!("Show {rest} more"))
    };
    row()
        .key("card-issues-more")
        .role("button")
        .focusable(true)
        .label(words.clone())
        .expanded(expanded)
        .h(30.0)
        .px(10.0)
        .gap(10.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(sign, 16.0).color(look.muted))
        .child(text(words).font(SMALL).color(look.muted))
        .on_press(|app: &mut App| act(app, Main::toggle_issues_expanded))
}

/// The button in an issue's head: links it to the thread it stands beside, or takes that link
/// away; where it stands on its own, asks for a thread.
pub fn link_button(
    look: &Look,
    main: &Main,
    id: &str,
    opened: &Opened,
    beside: bool,
) -> Option<El> {
    // Linking changes a thread: the web app has no button for a session that may not.
    if !main.pull_may_operate() {
        return None;
    }
    let thread = main.thread_id().filter(|_| beside).map(str::to_owned);
    let mut links = main.linked_issues().iter();
    let here = thread.is_some() && links.any(|l| l.reference().same_issue(&opened.reference));
    let (sign, words) = if here {
        (&icons::UNLINK, "Unlink from thread")
    } else {
        (&icons::LINK, "Link to thread")
    };
    let id = id.to_owned();
    let button = tool(look, "issue-link", sign, words)
        .aria_disabled(opened.linking)
        .on_press(move |app: &mut App| {
            act(app, |main| match &thread {
                Some(thread) => main.link_issue(&id, thread, here),
                None => main.pick_issue_thread(&id),
            });
        });
    Some(button)
}

fn query(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.issue_links.query,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn row_key(thread: &str) -> String {
    format!("link:{thread}")
}

/// The keys of the picker's field.
fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Escape => main.stop_picking_thread(),
        Key::Up | Key::Down => {
            let at = main.move_link_highlight(event.key == Key::Down);
            if let Some(row) = main.link_candidates().get(at) {
                tx.scroll_into_view(row_key(&row.id));
            }
        }
        Key::Enter => {
            let rows = main.link_candidates();
            if let Some(row) = rows.get(main.link_highlighted(rows.len())) {
                main.link_picked(&row.id);
            }
        }
        _ => return false,
    }
    true
}

fn choice(look: &Look, main: &Main, thread: &ThreadRow, lit: bool) -> El {
    let linked = main.holds_picked(thread);
    let to = thread.id.clone();
    let line = row()
        .key(row_key(&thread.id))
        .role("option")
        .focusable(true)
        .preserve_focus_on_press(true)
        .checked(lit)
        .aria_disabled(linked)
        .label(thread.title.clone())
        .min_h(40.0)
        .px(10.0)
        .py(4.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .child(icon(&icons::COMMENT, 16.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(thread.title.clone())
                        .font(SMALL)
                        .color(look.text)
                        .truncate(),
                )
                .child(
                    text(thread.project.clone())
                        .font(TINY)
                        .color(look.muted)
                        .truncate(),
                ),
        )
        .children(linked.then(|| {
            row()
                .gap(4.0)
                .items_center()
                .child(icon(&icons::CHECK, 14.0).color(look.muted))
                .child(text("Linked").font(TINY_MEDIUM).color(look.muted))
        }))
        .on_press(move |app: &mut App| act(app, |main| main.link_picked(&to)));
    if lit {
        line.fill(look.hover)
    } else {
        line.hover_fill(look.hover)
    }
}

/// The dialog that asks which thread an issue or a pull request is linked to.
pub fn picker(app: &App, main: &Main, dark: bool) -> Option<El> {
    let what = match main.picking_for_pull() {
        Some(address) => format!("Link {} to a thread", pull_ask::terms(address).1),
        None => main
            .picking_for()
            .map(|_| "Link issue to a thread".to_owned())?,
    };
    let look = app.look(dark);
    let field = TextInput::new(&main.issue_links.query)
        .label("Search threads or projects")
        .placeholder("Search threads or projects...")
        .width(None)
        .height(34.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .plain()
        .on_change(|app: &mut App, _: &mut Tx| act(app, Main::link_query_typed))
        .on_edit(query)
        .build(&look.kit)
        .key(FIELD)
        .autofocus()
        .on_key_preview(key);
    let threads = main.link_candidates();
    let highlighted = main.link_highlighted(threads.len());
    let mut rows: Vec<El> = { threads.iter().enumerate() }
        .map(|(index, thread)| choice(look, main, thread, index == highlighted))
        .collect();
    if rows.is_empty() {
        rows.push(
            col().key("issue-link-none").py(24.0).center().child(
                text("No active threads found.")
                    .font(SMALL)
                    .color(look.muted),
            ),
        );
    }
    let panel = col()
        .key("issue-link-picker")
        .role("dialog")
        .label(what)
        .w(448.0)
        .max_w_full()
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| act(app, Main::stop_picking_thread))
        // A press on a row leaves the caret in the search field.
        .preserve_focus_on_press(true)
        .child(
            col()
                .px(6.0)
                .py(6.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
                .child(field),
        )
        .child(
            col()
                .key("issue-link-rows")
                .role("listbox")
                .label("Choose a thread")
                .max_h(320.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .padding(6.0)
                .children(rows),
        );
    Some(
        col()
            .key("issue-link-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(24.0)
            .pt(96.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(panel),
    )
}
