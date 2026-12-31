//! A thread's linked pull requests (`ThreadPullRequestsPanel`, `ThreadDetailsPrRows`,
//! `LinkPullRequestDialog`): the panel's list, the rows of the details card and the dialog that
//! links one.

use std::collections::HashSet;

use rune::{
    Color, El, Icon, Key, KeyEvent, PointerPress, ScrollSpec, TextEdit, Tx, col, el, icon, row,
    text,
};
use rune_kit::{Menu, MenuItem, TextInput};
use serde_json::json;
use talia_native_client::issues;
use talia_native_client::places;
use talia_native_client::pullwork::Subject;
use talia_native_client::review::Record;
use talia_native_client::thread_pulls::input::Resolved;
use talia_native_client::thread_pulls::{self, Line, Link, Snapshot, Sort};
use talia_native_client::time::Millis;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::drag::DISTANCE;
use crate::app::right::Surface;
use crate::app::thread_pulls::Which;
use crate::app::{App, Main, PaneId, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::{icons, pane_view};

/// The key of the dialog's field.
const FIELD: &str = "link-pull-reference";
const SORT_MENU: &str = "linked-pulls-sort";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// The sign and colour of a pull request's state, and the words for it.
fn state(look: &Look, snapshot: Option<&Snapshot>) -> (Color, &'static str) {
    match snapshot {
        None => (look.muted, "waiting for host state"),
        Some(one) if one.state == "merged" => (look.working, "merged"),
        Some(one) if one.state == "closed" => (look.failed, "closed"),
        Some(one) if one.is_draft => (look.muted, "draft"),
        Some(_) => (look.done, "open"),
    }
}

/// Opens its page: beside the thread when the thread's project can read it, else in the browser.
fn open(app: &mut App, tx: &mut Tx, which: &Which, url: &str) {
    let Some(main) = app.main_mut() else { return };
    let here = main.opens_pulls_here();
    if here && main.reads_pull_of(&which.host) {
        main.open_linked_pull(which);
        return;
    }
    // With the setting off the address goes where any other link does.
    let opened = if here {
        tx.open_url(url).is_ok()
    } else {
        crate::links_view::open_web(app, url, tx)
    };
    if !opened && let Some(main) = app.main_mut() {
        main.say(None, format!("This link cannot be opened here: {url}"));
    }
}

/// What the card lists below the pull request it names, on asking.
pub fn card(look: &Look, main: &Main) -> Vec<El> {
    let links = main.live_pulls();
    let others = main.other_pulls(&links);
    if others.is_empty() {
        return Vec::new();
    }
    let expanded = main.pulls_expanded();
    let (sign, words) = if expanded {
        (&icons::CHEVRON_UP, "Show less".to_owned())
    } else {
        (&icons::CHEVRON_DOWN, format!("Show {} more", others.len()))
    };
    let mut rows: Vec<El> = Vec::new();
    if expanded {
        rows.extend(others.iter().map(|link| card_row(look, link)));
    }
    rows.push(
        row()
            .key("card-pulls-more")
            .role("button")
            .focusable(true)
            .label(format!("{words} pull requests"))
            .expanded(expanded)
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .child(icon(sign, 14.0).color(look.muted))
            .child(text(words).font(SMALL).color(look.muted))
            .on_press(|app: &mut App| act(app, Main::toggle_pulls_expanded)),
    );
    rows
}

fn card_row(look: &Look, link: &Link) -> El {
    let (color, state) = state(look, link.snapshot.as_ref());
    let words = format!("#{}: {}", link.number, link.title());
    let which = Which::of(link);
    let url = link.url.clone();
    row()
        .key(format!("card-pull:{}", which.key()))
        .role("button")
        .focusable(true)
        .label(format!("{words}, {state}"))
        .help(link.title().to_owned())
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(&icons::PULL_REQUEST, 14.0).color(color))
        .child(
            text(words)
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| open(app, tx, &which, &url))
}

