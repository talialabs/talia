//! The settings page "Linked machines" (`LinkedEnvironmentsSettings`): the list, linking another
//! machine and forgetting one.

use std::collections::BTreeSet;

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Select, SelectOption, TextInput};
use talia_native_client::handoff::{Health, Link};
use talia_native_client::linking;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::link_one::{Away, Choice, Held, Shown, Way};
use crate::app::linking::{Form, Pick, Question};
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::glance_view::machine_sign;
use crate::handoff_view::said;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::opened::opened;
use crate::settings_page::outlined;

const ADDRESS: &str = "link-address";
const CODE: &str = "link-code";
/// A list of machines to pick from, and what it does.
pub(crate) struct Machines<'a> {
    pub choices: &'a [Choice],
    pub current: Option<&'a str>,
    pub open: bool,
    pub busy: bool,
    pub list: fn(&mut Main, bool),
    pub pick: fn(&mut Main, Pick),
}

/// In the list of machines: what is not one of them.
pub(crate) const ANOTHER: &str = "another-address";

fn act(app: &mut App, act: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        act(main);
    }
}

pub fn page(look: &Look, app: &App, main: &Main) -> El {
    let now = app.now;
    // The page is drawn from the server it is about.
    let server = app.shown_server();
    // One other machine is linked by itself.
    let several = app.machines.known.len() > 2;
    let note = |words: &str| text(words.to_owned()).font(SMALL).color(look.muted).wrap();
    let may = main.may_link();
    let add = || {
        row()
            .key("link-head")
            .gap(8.0)
            .child(el().grow(1.0))
            .children(several.then(|| {
                let from = server.to_owned();
                Button::new("Link several…")
                    .variant(Variant::Secondary)
                    .size(Size::Compact)
                    .build(look.paint())
                    .on_press(move |app: &mut App| {
                        app.link_several(&from, BTreeSet::new(), false);
                    })
                    .key("link-several")
            }))
            .child(
                Button::new("Link a machine")
                    .variant(Variant::Default)
                    .size(Size::Compact)
                    .build(look.paint())
                    .on_press(|app: &mut App| act(app, Main::ask_link))
                    .key("link-add"),
            )
    };
    match &main.handoff.links {
        None => note("Loading linked machines…").role("status"),
        Some(Err(why)) => text(why.clone())
            .role("alert")
            .font(SMALL)
            .color(look.failed)
            .wrap(),
        Some(Ok(listed)) => {
            let body = if listed.is_empty() {
                note(
                    "No linked machines. Link another machine, such as a server, so that agents \
                     here can work there and threads can move there.",
                )
                .key("link-none")
            } else {
                let rows = listed.iter().map(|one| {
                    let forgetting = main.handoff.link.forgetting.contains(&one.environment_id);
                    link(look, one, &one.health(now), may.then_some(forgetting))
                });
                crate::settings_page::card(look, rows.collect()).key("link-list")
            };
            col().gap(12.0).children(may.then(add)).child(body)
        }
    }
}

/// `forgetting`: None where this session may not forget it.
fn link(look: &Look, link: &Link, health: &Health, forgetting: Option<bool>) -> El {
    let dot = match health {
        Health::Reachable(None) => look.done,
        Health::Reachable(Some(_)) => look.waiting,
        Health::Expired | Health::Failing(_) => look.failed,
        Health::Unreachable(_) => look.faint,
    };
    let status = health.words();
    let access = link.access_words();
    let urls = link.urls.join(", ");
    let id = link.environment_id.clone();
    let forget = forgetting.map(|busy| {
        Button::new(if busy { "Forgetting…" } else { "Forget" })
            .variant(Variant::DestructiveOutline)
            .size(Size::Compact)
            .disabled(busy)
            .build(look.paint())
            .on_press(move |app: &mut App| act(app, |main| main.ask_forget_machine(&id)))
            .key(format!("link-forget:{}", link.environment_id))
    });
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
                .child(
                    text(link.label.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                ),
        )
        .child(said(format!("{status} · {access}"), look.muted))
        .child(text(urls).font(TINY).color(look.faint).truncate());
    row()
        .key(format!("linked:{}", link.environment_id))
        .role("group")
        .label(format!("{} ({access}): {status}", link.label))
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(about)
        .children(forget)
}

