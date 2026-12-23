//! The card of a machine the agent asks to be linked to, the line of one that was answered, and
//! the dialog that links (the web app's `LinkRequestCard.tsx`). What is typed lives in
//! `app/link.rs`.

use rune::{El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{ButtonVariant, Select, SelectOption, TextInput};
use talia_native_client::approval_text;
use talia_native_client::link_request::{ACCESS, ACCESS_LIMIT, Asked, State, destination};
use talia_native_client::store::Machine;
use talia_native_client::thread::Item;

use crate::app::link::{Card, Dialog};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::rows::Shown;
use crate::sign_in_view::{alert, button, over_window, strong, words};

pub fn view(item: &Item, asked: &Asked, shown: &Shown) -> El {
    match shown.link_cards.card(&item.id) {
        Some(card) if asked.state == State::Pending => pending(
            &item.id,
            asked,
            card,
            shown.link_cards.allowed(),
            shown.machines,
            shown.look,
        ),
        _ => line(asked, shown.look),
    }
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

fn pending(
    item: &str,
    asked: &Asked,
    card: &Card,
    allowed: bool,
    machines: &[Machine],
    look: &Look,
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
        let review = match asked.url {
            Some(_) => "Review link…",
            None => "Enter address…",
        };
        row()
            .key("actions")
            .gap(6.0)
            .justify_end()
            .child(button(
                look,
                "decline",
                "Decline",
                ButtonVariant::Ghost,
                card.busy,
                move |main| main.decline_link(&declining),
            ))
            .child(button(
                look,
                "review",
                review,
                ButtonVariant::Contrast,
                card.busy,
                move |main| main.open_peer_link(&opening),
            ))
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
    let Some(open) = main.link_cards.dialog() else {
        return;
    };
    let look = app.look(dark);
    let mut content = vec![words(
        look,
        "Agents here can then launch, message and wait on threads there. Revoke it in that \
         machine's Sharing & access.",
    )];
    content.extend(unknown(&open.asked, &app.machines.known, look));
    content.extend(address(open, look));
    content.extend(warning(open, look));
    content.push(code(open, look));
    if open.stale() {
        let said = "The address changed. Paste the code again.";
        content.push(row().key("stale-code").child(words(look, said)));
    }
    // The access list opens over the dialog, so it goes into the layer after it.
    let mut over = Vec::new();
    content.push(access(open, look, &mut over));
    if let Some(error) = &open.error {
        content.push(row().key("error").child(alert(look, error)));
    }
    let link = if open.busy { "Linking…" } else { "Link" };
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
            .child(button(
                look,
                "link",
                link,
                ButtonVariant::Contrast,
                !open.complete(),
                Main::link_machine,
            )),
    );
    let name = match (&open.asked.url, named(&open.asked, &app.machines.known)) {
        (Some(_), _) => format!("Link {}", open.asked.target()),
        (None, Some(label)) => format!("Link {label}"),
        (None, None) => "Link a machine".to_owned(),
    };
    let body = col()
        .gap(12.0)
        .child(strong(look, name.clone()))
        .children(content);
    layer.push(over_window(look, &name, 440.0, Main::close_peer_link, body));
    layer.append(&mut over);
}

fn address(open: &Dialog, look: &Look) -> Option<El> {
    // One the agent gave is already there to read; only one the user must type is asked for.
    if let Some(url) = &open.asked.url {
        return Some(
            crate::approval::exact(look, url)
                .key("asked-address")
                .font(SMALL.mono())
                .color(look.muted),
        );
    }
    let field = TextInput::new(open.typed())
        .label("Address")
        .placeholder("https://machine.tailnet.ts.net")
        .width(None)
        .disabled(open.busy)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.link_address_mut() {
                Some(field) => field,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key("address");
    Some(
        col()
            .key("typed-address")
            .gap(4.0)
            .child(words(look, "Address"))
            .child(field),
    )
}

/// Where the code goes. This app cannot tell whose machine answers there.
fn warning(open: &Dialog, look: &Look) -> Option<El> {
    let goes = destination(open.address());
    (!goes.is_empty()).then(|| {
        col()
            .key("warning")
            .role("note")
            .padding(10.0)
            .gap(4.0)
            .radius(10.0)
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

fn code(open: &Dialog, look: &Look) -> El {
    let field = TextInput::new(&open.code)
        .label("Pairing code")
        .placeholder("Paste the code")
        .secure()
        .width(None)
        .disabled(open.busy)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.link_code_mut() {
                Some(field) => field,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.link_machine();
            }
        })
        .build(&look.kit)
        .key("code");
    let there = match open.asked.url {
        Some(_) => open.asked.target(),
        None => "that machine".to_owned(),
    };
    col()
        .key("pairing")
        .gap(4.0)
        .child(words(look, "Pairing code"))
        .child(field)
        .child(words(
            look,
            format!(
                "Create a link on {there}: Settings → Sharing & access → Authorized clients → \
                 Create link, then paste its code here."
            ),
        ))
}

fn access(open: &Dialog, look: &Look, layer: &mut Vec<El>) -> El {
    let options: Vec<SelectOption> = (ACCESS.iter())
        .map(|(id, label, about)| SelectOption::new(*id, *label).detail(*about))
        .collect();
    let about = ACCESS
        .iter()
        .find(|(id, _, _)| *id == open.access)
        .map_or("", |(_, _, about)| *about);
    let list = Select::options("link-access", options)
        .label("What agents here may do there")
        .current(Some(open.access.as_str()))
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
    col()
        .key("access")
        .gap(4.0)
        .child(words(look, "What agents here may do there"))
        .child(row().child(list))
        .child(words(look, format!("{about} {ACCESS_LIMIT}")))
}