/// The checks of the newest head, where the host said.
fn checks(look: &Look, state: &str) -> Option<El> {
    let (sign, color, words): (&'static Icon, Color, &str) = match state {
        "passing" => (&icons::CHECK, look.done, "Checks passing"),
        "failing" => (&icons::CLOSE, look.failed, "Checks failing"),
        "pending" => (&icons::SYNC, look.muted, "Checks running"),
        _ => return None,
    };
    Some(signal(sign, color, words))
}

fn review(look: &Look, decision: &str) -> Option<El> {
    let (sign, color, words): (&'static Icon, Color, &str) = match decision {
        "approved" => (&icons::CIRCLE_CHECK, look.done, "Approved"),
        "changes-requested" => (&icons::COMMENT, look.failed, "Changes requested"),
        "review-required" => (&icons::USER, look.muted, "Review required"),
        _ => return None,
    };
    Some(signal(sign, color, words))
}

fn signal(sign: &'static Icon, color: Color, words: &str) -> El {
    row()
        .role("img")
        .label(words)
        .help(words)
        .child(icon(sign, 13.0).color(color))
}

/// `#12`'s menu, the same for its button in the row and for what it opens.
fn row_menu(look: &Look, main: &Main, link: &Link) -> Menu {
    let which = Which::of(link);
    let key = format!("pull-menu:{}", which.key());
    let label = format!("Actions for #{}", link.number);
    let trigger = el()
        .size(26.0, 26.0)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label.clone())
        .hover_fill(look.hover)
        .child(icon(&icons::DOTS, 15.0).color(look.muted));
    let (copied, opened) = (link.url.clone(), link.url.clone());
    let dismisses = link.source == "stack";
    let (unlinked, toggled) = (which.clone(), which.key());
    let watch = main.watch_entry(&which);
    let watched = which.clone();
    let mut menu = Menu::new(key)
        .label(label)
        .trigger(trigger)
        .open(main.linked_menu() == Some(which.key().as_str()))
        .item(
            MenuItem::new("Copy link")
                .key("pull-copy")
                .icon(&icons::COPY)
                .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                    tx.copy(copied.clone());
                    act(app, Main::close_linked_menu);
                }),
        )
        .item(
            MenuItem::new("Open in browser")
                .key("pull-open")
                .icon(&icons::EXTERNAL)
                .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                    let refused = tx.open_url(&opened).is_err();
                    act(app, |main| {
                        main.close_linked_menu();
                        if refused {
                            main.say(None, format!("This link cannot be opened here: {opened}"));
                        }
                    });
                }),
        );
    if let Some(watching) = watch {
        menu = menu.item(
            MenuItem::new(if watching {
                "Stop watching"
            } else {
                "Watch for changes"
            })
            .key("pull-watch")
            .icon(&icons::EYE)
            .on_select(move |app: &mut App| {
                act(app, |main| main.set_watching(&watched, !watching));
            }),
        );
    }
    menu.separator()
        .item(
            MenuItem::new(if dismisses {
                "Dismiss from thread"
            } else {
                "Unlink from thread"
            })
            .key("pull-unlink")
            .icon(&icons::UNLINK)
            .on_select(move |app: &mut App| act(app, |main| main.unlink_pull(&unlinked))),
        )
        .on_toggle(move |app: &mut App| act(app, |main| main.toggle_linked_menu(&toggled)))
        .on_close(|app: &mut App| act(app, Main::close_linked_menu))
}

