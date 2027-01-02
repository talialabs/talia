//! The dialog that links several machines at once (`LinkSeveralEnvironments.tsx`): which machines,
//! in which direction and with what access. Its "Link" links what was on the screen, see
//! `app/link_several.rs`.

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use talia_native_client::link_batch::{Blocked, Links};
use talia_native_client::linking;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;
use talia_native_parts::choices::{Choice, Segmented};

use crate::app::App;
use crate::app::link_several::{Dialog, Failure, Outcome, Row};
use crate::handoff_view::said;
use crate::link_level_view;
use crate::linking_view::{card, over};
use crate::look::{Look, SMALL, TINY};

fn small(look: &Look, key: &str, words: &str, off: bool, press: impl Fn(&mut App) + 'static) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .disabled(off)
        .build(look.paint())
        .on_press(press)
        .key(key.to_owned())
}

fn title(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

/// Where a machine is tried, the first with how many come after it.
fn addresses(urls: &[String]) -> String {
    let mut to = urls.first().cloned().unwrap_or_default();
    match urls.len() {
        0 | 1 => {}
        2 => to.push_str(" and 1 more address"),
        some => to.push_str(&format!(" and {} more addresses", some - 1)),
    }
    to
}

fn machines(number: usize) -> String {
    match number {
        1 => "1 machine".to_owned(),
        more => format!("{more} machines"),
    }
}

/// The dialog, and its list where that is open.
pub(crate) fn dialog(look: &Look, app: &App, window: (f32, f32)) -> Vec<El> {
    let Some(open) = app.link_several.dialog.as_ref() else {
        return Vec::new();
    };
    let busy = open.busy();
    let known = app.machines.known.iter();
    let own = { known }.find(|one| one.environment_id == open.from);
    let there = app.screen_of(&open.from).map(|one| one.environment.clone());
    let Some(from) = there.or(own.map(|one| one.label.clone())) else {
        return Vec::new();
    };
    let rows = app.link_rows();
    let plan = app.link_plan();
    let lines = rows.iter().enumerate().map(|(at, one)| {
        // The edge of the list is under the last.
        let under = if at + 1 < rows.len() { 1.0 } else { 0.0 };
        line(look, open, &from, one).border_sides([0.0, 0.0, under, 0.0], look.line)
    });
    let list = match rows.is_empty() {
        true => said(
            if open.only.is_some() {
                "This app is not connected to any of the machines you picked."
            } else {
                "This app knows no other machines. Add them under Environments first."
            },
            look.muted,
        )
        .key("several-none"),
        false => col()
            .key("several-list")
            .role("group")
            .label("Machines")
            .max_h(260.0)
            .radius(8.0)
            .border(1.0, look.line)
            .scroll(ScrollSpec::default())
            .children(lines),
    };
    let sources = open.any_source.then(|| app.link_sources());
    let sources = sources.filter(|all| all.len() > 1).map(|all| {
        let one = |id: String, label: &str| {
            let on = id == open.from;
            let one = Choice::new(format!("several-from:{id}"), label, on);
            one.on_press(move |app: &mut App| app.link_several_from(&id))
        };
        col()
            .key("several-sources")
            .gap(4.0)
            .child(title(look, "Link from"))
            .child(
                row().child(
                    Segmented::new("several-from", "Link from")
                        .choices(
                            all.into_iter()
                                .map(|machine| one(machine.environment_id, &machine.label)),
                        )
                        .disabled(busy)
                        .build(look.paint()),
                ),
            )
    });
    let can_all = rows
        .iter()
        .any(|one| one.blocked.is_none() && !linked(open, one));
    let heading = row()
        .key("several-heading")
        .items_center()
        .child(title(look, "Machines").grow(1.0))
        .child(small(
            look,
            "several-all",
            "Select all or none",
            busy || !can_all,
            App::pick_all_for_link,
        ));
    // The list opens over the dialog, so it goes into the layer after it.
    let mut over_all = Vec::new();
    let asks = format!("What agents on {from} may do there");
    let leveling = open.leveling;
    let level = link_level_view::list("several-access", open.access, false, look)
        .label(&asks)
        .open(leveling)
        .disabled(busy)
        .on_toggle(move |app: &mut App| {
            app.edit_link_several(|open| open.leveling = !leveling);
        })
        .on_close(|app: &mut App| app.edit_link_several(|open| open.leveling = false))
        .on_choose(|app: &mut App, id, _: &mut Tx| {
            let level = link_level_view::level(id);
            app.edit_link_several(|open| {
                open.leveling = false;
                open.access = level.unwrap_or(open.access);
            });
        })
        .build(&look.kit, &mut over_all);
    let access = col()
        .key("several-access-row")
        .gap(4.0)
        .child(title(look, asks))
        .child(row().child(link_level_view::button(look, level)))
        .child(said(link_level_view::meaning(open.access), look.muted));
    let card = card(
        look,
        "several-dialog",
        "dialog",
        &format!("Link several machines from {from}"),
    )
    .w((window.0 - 48.0).min(520.0))
    // All of it can be read in a low window too: "Link" is at its end.
    .max_h(window.1 - 48.0)
    .scroll(ScrollSpec::default())
    .modal(true, App::close_link_several)
    .child(said(
        format!(
            "Agents on {from} can then launch, message and wait on threads on each machine you \
             pick. Each appears under Authorized clients in that machine's Sharing & access, \
             where it can be revoked."
        ),
        look.muted,
    ))
    .children(sources)
    .children((!rows.is_empty()).then_some(heading))
    .children(checking(look, app))
    .child(list)
    .children(unlisted(look, open))
    .child(access)
    .children(back(look, open, &from, &rows))
    .children(came(look, open, &rows))
    .child(buttons(look, open, &rows, plan));
    let mut all = vec![over(look, "several-over", card)];
    all.extend(over_all);
    all
}

fn linked(open: &Dialog, one: &Row) -> bool {
    let outcome = open.outcomes.get(&one.machine.environment_id);
    matches!(outcome, Some(Outcome::Linked(_)))
}

/// One machine: the direction, the access and the address if it is picked, else why it cannot be,
/// and what came of it.
fn line(look: &Look, open: &Dialog, from: &str, one: &Row) -> El {
    let id = one.machine.environment_id.clone();
    let label = &one.machine.label;
    let outcome = open.outcomes.get(&id);
    let whole = |failure: &Failure| match &failure.why {
        Some(why) => format!("{}: {why}", failure.what),
        None => failure.what.to_owned(),
    };
    let (status, tone) = if one.under_way {
        ("Linking…".to_owned(), look.muted)
    } else {
        match (outcome, one.blocked) {
            (Some(Outcome::Linked(None)), _) => ("Linked".to_owned(), look.done),
            (Some(Outcome::Linked(Some(Ok(())))), _) => ("Linked both ways".to_owned(), look.done),
            (Some(Outcome::Linked(Some(Err(why)))), _) => (
                format!("Linked one way. The link back failed. {}", whole(why)),
                look.failed,
            ),
            // The link was made after all.
            (_, Some(Blocked::Linked)) => (Blocked::Linked.words().to_owned(), look.muted),
            (Some(Outcome::Failed(why)), _) => (whole(why), look.failed),
            (None, Some(why)) => (why.words().to_owned(), look.muted),
            (None, None) => (String::new(), look.muted),
        }
    };
    let off = open.busy() || one.blocked.is_some() || linked(open, one);
    let pick = id.clone();
    let access = { linking::ACCESS.iter() }
        .find(|(value, ..)| *value == open.access)
        .map_or("", |one| one.1);
    let goes = one.picked.then(|| {
        let to = addresses(&one.machine.urls);
        let both = one.back && open.back;
        let direction = if both {
            format!("{from} to {label}, and {label} to {from}")
        } else {
            format!("{from} to {label}")
        };
        said(format!("{direction} · {access} · {to}"), look.text).key(format!("several-goes:{id}"))
    });
    col()
        .key(format!("several:{id}"))
        .px(12.0)
        .py(8.0)
        .gap(4.0)
        .child(
            Checkbox::new(one.picked || one.under_way)
                .label(label.as_str())
                .wrap()
                .disabled(off)
                .on_toggle(move |app: &mut App| app.pick_for_link(&pick))
                .build(look.paint())
                .key(format!("several-pick:{id}")),
        )
        .children(goes)
        .children((!status.is_empty()).then(|| {
            said(status, tone)
                .role("status")
                .key(format!("several-status:{id}"))
        }))
}

/// The links there are, while they are not known.
fn checking(look: &Look, app: &App) -> Option<El> {
    let open = app.link_several.dialog.as_ref()?;
    if !open.busy() && !app.may_link_from(&open.from) {
        return Some(
            said(
                "The machine to link from is not connected, or your session there may not link \
                 machines.",
                look.failed,
            )
            .role("alert")
            .key("several-source-away"),
        );
    }
    match app.link_several_links()? {
        Links::Loaded(_) => None,
        Links::Loading if open.busy() => None,
        Links::Loading => Some(
            said("Checking which machines are already linked…", look.muted)
                .role("status")
                .key("several-checking"),
        ),
        Links::Failed(why) => Some(
            row()
                .key("several-unchecked")
                .role("alert")
                .gap(8.0)
                .items_center()
                .child(
                    text(format!(
                        "Could not check which machines are already linked, so none can be \
                         picked: {why}"
                    ))
                    .font(TINY)
                    .color(look.failed)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
                )
                .child(small(
                    look,
                    "several-retry",
                    "Retry",
                    false,
                    App::retry_link_lists,
                )),
        ),
    }
}

/// Picked on the map, and known only from another machine's link.
fn unlisted(look: &Look, open: &Dialog) -> Option<El> {
    let words = match open.need_codes {
        0 => return None,
        1 => "1 machine needs a pairing code, so it is not listed.".to_owned(),
        some => format!("{some} machines need a pairing code, so they are not listed."),
    };
    Some(said(words, look.muted).key("several-unlisted"))
}

fn back(look: &Look, open: &Dialog, from: &str, rows: &[Row]) -> Option<El> {
    if !open.busy() && !rows.iter().any(|one| one.back && !linked(open, one)) {
        return None;
    }
    let one_way = rows.iter().filter(|one| one.picked && !one.back).count();
    let stays = match one_way {
        _ if !open.back || open.busy() => String::new(),
        0 => String::new(),
        1 => " 1 machine stays one-way.".to_owned(),
        some => format!(" {some} machines stay one-way."),
    };
    Some(
        col()
            .key("several-back-row")
            .gap(2.0)
            .child(
                Checkbox::new(open.back)
                    .label(format!("Also link each machine back to {from}"))
                    .wrap()
                    .disabled(open.busy())
                    .on_toggle(|app: &mut App| {
                        app.edit_link_several(|open| open.back = !open.back);
                    })
                    .build(look.paint())
                    .key("several-back"),
            )
            .child(said(
                format!("Agents there can then work on {from} too, with the same access.{stays}"),
                look.muted,
            )),
    )
}

/// How the run went as a whole.
fn came(look: &Look, open: &Dialog, rows: &[Row]) -> Option<El> {
    if open.busy() || open.outcomes.is_empty() {
        return None;
    }
    let all = open.outcomes.len();
    let outcomes = || open.outcomes.values();
    // One without an answer can have been made: the links that were read since say so.
    let made = |id: &String| {
        let row = { rows.iter() }.find(|one| one.machine.environment_id == *id);
        row.is_some_and(|one| one.blocked == Some(Blocked::Linked))
    };
    let failed =
        { open.outcomes.iter() }.filter(|(id, one)| matches!(one, Outcome::Failed(_)) && !made(id));
    let one_way = { outcomes() }.filter(|one| matches!(one, Outcome::Linked(Some(Err(_)))));
    let (failed, one_way) = (failed.count(), one_way.count());
    let mut words = match failed {
        0 => format!("Linked {}.", machines(all)),
        _ => format!(
            "Linked {} of {all}. The ones that failed stay selected, so you can try them again.",
            all - failed
        ),
    };
    if one_way > 0 {
        words.push_str(&format!(" {} could not link back.", machines(one_way)));
    }
    Some(
        text(words)
            .key("several-came")
            .role("status")
            .font(SMALL)
            .color(look.text)
            .wrap(),
    )
}

fn buttons(
    look: &Look,
    open: &Dialog,
    rows: &[Row],
    plan: Option<crate::app::link_several::Plan>,
) -> El {
    let busy = open.busy();
    let ended = !open.outcomes.is_empty();
    let close = Button::new(if ended && !busy { "Done" } else { "Cancel" })
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .disabled(busy)
        .build(look.paint())
        .on_press(App::close_link_several)
        .key("several-close");
    let words = match &plan {
        _ if busy => "Linking…".to_owned(),
        Some(plan) => format!("Link {}", machines(plan.to.len())),
        None => "Link".to_owned(),
    };
    let done = |one: &Row| linked(open, one) || one.blocked == Some(Blocked::Linked);
    let left = ended && !busy && rows.iter().all(done);
    let link = (!left).then(|| {
        let off = plan.is_none();
        Button::new(words)
            .variant(Variant::Default)
            .size(Size::Compact)
            .disabled(off)
            .build(look.paint())
            // What is on the screen now, and not what there is when the press arrives.
            .on_press(move |app: &mut App| {
                if let Some(plan) = &plan {
                    app.link_planned(plan);
                }
            })
            .key("several-link")
    });
    row()
        .key("several-buttons")
        .gap(8.0)
        .pt(6.0)
        .child(el().grow(1.0))
        .child(close)
        .children(link)
}