/// A card over the window that darkens what is under it.
pub(crate) fn over(key: &str, card: El) -> El {
    col()
        .key(key.to_owned())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .fill(Color::BLACK.alpha(0.35))
        .hit()
        .child(card)
}

pub(crate) fn card(look: &Look, key: &str, role: &'static str, title: &str) -> El {
    col()
        .key(key.to_owned())
        .role(role)
        .label(title.to_owned())
        .w(440.0)
        .max_w_full()
        .padding(20.0)
        .gap(10.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(text(title.to_owned()).font(TITLE).color(look.title).wrap())
}

fn labelled(look: &Look, key: &str, name: &str, field: El) -> El {
    col()
        .key(key.to_owned())
        .gap(4.0)
        .child(text(name.to_owned()).font(TINY).color(look.muted))
        .child(field)
}

/// The machines to pick from, then "Another address…" (`LinkMachineSelect`).
pub(crate) fn machines(look: &Look, all: &Machines, over: &mut Vec<El>) -> El {
    let about = |one: &Choice| match (one.linked, one.of_account, one.connected) {
        (true, ..) => Some("Linked"),
        (_, true, _) => Some("Talia Connect"),
        (.., false) => Some("Not connected"),
        _ => None,
    };
    let options = { all.choices.iter() }.map(|one| {
        // The list draws no second text, so it is said with the name.
        let mut label = one.machine.label.clone();
        // Two machines can have the same name.
        let others = all.choices.iter();
        if others.filter(|other| other.machine.label == label).count() > 1 {
            let address = one
                .machine
                .urls
                .first()
                .map_or("no address", String::as_str);
            label.push_str(&format!(" · {address}"));
        }
        if let Some(about) = about(one) {
            label.push_str(&format!(" · {about}"));
        }
        SelectOption::new(one.machine.environment_id.clone(), label)
    });
    let options: Vec<SelectOption> = options
        .chain([SelectOption::new(ANOTHER, "Another address…")])
        .collect();
    let labels: Vec<(String, String)> = { all.choices.iter() }
        .map(|one| {
            (
                one.machine.environment_id.clone(),
                one.machine.label.clone(),
            )
        })
        .collect();
    let signs: Vec<_> = { all.choices.iter() }
        .map(|one| (one.machine.environment_id.clone(), machine_sign(one.sign)))
        .collect();
    let muted = look.muted;
    let (open, to_list, to_pick) = (all.open, all.list, all.pick);
    let list = Select::options("link-machine", options)
        .label("Machine")
        .placeholder("Choose a machine")
        .option_leading(move |one| {
            let sign = { signs.iter() }.find(|(id, _)| id == one.id)?.1;
            Some(icon(sign, 14.0).color(muted))
        })
        .current(all.current)
        .open(open)
        .disabled(all.busy)
        .on_toggle(move |app: &mut App| act(app, |main| to_list(main, !open)))
        .on_close(move |app: &mut App| act(app, |main| to_list(main, false)))
        .on_choose(move |app: &mut App, id, _: &mut Tx| {
            let of_list = { labels.iter() }.find(|one| one.0 == id);
            let pick = match of_list {
                Some((id, label)) => Pick::Machine {
                    id: id.clone(),
                    label: label.clone(),
                },
                None => Pick::Address,
            };
            act(app, |main| to_pick(main, pick));
        })
        .build(&look.kit, over);
    labelled(
        look,
        "link-machine-row",
        "Machine",
        row().child(outlined(look, list)),
    )
}

/// Why this app cannot make the code there now (`LinkPairingWait`).
/// `by_hand`: "Use a pairing code instead", told the machine.
pub(crate) fn waits(
    look: &Look,
    (id, away): (&str, &Away),
    busy: bool,
    by_hand: fn(&mut Main, &str),
) -> El {
    let reconnect = away.reconnect.then(|| {
        let id = id.to_owned();
        Button::new("Reconnect")
            .variant(Variant::Secondary)
            .size(Size::Compact)
            .disabled(busy)
            .build(look.paint())
            .on_press(move |app: &mut App| app.reconnect_machine(&id))
            .key("link-reconnect")
    });
    let id = id.to_owned();
    let by_hand = Button::new("Use a pairing code instead")
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .disabled(busy)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, |main| by_hand(main, &id)))
        .key("link-by-hand");
    col()
        .key("link-away")
        .role("status")
        .label(away.title.clone())
        .gap(4.0)
        .child(said(away.title.clone(), look.text))
        .children({ away.detail.clone() }.map(|words| said(words, look.muted)))
        .child(
            row()
                .gap(6.0)
                .flex_wrap()
                .children(reconnect)
                .child(by_hand),
        )
}