fn sort_menu(look: &Look, main: &Main) -> Menu {
    let trigger = row()
        .h(26.0)
        .px(8.0)
        .gap(5.0)
        .radius(7.0)
        .items_center()
        .role("button")
        .focusable(true)
        .label("Sort pull requests")
        .hover_fill(look.hover)
        .child(icon(&icons::SORT, 13.0).color(look.muted))
        .child(text("Sort").font(TINY_MEDIUM).color(look.muted));
    let mut menu = Menu::new(SORT_MENU)
        .label("Sort pull requests")
        .trigger(trigger)
        .open(main.thread_pulls.sorting)
        .on_toggle(|app: &mut App| {
            act(app, |main| {
                main.thread_pulls.sorting = !main.thread_pulls.sorting
            });
        })
        .on_close(|app: &mut App| act(app, |main| main.thread_pulls.sorting = false));
    for sort in Sort::ALL {
        let sign = match sort {
            Sort::Ready => &icons::LIST_CHECKS,
            Sort::Blocked => &icons::USER_LOCK,
            Sort::Updated => &icons::CLOCK,
            Sort::Number => &icons::HASH,
        };
        let item = MenuItem::new(sort.words())
            .key(format!("sort:{}", sort.words()))
            .icon(sign)
            .radio(sort == main.thread_pulls.sort)
            .on_select(move |app: &mut App| act(app, |main| main.sort_pulls(sort)));
        menu = menu.item(item);
    }
    menu
}

