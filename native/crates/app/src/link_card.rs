//! The card of a machine the agent asks to be linked to, the line of one that was answered, and
//! the dialog that links (the web app's `LinkRequestCard.tsx`). What is typed lives in
//! `app/link.rs`.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{ButtonVariant, TextInput};
use talia_native_client::approval_text;
use talia_native_client::link_request::{Asked, State, Target, destination};
use talia_native_client::store::Machine;
use talia_native_client::thread::{Item, Kind};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::link::{Card, Dialog};
use crate::app::link_ask::Shown as Asking;
use crate::app::link_one::{Held, Way};
use crate::app::linking::Pick;
use crate::app::{App, Main};
use crate::ask;
use crate::icons;
use crate::link_level_view;
use crate::linking_view::{self, ANOTHER, Machines};
use crate::look::{Look, SMALL, TITLE};
use crate::pill_view::still_where;
use crate::rows::Shown;
use crate::sign_in_view::{alert, button, renamed_over_window, strong, words};

pub fn view(item: &Item, asked: &Asked, shown: &Shown) -> El {
    match shown.link_cards.card(&item.id) {
        Some(card) if asked.state == State::Pending => pending(
            &item.id,
            asked,
            card,
            shown.link_cards.allowed(),
            shown.machines,
            shown.look,
            (false, shown.links.no_answer_now()),
        ),
        _ => line(asked, shown.look),
    }
}

/// The card of an item that asks and can be answered, above the message field.
pub(crate) fn above(app: &App, main: &Main, item: &Item, look: &Look, in_pill: bool) -> Option<El> {
    let Kind::Link(asked) = &item.kind else {
        return None;
    };
    let card = (main.link_cards.card(&item.id)).filter(|_| asked.state == State::Pending)?;
    let allowed = main.link_cards.allowed();
    let machines = &app.machines.known;
    let stands = (in_pill, main.no_answer_now());
    Some(pending(
        &item.id, asked, card, allowed, machines, look, stands,
    ))
}

fn line(asked: &Asked, look: &Look) -> El {
    let sign: &'static Icon = match asked.state {
        State::Pending | State::Elsewhere => &icons::LINK,
        State::Linked { .. } => &icons::CHECK,
        State::Failed(_) => &icons::CLOSE,
        State::Declined | State::Ended => &icons::MINUS,
    };
    row()
        .py(6.0)
        .gap(8.0)
        .child(el().pt(1.0).child(icon(sign, 14.0).color(look.muted)))
        .child(
            text(asked.state.outcome())
                .font(SMALL)
                .color(look.muted)
                .grow(1.0)
                .wrap_anywhere()
                .selectable(true),
        )
}

/// What this app calls the environment the agent named, when it knows it.
fn named<'a>(asked: &Asked, machines: &'a [Machine]) -> Option<&'a str> {
    let id = asked.machine.as_deref()?;
    let known = machines.iter().find(|one| one.environment_id == id);
    known.map(|one| one.label.as_str())
}

fn title(asked: &Asked, machines: &[Machine]) -> String {
    match (&asked.url, named(asked, machines)) {
        (Some(_), _) => format!("Link {} to this environment", asked.target()),
        (None, Some(label)) => format!("Link {label} to this environment"),
        (None, None) => "Link a machine to this environment".to_owned(),
    }
}

/// The agent named an environment this app cannot put a name to.
fn unknown(asked: &Asked, machines: &[Machine], look: &Look) -> Option<El> {
    let unknown = asked.machine.is_some() && named(asked, machines).is_none();
    unknown.then(|| {
        let said = "The agent named a machine this app does not know.";
        row().key("unknown-machine").child(words(look, said))
    })
}