/// The app makes the code itself.
pub(crate) fn made(look: &Look, label: &str) -> El {
    said(
        format!("This app gets the pairing code from {label} itself. There is nothing to paste."),
        look.muted,
    )
    .key("link-made")
}

/// Whether it may is still asked.
pub(crate) fn checking(look: &Look, label: &str) -> El {
    said(format!("Checking access on {label}…"), look.muted)
        .role("status")
        .key("link-checking")
}

/// Every address that goes along with the code.
pub(crate) fn goes(look: &Look, urls: &[String]) -> El {
    let all = urls.iter().map(|url| said(url.clone(), look.muted));
    col().key("link-goes").gap(2.0).children(all)
}

/// What a link that is there lets agents do.
pub(crate) fn access_of(held: &Held) -> &'static str {
    match held.access {
        "" => "an access this app does not know",
        access => access,
    }
}

/// A link that is there, which another one replaces.
pub(crate) fn replaces(look: &Look, held: &Held) -> El {
    let access = access_of(held);
    said(
        format!(
            "{} is linked already, with: {access}. Linking again replaces that with the access \
             you pick.",
            held.label
        ),
        look.waiting,
    )
    .key("link-renews")
}

/// Nothing is linked before it is known what is linked already.
pub(crate) fn unlisted(look: &Look, why: Option<&str>) -> El {
    let Some(why) = why else {
        let words = "Looking at what is linked already…";
        return said(words, look.muted).role("status").key("link-unlisted");
    };
    let again = Button::new("Try again")
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::ask_links_anew))
        .key("link-lists-again");
    let words = format!("Could not see what is linked already. {why}");
    col()
        .key("link-unlisted")
        .role("alert")
        .label(words.clone())
        .gap(4.0)
        .child(said(words, look.failed))
        .child(row().child(again))
}