/// One pull request of the tab's list.
fn line(look: &Look, main: &Main, line: &Line<'_>, several: bool, now: Millis) -> El {
    let link = line.link;
    let snapshot = link.snapshot.as_ref();
    let (color, state) = state(look, snapshot);
    let title = link.title().to_owned();
    let which = Which::of(link);
    let url = link.url.clone();
    let small = |words: String| text(words).font(TINY).color(look.muted);
    let open_now = snapshot.is_some_and(|one| one.state == "open");

    let mut head = row()
        .gap(6.0)
        .items_center()
        .child(
            text(format!("#{}", link.number))
                .font(TINY_MEDIUM.mono())
                .color(look.muted),
        )
        .child(
            text(title.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children((open_now && link.watch).then(|| {
            signal(
                &icons::EYE,
                look.muted,
                "Watching: the agent wakes when checks finish, someone comments, or the branch \
                 conflicts",
            )
        }))
        .children(
            snapshot
                .filter(|_| open_now)
                .and_then(|one| checks(look, one.checks_state.as_deref()?)),
        )
        .children(
            snapshot
                .filter(|_| open_now)
                .and_then(|one| review(look, one.review_decision.as_deref()?)),
        );

    let mut under = row().gap(8.0).items_center();
    if let Some((native, size)) = line.stack {
        let words = if native {
            format!("Stack of {size}: merging a layer lands the ones below it.")
        } else {
            format!("{size} pull requests chained by base branch.")
        };
        under = under.child(
            row()
                .role("img")
                .label(words.clone())
                .help(words)
                .px(5.0)
                .gap(3.0)
                .radius(values::BADGE)
                .items_center()
                .fill(look.hover)
                .child(icon(&icons::BRANCH, 11.0).color(look.muted))
                .child(small(size.to_string())),
        );
    }
    let author = snapshot.and_then(|one| one.author.as_ref());
    under = under.children(author.map(|author| small(author.login.clone())));
    let place = if several {
        format!("{}/{}", link.host, link.repository)
    } else {
        String::new()
    };
    let branches = snapshot
        .filter(|one| !one.head_branch.is_empty())
        .map(|one| format!("{} → {}", one.head_branch, one.base_branch));
    under = under.child(
        small(branches.unwrap_or(place))
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if let Some(one) = snapshot
        && let (Some(added), Some(removed)) = (one.additions, one.deletions)
    {
        head = head
            .child(text(format!("+{added}")).font(TINY.mono()).color(look.done))
            .child(
                text(format!("-{removed}"))
                    .font(TINY.mono())
                    .color(look.failed),
            );
    }
    let changed = snapshot.and_then(|one| one.updated_at.as_deref());
    let age = changed.map(|at| issues::ago(at, now));
    under = under.children(age.filter(|age| !age.is_empty()).map(small));

    let key = which.key();
    let pressed = key.clone();
    // Only one the host has said something of: its chip names the branches.
    let dragged = snapshot.map(|_| PullDrag::of(link));
    let pane = main.pane();
    let body = row()
        .key("open")
        .role("link")
        .focusable(true)
        .label(format!("#{}: {title}, {state}", link.number))
        .help(title)
        .grow(1.0)
        .min_w(0.0)
        .min_h(42.0)
        .px(8.0)
        .py(4.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| open(app, tx, &which, &url))
        .child(icon(&icons::PULL_REQUEST, 15.0).color(color))
        .child(col().grow(1.0).min_w(0.0).gap(2.0).child(head).child(under));
    let body = match dragged {
        Some(dragged) => draggable(body, dragged, pane, look.kit.dark),
        None => body,
    };
    // The popup is drawn above the panel, by `menus`.
    let button = row_menu(look, main, link).build(&look.kit, &mut Vec::new());
    row()
        .key(format!("linked-pull:{key}"))
        .items_center()
        .gap(2.0)
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            act(app, |main| main.open_linked_menu_at(&pressed, at));
        })
        .pl(14.0 * [0.0, 1.0, 2.0, 3.0][line.depth.min(3)])
        .child(body)
        .child(button)
}

/// What a row of the list that is dragged carries: the pull request's chip.
#[derive(Clone)]
pub(crate) struct PullDrag {
    pub(crate) record: Record,
    name: String,
}

impl PullDrag {
    fn of(link: &Link) -> Self {
        let said = link.snapshot.clone().unwrap_or_default();
        let subject = Subject {
            number: link.number,
            title: &said.title,
            url: &link.url,
            head: &said.head_branch,
            base: &said.base_branch,
            draft: said.is_draft,
            checks: &[],
        };
        let record = places::pulls::reference(&subject, json!(said.state));
        Self {
            record,
            name: format!("#{} {}", link.number, said.title),
        }
    }
}

/// A row that can be let go over a message field. A press that stays where it is opens it.
fn draggable(line: El, dragged: PullDrag, pane: PaneId, dark: bool) -> El {
    let name = dragged.name.clone();
    line.drag_payload(dragged)
        .drag_preview(move |app: &App| carried(app.look(dark), &name))
        .drag_preview_opacity(0.85)
        .drag_threshold(DISTANCE)
        .click_slop(DISTANCE)
        .on_payload_drag_start(move |app: &mut App, _, _: &mut Tx| {
            pane_view::act_in(app, pane, |app| app.dragging.path = true);
        })
        .on_payload_drag_end(|app: &mut App, _, _: &mut Tx| app.dragging.path = false)
}

/// The row on the pointer: its number and title alone.
fn carried(look: &Look, name: &str) -> El {
    row()
        .max_w(280.0)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(icon(&icons::PULL_REQUEST, 14.0).color(look.muted))
        .child(
            text(name.to_owned())
                .font(SMALL)
                .color(look.text)
                .truncate()
                .min_w(0.0),
        )
}

/// Whether the links are of more than one repository.
fn repositories<'a>(links: impl Iterator<Item = &'a Link>) -> usize {
    let found: HashSet<(&str, &str)> = links
        .map(|link| (link.host.as_str(), link.repository.as_str()))
        .collect();
    found.len()
}

fn link_button(look: &Look, key: &str, variant: Variant) -> El {
    Button::new("Link pull request")
        .variant(variant)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            act(app, Main::open_link_dialog);
            tx.focus_when_shown(FIELD, false);
        })
        .key(key.to_owned())
}