/// `away`: why nothing can be answered now.
fn pending(
    item: &str,
    asked: &Asked,
    card: &Card,
    allowed: bool,
    machines: &[Machine],
    look: &Look,
    (in_pill, away): (bool, Option<&str>),
) -> El {
    let title = approval_text::named(&title(asked, machines));
    let head = row()
        .gap(8.0)
        .items_center()
        .child(icon(&icons::LINK, 16.0).color(look.waiting))
        .child(
            text(title.clone())
                .font(TITLE)
                .color(look.text)
                .grow(1.0)
                .wrap_anywhere(),
        );
    let reason = (!asked.reason.trim().is_empty()).then(|| {
        crate::approval::exact(look, &asked.reason)
            .key("reason")
            .font(SMALL)
            .color(look.muted)
    });
    // The words the agent named the machine with, for the user to know it by.
    let hint = (asked.hint.as_deref())
        .filter(|hint| asked.url.is_none() && !hint.trim().is_empty())
        .map(|hint| {
            row().key("hint").child(words(
                look,
                approval_text::named(&format!("Machine: {hint}")),
            ))
        });
    let error = (card.error.as_deref()).map(|error| row().key("error").child(alert(look, error)));
    let actions = if allowed {
        let (declining, opening) = (item.to_owned(), item.to_owned());
        let review = match (&asked.url, &asked.machine) {
            (None, None) => "Choose machine…",
            _ => "Review link…",
        };
        // Without a connection they keep their place, and the keyboard.
        let away = away.filter(|_| !card.busy);
        let button = |words: &str, variant: Variant| {
            let button = Button::new(words).variant(variant).size(Size::Compact);
            match away {
                Some(away) => button.unavailable(true).help(away),
                None => button,
            }
        };
        let decline = button("Decline", Variant::Ghost)
            .disabled(card.busy)
            .build(look.paint())
            .key("decline");
        let review = button(review, Variant::Default)
            .disabled(card.busy)
            .build(look.paint())
            .key("review");
        let [decline, review] = match away {
            Some(_) => [decline, review].map(ask::reached),
            None => [
                decline.on_press(still_where(in_pill, move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.decline_link(&declining);
                    }
                })),
                review.on_press(move |app: &mut App| app.review_link(&opening)),
            ],
        };
        row()
            .key("actions")
            .gap(6.0)
            .justify_end()
            .child(decline)
            .child(review)
    } else {
        row().key("not-allowed").child(words(
            look,
            "Only a session that manages access here can answer this.",
        ))
    };
    col().py(6.0).child(
        col()
            .key("link")
            .role("group")
            .label(title)
            .padding(12.0)
            .gap(10.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line)
            .child(head)
            .children(reason)
            .children(hint)
            .children(unknown(asked, machines, look))
            .children(error)
            .child(actions),
    )
}