fn form(
    look: &Look,
    main: &Main,
    form: &Form,
    (server, shown): (&str, &Shown),
    over_all: &mut Vec<El>,
) -> El {
    let picked = shown.picked.as_ref().map(|one| &one.machine);
    let send = {
        let (server, drawn) = (server.to_owned(), shown.drawn());
        move |app: &mut App| app.link_from_form(&server, &drawn)
    };
    let (on_address, on_code) = (send.clone(), send.clone());
    let address = TextInput::new(&form.address)
        .label("Address")
        .placeholder("https://box.example.ts.net")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| {
            app.field(|main| {
                main.handoff
                    .link
                    .form
                    .as_mut()
                    .map(|form| &mut form.address)
            })
        })
        .disabled(form.busy)
        .on_change(|app: &mut App, _: &mut Tx| act(app, Main::link_address_changed))
        .on_submit(move |app: &mut App, _: &mut Tx| on_address(app))
        .build(&look.kit)
        .key(ADDRESS);
    let code = TextInput::new(&form.code)
        .secure()
        .disabled(form.busy)
        .label("Pairing code")
        .placeholder(match picked {
            Some(_) => "Paste the code",
            None => "From Sharing & access there, or talia pair",
        })
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| {
            app.field(|main| main.handoff.link.form.as_mut().map(|form| &mut form.code))
        })
        .on_submit(move |app: &mut App, _: &mut Tx| on_code(app))
        .build(&look.kit)
        .key(CODE);
    // What is still to be typed has the keyboard.
    let (address, code) = if form.opened_with_address() || !shown.address {
        (address, opened(code, CODE))
    } else {
        (address.autofocus(), code)
    };
    let choices = linking::ACCESS.iter().map(|(value, name, _)| {
        let on = *value == form.access;
        let value: &'static str = value;
        Button::new(*name)
            .variant(if on {
                Variant::Default
            } else {
                Variant::Secondary
            })
            .size(Size::Xs)
            .disabled(form.busy)
            .build(look.paint())
            .on_press(move |app: &mut App| act(app, |main| main.pick_link_access(value)))
            .key(format!("link-access:{value}"))
            .checked(on)
    });
    let meaning = linking::ACCESS
        .iter()
        .find(|(value, ..)| *value == form.access)
        .map_or("", |one| one.2);
    let from = form.from.as_deref();
    // On the map nothing else on the window says who links and to whom.
    let title = match (from, form.to()) {
        (Some(from), Some((_, to))) => format!("Link {from} to {to}"),
        (Some(from), None) => format!("Link {from} to another machine"),
        (None, Some((_, to))) => format!("Link {} to {to}", main.environment),
        (None, None) => "Link another machine".to_owned(),
    };
    let whose = from.map_or_else(
        || "agents here".to_owned(),
        |from| format!("agents on {from}"),
    );
    let there = match form.to() {
        Some((_, to)) => format!("on {to}"),
        None => "there".to_owned(),
    };
    let renews = match &shown.held {
        Some(held) => Some(replaces(look, held)),
        // One that has expired.
        None => form.renews().then(|| {
            said(
                "Already linked. Linking again renews it with the access you pick.",
                look.muted,
            )
            .key("link-renews")
        }),
    };
    let lacks = shown.address && form.lacks_address();
    let lacking = form.to().filter(|_| lacks).map(|(_, to)| {
        said(
            format!(
                "This app has no address for {to} that another machine can reach. Enter its \
                 https or Tailscale address."
            ),
            look.muted,
        )
        .key("link-lacks-address")
    });
    let destination = linking::destination(&form.address.text);
    let warning = (shown.address && !destination.is_empty()).then(|| {
        col()
            .key("link-warning")
            .role("note")
            .label(format!("Check this address: {destination}"))
            .gap(2.0)
            .child(said(
                "Check this address: the pairing code you paste is sent there.",
                look.waiting,
            ))
            .child(said(destination.clone(), look.text))
    });
    let send = Button::new(if form.busy { "Linking…" } else { "Link" })
        .variant(Variant::Default)
        .size(Size::Compact)
        .disabled(!shown.ready)
        .build(look.paint())
        .on_press(send)
        .key("link-send");
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .disabled(form.busy)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::close_link))
        .key("link-cancel");
    let all = Machines {
        choices: &shown.choices,
        current: match (picked, &form.pick) {
            (Some(one), _) => Some(one.environment_id.as_str()),
            (None, Some(Pick::Address)) => Some(ANOTHER),
            _ => None,
        },
        open: form.choosing,
        busy: form.busy,
        list: Main::list_link_machines,
        pick: Main::pick_link,
    };
    let machines = (!shown.choices.is_empty()).then(|| machines(look, &all, &mut *over_all));
    let address = shown
        .address
        .then(|| labelled(look, "link-address-row", "Address", address));
    let code = match &shown.way {
        None => None,
        Some(Way::Made) => picked.map(|one| made(look, &one.label)),
        Some(Way::Checking) => picked.map(|one| checking(look, &one.label)),
        Some(Way::Away(away)) => picked.map(|one| {
            let about = (one.environment_id.as_str(), away);
            waits(look, about, form.busy, |main, _| main.link_by_hand())
        }),
        Some(Way::Unlisted(why)) => Some(unlisted(look, why.as_deref())),
        Some(Way::Typed(why)) => Some(
            labelled(look, "link-code-row", "Pairing code", code)
                .children(why.clone().map(|why| said(why, look.muted)))
                .children(picked.map(|one| {
                    said(
                        format!(
                            "Create a link on {}: Settings → Sharing & access → Authorized \
                             clients → Create link, then paste its code here.",
                            one.label
                        ),
                        look.muted,
                    )
                })),
        ),
    };
    // Where the code goes is there to be read, whoever makes it.
    let goes = { picked.filter(|_| !shown.address) }.map(|one| goes(look, &one.urls));
    let card = card(look, "link-dialog", "dialog", &title)
        .modal(true, |app: &mut App| act(app, Main::close_link))
        .child(said(
            format!(
                "A{} can then launch, message and wait on threads there. It appears under \
                 Authorized clients in that environment's Sharing & access, where it can be \
                 revoked.",
                &whose[1..]
            ),
            look.muted,
        ))
        .children(machines)
        .children(goes)
        .children(renews)
        .children(address)
        .children(lacking)
        .children(warning)
        .children(code)
        .child(
            col()
                .key("link-access")
                .gap(4.0)
                .child(
                    text(format!("What {whose} may do {there}"))
                        .font(TINY)
                        .color(look.muted)
                        .wrap(),
                )
                .child(row().gap(6.0).flex_wrap().children(choices))
                .child(said(meaning, look.muted))
                .child(said(linking::ACCESS_LIMIT, look.muted)),
        )
        .child(
            row()
                .key("link-buttons")
                .gap(8.0)
                .pt(6.0)
                .child(el().grow(1.0))
                .child(cancel)
                .child(send),
        );
    over("link-over", card)
}