/// The panel's tab.
pub fn panel(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let note = |title: &str, words: &str| {
        col()
            .key("linked-pulls-note")
            .grow(1.0)
            .items_center()
            .justify_center()
            .px(28.0)
            .gap(8.0)
            .child(icon(&icons::LINK, 20.0).color(look.muted))
            .child(text(title).font(SMALL_MEDIUM).color(look.title))
            .child(
                text(words)
                    .font(SMALL.lh(18.0))
                    .color(look.muted)
                    .wrap()
                    .center(),
            )
    };
    if !main.links_pulls() {
        return col().h_full().child(note(
            "Linked items unavailable",
            "The thread's environment is not available.",
        ));
    }
    let links = main.live_pulls();
    let shown: Vec<&Link> = thread_pulls::visible(&links).collect();
    let issues = !main.linked_issues().is_empty();
    if shown.is_empty() && !issues {
        return col().h_full().child(
            note(
                "No linked pull requests",
                "Pull requests the agent opens from this thread land here. Link one yourself from \
                 a URL or a number.",
            )
            .child(link_button(look, "link-pull-first", Variant::Secondary)),
        );
    }
    let lines = thread_pulls::sorted(&links, main.thread_pulls.sort);
    let several = repositories(shown.iter().copied()) > 1;
    let chains = thread_pulls::chains(&links).len();
    let shared = shown
        .first()
        .filter(|_| !several)
        .map(|one| one.repository.clone());
    // Under the issues the pull requests have a heading of their own.
    let titled = issues && !shown.is_empty();
    let header = (titled || shared.is_some() || chains > 1).then(|| {
        row()
            .key("linked-pulls-head")
            .h(32.0)
            .pl(if titled { 8.0 } else { 14.0 })
            .pr(8.0)
            .gap(10.0)
            .items_center()
            .children(titled.then(|| text("Pull requests").font(TINY).color(look.muted)))
            .child(
                text(shared.unwrap_or_default())
                    .font(TINY.mono())
                    .color(look.muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .children((chains > 1).then(|| sort_menu(look, main).build(&look.kit, &mut Vec::new())))
    });
    let open_count = shown
        .iter()
        .filter(|link| link.snapshot.as_ref().is_none_or(|one| one.state == "open"))
        .count();
    let footer = row()
        .key("linked-pulls-foot")
        .h(40.0)
        .pl(14.0)
        .pr(8.0)
        .gap(8.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(
            text(if shown.is_empty() {
                String::new()
            } else {
                counted(&shown, open_count, app.now)
            })
            .font(TINY)
            .color(look.muted)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
        )
        .child(link_button(look, "link-pull", Variant::Ghost));
    let above = issues.then(|| {
        col()
            .key("linked-issues")
            .role("region")
            .label("Linked issues")
            .gap(2.0)
            .child(
                col()
                    .px(8.0)
                    .py(4.0)
                    .child(text("Issues").font(TINY).color(look.muted)),
            )
            .children(crate::issue_links_view::panel(look, main))
    });
    // Without issues the heading stays where it is while the list scrolls.
    let (fixed, inside) = if issues {
        (None, header.filter(|_| titled))
    } else {
        (header, None)
    };
    col()
        .h_full()
        .children(fixed)
        .child(
            col()
                .key("linked-pulls")
                .role("region")
                .label("Linked pull requests")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .padding(6.0)
                .gap(2.0)
                .children(above)
                .children(inside)
                .children(
                    lines
                        .iter()
                        .map(|one| line(look, main, one, several, app.now)),
                ),
        )
        .child(footer)
}

/// `3 linked · 2 open · synced 5m ago`.
fn counted(links: &[&Link], open: usize, now: Millis) -> String {
    let mut words = format!("{} linked · {open} open", links.len());
    let synced = links
        .iter()
        .filter_map(|link| link.snapshot.as_ref()?.synced_at.as_deref())
        .max();
    if let Some(synced) = synced {
        words = format!("{words} · synced {}", issues::ago(synced, now));
    }
    words
}

/// What the tab's menus open, drawn above everything.
pub fn menus(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if main.surface() != Some(&Surface::PullRequests) {
        return;
    }
    let look = app.look(dark);
    if main.thread_pulls.sorting {
        sort_menu(look, main).build_overlay(&look.kit, layer);
    }
    if let Some(open) = main.linked_menu() {
        let links = main.linked_pulls();
        if let Some(link) = links.iter().find(|link| Which::of(link).key() == open) {
            let mut menu = row_menu(look, main, link);
            if let Some(at) = main.linked_menu_at() {
                menu = menu.at(at.x, at.y);
            }
            menu.build_overlay(&look.kit, layer);
        }
    }
}

fn reference(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.link_dialog_mut() {
            Some(dialog) => &mut dialog.reference,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// Return links what the field names.
fn key(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if event.key != Key::Enter {
        return false;
    }
    act(app, Main::submit_link);
    true
}

/// "Link pull request".
pub fn dialog(app: &App, main: &Main, dark: bool) -> Option<El> {
    let dialog = main.link_dialog()?;
    let look = app.look(dark);
    let resolved = main.link_resolved();
    let written = dialog.reference.text.trim();
    let wrong = match &resolved {
        _ if !dialog.dirty => None,
        _ if written.is_empty() => Some("Paste a pull request URL or enter 123 / #123.".to_owned()),
        None => Some("Use a pull request URL, 123, or #123.".to_owned()),
        Some(Resolved::Error(why)) => Some(why.clone()),
        Some(Resolved::Link { .. }) => None,
    };
    let found = match &resolved {
        Some(Resolved::Link {
            host,
            repository,
            number,
            url,
        }) => Some((format!("{host}/{repository} #{number}"), url.clone())),
        _ => None,
    };
    let pending = dialog.pending();
    let field = TextInput::new(&dialog.reference)
        .label("Pull request URL or number")
        .placeholder("Pull request URL or #42")
        .width(None)
        .height(34.0)
        .text_style(SMALL.mono())
        .leading_icon(&icons::LINK)
        .leading_icon_size(14.0)
        .on_change(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            act(app, |main| {
                main.link_reference_typed();
                if let Some(dialog) = main.link_dialog_mut() {
                    dialog.dirty = true;
                }
                if let Some(due) = main.preview_tick(now) {
                    tx.wake_at_unix_key(crate::app::pullwork::WAKE, due);
                }
            });
        })
        .on_edit(reference)
        .build(&look.kit)
        .key(FIELD)
        .autofocus()
        .on_key_preview(key);
    let said = |words: String, color: Color| text(words).font(TINY.lh(16.0)).color(color).wrap();
    let link = Button::new(if pending { "Linking..." } else { "Link" })
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(pending || found.is_none())
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::submit_link))
        .key("link-pull-submit");
    let cancel = Button::new("Cancel")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::close_link_dialog))
        .key("link-pull-cancel");
    let card = col()
        .key("link-pull-dialog")
        .role("dialog")
        .label("Link pull request")
        .w(440.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| act(app, Main::close_link_dialog))
        .child(
            col()
                .key("link-pull-head")
                .gap(4.0)
                .child(text("Link pull request").font(TITLE).color(look.text))
                .child(said(
                    "Paste a pull request URL or enter 123 / #123.".to_owned(),
                    look.muted,
                )),
        )
        .child(col().key("link-pull-field").child(field))
        .children(
            found
                .as_ref()
                .map(|(words, url)| crate::pullwork_view::preview(look, main, url, words)),
        )
        .children(wrong.or_else(|| dialog.error.clone()).map(|why| {
            col()
                .key("link-pull-wrong")
                .role("alert")
                .label(why.clone())
                .child(said(why, look.failed))
        }))
        .child(
            row()
                .key("link-pull-buttons")
                .gap(8.0)
                .child(el().grow(1.0))
                .child(cancel)
                .child(link),
        );
    Some(
        col()
            .key("link-pull-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(24.0)
            .pt(96.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(card),
    )
}