/// The dialog, over everything else.
pub fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let (Some(open), Some(shown)) = (main.link_cards.dialog(), app.link_asked(app.shown_server()))
    else {
        return;
    };
    let look = app.look(dark);
    let here = match main.environment.trim() {
        "" => "this environment",
        name => name,
    };
    let known = named(&open.asked, &app.machines.known);
    let wish = approval_text::named(&open.asked.wish(known));
    let mut content = vec![
        words(look, format!("The agent asked for: {wish}")).key("asked-for"),
        words(
            look,
            format!(
                "Agents on {here} can then launch, message and wait on threads there. Revoke it in \
                 that machine's Sharing & access."
            ),
        ),
    ];
    // The lists open over the dialog, so they go into the layer after it.
    let mut over = Vec::new();
    content.extend(unknown(&open.asked, &app.machines.known, look));
    if shown.picks && !shown.choices.is_empty() {
        content.push(machines(open, &shown, look, &mut over));
    }
    content.extend(address(open, &shown, look));
    let picked = shown.picked.as_ref().map(|one| &one.machine);
    if shown.linked() {
        content.extend({ shown.held.as_ref() }.map(|held| linked(here, held, look)));
    } else {
        // Where the code goes is there to be read, whoever makes it.
        let goes = picked.filter(|_| !shown.to_address);
        content.extend(goes.map(|one| linking_view::goes(look, &one.urls)));
        content.extend(warning(open, &shown, look));
        content.extend({ shown.held.as_ref() }.map(|held| linking_view::replaces(look, held)));
        content.extend(pairing(open, &shown, look));
        content.push(access(open, look, &mut over));
    }
    if let Some(error) = &open.error {
        content.push(row().key("error").child(alert(look, error)));
    }
    let link = match (open.busy, shown.linked()) {
        (true, _) => "Linking…",
        (false, true) => "Use this link",
        (false, false) => "Link",
    };
    let drawn = shown.drawn();
    let send = Button::new(link)
        .variant(Variant::Default)
        .size(Size::Compact);
    // What is typed stays while the connection is gone.
    let send = match main.no_answer_now().filter(|_| !open.busy) {
        Some(away) => {
            let send = send.unavailable(true).help(away).build(look.paint());
            ask::reached(send)
        }
        None => { send.disabled(!shown.ready).build(look.paint()) }
            .on_press(move |app: &mut App| app.answer_link(&drawn)),
    };
    let send = send.key("answer-link");
    content.push(
        row()
            .key("actions")
            .gap(8.0)
            .justify_end()
            .child(button(
                look,
                "cancel",
                "Cancel",
                ButtonVariant::Ghost,
                open.busy,
                Main::close_peer_link,
            ))
            .child(send),
    );
    let held = shown.held.as_ref().filter(|_| shown.linked());
    let to = match (picked, held, &open.asked.url) {
        (Some(one), ..) => one.label.clone(),
        (None, Some(held), _) => held.label.clone(),
        (None, None, Some(_)) => open.asked.target(),
        (None, None, None) => "another machine".to_owned(),
    };
    let name = format!("Link {here} to {to}");
    let body = col()
        .gap(12.0)
        .child(strong(look, name.clone()))
        .children(content);
    let named = ("link-asked", name.as_str());
    let close = Main::close_peer_link;
    layer.push(renamed_over_window(look, named, 440.0, close, body));
    layer.append(&mut over);
}

/// The machines this app knows, the best match for the agent's words first.
fn machines(open: &Dialog, shown: &Asking, look: &Look, over: &mut Vec<El>) -> El {
    let all = Machines {
        choices: &shown.choices,
        current: match &shown.target {
            Target::Machine(id) => Some(id.as_str()),
            Target::Address => Some(ANOTHER),
            Target::None => None,
        },
        open: open.listing,
        busy: open.busy,
        list: Main::list_peer_machines,
        pick: |main, pick| {
            main.pick_peer_machine(match pick {
                Pick::Machine { id, .. } => Target::Machine(id),
                Pick::Address => Target::Address,
            });
        },
    };
    linking_view::machines(look, &all, over)
}

/// There is a link already, which is not made anew.
fn linked(here: &str, held: &Held, look: &Look) -> El {
    let (label, access) = (&held.label, linking_view::access_of(held));
    words(
        look,
        format!(
            "{here} is already linked to {label}, with: {access}. The agent can use that link as it \
             is; change its access in Settings → Linked machines."
        ),
    )
    .key("link-there")
}

fn address(open: &Dialog, shown: &Asking, look: &Look) -> Option<El> {
    // One the agent gave is already there to read; only one the user must type is asked for.
    if let Some(url) = &open.asked.url {
        return Some(
            crate::approval::exact(look, url)
                .key("asked-address")
                .font(SMALL.mono())
                .color(look.muted),
        );
    }
    // One that is linked needs none.
    if !shown.to_address || shown.linked() {
        return None;
    }
    let field = TextInput::new(open.typed())
        .label("Address")
        .placeholder("https://machine.tailnet.ts.net")
        .width(None)
        .disabled(open.busy)
        .on_edit(App::peer_address_mut)
        .build(&look.kit)
        .key("address");
    let lacking = matches!(shown.target, Target::Machine(_)).then(|| {
        let label = shown.picked.as_ref().map(|one| one.machine.label.as_str());
        let whom = label.unwrap_or("a machine");
        words(
            look,
            format!(
                "This app has no address for {whom} that another machine can reach. Enter its \
                 https or Tailscale address."
            ),
        )
        .key("lacks-address")
    });
    Some(
        col()
            .key("typed-address")
            .gap(4.0)
            .child(words(look, "Address"))
            .child(field)
            .children(lacking),
    )
}