fn question(look: &Look, main: &Main, question: &Question) -> El {
    let label = &question.label;
    let under_way = main
        .moving_to(&question.environment_id, &question.listed)
        .map(|title| {
            said(
                format!("The thread “{title}” is on its way to {label}."),
                look.waiting,
            )
            .key("link-on-the-way")
        });
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::keep_link))
        .key("link-keep")
        .press_on_return()
        .autofocus();
    let id = question.environment_id.clone();
    let yes = Button::new("Forget")
        .variant(Variant::DestructiveOutline)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let (clock, double) = (tx.clock(), tx.double_click_interval());
            act(app, |main| main.forget(&id, clock, double));
        })
        .key(format!("link-forget-yes:{}", question.environment_id))
        .press_on_return();
    let title = match &question.from {
        Some(from) => format!("Forget the link from {from} to {label}?"),
        None => format!("Forget {label}?"),
    };
    let ends = match &question.from {
        Some(from) => format!(
            "Agents on {from} stop working on {label}, and their session there ends too if it \
             answers."
        ),
        None => format!(
            "Agents here stop working there, and their session on {label} ends too if it answers."
        ),
    };
    let card = card(look, "link-question", "alertdialog", &title)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            let clock = tx.clock();
            act(app, |main| main.forget_shown(clock));
        })
        .modal(false, |app: &mut App| act(app, Main::keep_link))
        .child(said(ends, look.muted))
        .children(under_way)
        .child(
            row()
                .key("link-question-buttons")
                .gap(8.0)
                .pt(6.0)
                .child(el().grow(1.0))
                .child(cancel)
                .child(yes),
        );
    over("link-question-over", card)
}

/// The dialog of this page that is open, and the list that is open over it.
pub fn dialog(app: &App, main: &Main, dark: bool) -> Vec<El> {
    if main.settings_page() != Some(Page::Links) {
        return Vec::new();
    }
    open(app, main, dark)
}

/// The same dialogs, opened from the map of machines for the server `main`.
pub fn on_map(app: &App, main: &Main, dark: bool) -> Vec<El> {
    open(app, main, dark)
}

fn open(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let (look, state) = (app.look(dark), &main.handoff.link);
    if let Some(asked) = &state.question {
        return vec![question(look, main, asked)];
    }
    // The dialog is drawn from the server that links.
    let server = app.shown_server();
    let (Some(open), Some(shown)) = (&state.form, app.link_form(server)) else {
        return Vec::new();
    };
    let mut lists = Vec::new();
    let dialog = form(look, main, open, (server, &shown), &mut lists);
    { [dialog].into_iter() }.chain(lists).collect()
}