/// Where the code goes. This app cannot tell whose machine answers there.
fn warning(open: &Dialog, shown: &Asking, look: &Look) -> Option<El> {
    let goes = destination(open.address());
    (shown.to_address && !goes.is_empty()).then(|| {
        col()
            .key("warning")
            .role("note")
            .padding(10.0)
            .gap(4.0)
            .radius(values::ROW_CARD)
            .border(1.0, look.waiting)
            .child(strong(look, "Check this address"))
            .child(words(
                look,
                "This app cannot confirm it is one of your machines. The pairing code you paste is \
                 sent there.",
            ))
            .child(
                text(goes)
                    .key("goes")
                    .font(SMALL.mono())
                    .color(look.text)
                    .wrap_anywhere(),
            )
    })
}

/// How the code comes: by itself, or typed.
fn pairing(open: &Dialog, shown: &Asking, look: &Look) -> Vec<El> {
    let picked = shown.picked.as_ref().map(|one| &one.machine);
    let named = |draw: fn(&Look, &str) -> El| picked.map(|one| draw(look, &one.label));
    let shown_way = match &shown.way {
        None => None,
        Some(Way::Made) => named(linking_view::made),
        Some(Way::Checking) => named(linking_view::checking),
        Some(Way::Away(away)) => picked.map(|one| {
            let about = (one.environment_id.as_str(), away);
            linking_view::waits(look, about, open.busy, Main::paste_peer_code)
        }),
        Some(Way::Unlisted(why)) => Some(linking_view::unlisted(look, why.as_deref())),
        Some(Way::Typed(why)) => Some(code(open, shown, why.as_deref(), look)),
    };
    // Where nothing is pasted it is no question.
    let typed = matches!(shown.way, Some(Way::Typed(_)));
    let stale = (typed && open.stale(&shown.key)).then(|| {
        let said = "The address changed. Paste the code again.";
        row().key("stale-code").child(words(look, said))
    });
    shown_way.into_iter().chain(stale).collect()
}

fn code(open: &Dialog, shown: &Asking, why: Option<&str>, look: &Look) -> El {
    let drawn = shown.drawn();
    let there = match (&drawn.machine, &open.asked.url) {
        (Some(one), _) => one.label.clone(),
        (None, Some(_)) => open.asked.target(),
        (None, None) => "that machine".to_owned(),
    };
    let field = TextInput::new(&open.code)
        .label("Pairing code")
        .placeholder("Paste the code")
        .secure()
        .width(None)
        .disabled(open.busy)
        .on_edit(App::peer_code_mut)
        .on_submit(move |app: &mut App, _: &mut Tx| app.answer_link(&drawn))
        .build(&look.kit)
        .key("code");
    col()
        .key("pairing")
        .gap(4.0)
        .child(words(look, "Pairing code"))
        .child(field)
        .children(why.map(|why| words(look, why.to_owned())))
        .child(words(
            look,
            format!(
                "Create a link on {there}: Settings → Sharing & access → Authorized clients → \
                 Create link, then paste its code here."
            ),
        ))
}

fn access(open: &Dialog, look: &Look, layer: &mut Vec<El>) -> El {
    let list = link_level_view::list("link-access", &open.access, false, look)
        .label("What agents here may do there")
        .open(open.choosing)
        .disabled(open.busy)
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_link_access();
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.choose_link_access(None);
            }
        })
        .on_choose(|app: &mut App, id, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.choose_link_access(Some(id));
            }
        })
        .build(&look.kit, layer);
    // More than a link gets by itself is not picked because an agent wants it.
    let wished = open.asked.wished_access().map(|wish| {
        let wish = approval_text::named(&wish);
        words(
            look,
            format!("The agent asked for: {wish}. Pick it here only if you want that."),
        )
        .key("wished-access")
    });
    col()
        .key("access")
        .gap(4.0)
        .child(words(look, "What agents here may do there"))
        .child(row().child(link_level_view::button(look, list)))
        .children(wished)
        .child(words(look, link_level_view::meaning(&open.access)))
}
