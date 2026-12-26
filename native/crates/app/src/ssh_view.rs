//! "Add environment" over SSH on the pairing screen, and what `ssh` asks, over whatever is shown.

use rune::{Color, El, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_client::ssh::{From as Source, Kind};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::app::add_way::OVER_SSH;
use crate::app::ssh::{Form, HOST, answer_key};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::sign_in_view::{alert, strong, words};

/// What a question's card says about the answer.
const KEPT: &str = "The answer goes to ssh and is not kept: after a break you are asked again.";

/// Under the pairing link: the button that opens the form, or the form.
pub fn form(app: &App, look: &Look) -> El {
    let route = app.adds_route_to();
    if route.is_some_and(|id| app.has_way_over_ssh(id)) {
        return text(OVER_SSH)
            .font(TINY)
            .color(look.muted)
            .wrap()
            .key("ssh-known");
    }
    let Some(form) = &app.ssh.form else {
        return Button::new("Connect over SSH…")
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App, tx: &mut Tx| app.ssh_form(true, tx))
            .key("ssh-open");
    };
    let adding = app.ssh.adding();
    // One thing at a time, as in the web app's dialog.
    let waits = adding || app.asks_to_pair();
    let field = |key: &str,
                 label: &str,
                 hint: &str,
                 edit: &rune::TextEdit,
                 of: fn(&mut Form) -> &mut rune::TextEdit| {
        let input = TextInput::new(edit)
            .label(label.to_owned())
            .placeholder(hint.to_owned())
            .width(None)
            .disabled(adding)
            .on_edit(move |app: &mut App| match &mut app.ssh.form {
                Some(form) => of(form),
                None => &mut app.nowhere,
            })
            .on_submit(|app: &mut App, _: &mut Tx| app.ssh_add())
            .build(&look.kit)
            .key(key.to_owned());
        // Its name over it: "Optional" and "22" alone do not say what goes there.
        col()
            .key(format!("{key}-row"))
            .gap(4.0)
            .child(text(label.to_owned()).font(TINY).color(look.muted))
            .child(input)
    };
    let suggested = (!adding).then(|| {
        col()
            .key("ssh-hosts")
            .role("list")
            .label("SSH hosts")
            .gap(2.0)
            .children(app.ssh_suggested().into_iter().map(|found| {
                let chosen = found.clone();
                let port = found.port.filter(|_| found.from == Source::Known);
                let name = match port {
                    Some(port) => format!("{}:{port}", found.alias),
                    None => found.alias.clone(),
                };
                let from = match found.from {
                    Source::Config => "SSH config",
                    Source::Known => "Known host",
                };
                let row = row()
                    .key(format!("ssh-host:{name}"))
                    .role("button")
                    .label(name.as_str())
                    .focusable(true)
                    .h(28.0)
                    .px(8.0)
                    .gap(8.0)
                    .radius(8.0)
                    .items_center()
                    .hover_fill(look.hover)
                    .child(
                        text(name.clone())
                            .font(SMALL)
                            .color(look.text)
                            .grow(1.0)
                            .truncate(),
                    )
                    .child(text(from).font(TINY).color(look.faint))
                    .on_press(move |app: &mut App| app.ssh_choose(&chosen));
                col()
                    .key(format!("item:{name}"))
                    .role("listitem")
                    .child(row)
            }))
    });
    col()
        .key("ssh-form")
        .gap(8.0)
        .child(
            text("Connect over SSH")
                .role("heading")
                .font(SMALL_MEDIUM)
                .color(look.text),
        )
        .child(
            text("talia has to be installed on the other machine. Its server is started there and reached through SSH.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        .child(field(
            HOST,
            "SSH host or alias",
            "Search hosts or type devbox",
            &form.host,
            |form| &mut form.host,
        ))
        .children(suggested)
        .child(field(
            "ssh-user",
            "Username",
            "Optional",
            &form.user,
            |form| &mut form.user,
        ))
        .child(field("ssh-port", "Port", "22", &form.port, |form| {
            &mut form.port
        }))
        .children(form.problem.as_deref().map(|problem| alert(look, problem)))
        .child(
            Button::new(match (adding, route.is_some()) {
                (true, true) => "Adding…",
                (true, false) => "Connecting…",
                (false, true) => "Add route",
                (false, false) => "Add environment",
            })
                .variant(Variant::Default)
                .size(Size::Xs)
                .disabled(waits)
                .build(look.paint())
                .on_press(|app: &mut App| app.ssh_add())
                .key("ssh-add"),
        )
        .child(
            Button::new("Close")
                .variant(Variant::Ghost)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(|app: &mut App, tx: &mut Tx| app.ssh_form(false, tx))
                .key("ssh-close"),
        )
}

/// What `ssh` asks, until it is answered or given up.
pub fn question(app: &App, look: &Look, window: (f32, f32)) -> Option<El> {
    let (asked, destination) = app.ssh.asked()?;
    let id = asked.question.id;
    let kind = asked.question.kind;
    let title = match kind {
        Kind::Password => "SSH Password Required",
        Kind::Passphrase => "SSH Key Passphrase Required",
        Kind::Code => "SSH verification required",
        Kind::HostKey => "Trust this SSH host?",
        Kind::Notice => "SSH is waiting",
    };
    let field = matches!(kind, Kind::Password | Kind::Passphrase | Kind::Code).then(|| {
        col()
            .gap(6.0)
            .child(
                TextInput::new(&asked.answer)
                    .label("Response")
                    .width(None)
                    .secure()
                    .on_edit(move |app: &mut App| app.ssh_answer_field(id))
                    .on_submit(move |app: &mut App, _: &mut Tx| app.ssh_answer(id))
                    .build(&look.kit)
                    .key(answer_key(id)),
            )
            .child(text(KEPT).font(TINY).color(look.muted).wrap())
    });
    let yes = match kind {
        Kind::HostKey => Some("Trust"),
        Kind::Notice => None,
        Kind::Password | Kind::Passphrase | Kind::Code => Some("Submit"),
    };
    let nothing_typed = field.is_some() && asked.answer.text.is_empty();
    let card = col()
        .key("ssh-question")
        .role("dialog")
        .label(title)
        .w(440.0_f32.min(window.0 - 32.0))
        .padding(20.0)
        .gap(14.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(strong(look, title))
        .child(words(look, destination))
        .child(words(look, asked.question.words.as_str()))
        .children(field)
        .child(
            row()
                // Stays itself when the next question has a field and this one had none.
                .key("ssh-choices")
                .gap(8.0)
                .justify_end()
                .child(
                    Button::new("Cancel")
                        .variant(Variant::Secondary)
                        .size(Size::Micro)
                        .build(look.paint())
                        .on_press(move |app: &mut App| app.ssh_cancel(id))
                        .key("ssh-cancel"),
                )
                .children(yes.map(|label| {
                    Button::new(label)
                        .variant(Variant::Default)
                        .size(Size::Micro)
                        .disabled(nothing_typed)
                        .build(look.paint())
                        .on_press(move |app: &mut App| app.ssh_press_yes(id))
                        // Its own key for each question: a second click is not the next one's.
                        .key(format!("ssh-yes:{id}"))
                })),
        );
    let over = col().key("ssh-asks").absolute(0.0, 0.0).w_full();
    Some(if asked.quiet {
        // Aside, and nothing behind it is held back.
        // A press on the card ends there, and takes no keys from what is typed into.
        let card = card
            .preserve_focus_on_press(true)
            .on_press(|_: &mut App| {});
        over.items_end().padding(16.0).child(card)
    } else {
        over.h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card.modal_tx(true, move |app: &mut App, _: &mut Tx| app.ssh_cancel(id)))
    })
}

/// The server that answers at an address, which may be a made-up one.
pub fn server_at(origin: &str) -> String {
    match name_of_way(origin) {
        Some(way) => format!("The server reached over {way}"),
        None => format!("The server at {origin}"),
    }
}

/// Which saved server it is.
pub fn saved_at(origin: &str) -> String {
    match name_of_way(origin) {
        Some(way) => format!("that you reach over {way}"),
        None => format!("saved with the address {origin}"),
    }
}

/// What a way is called whose saved address is made up.
pub fn name_of_way(origin: &str) -> Option<&'static str> {
    if talia_native_client::ssh::over_ssh(origin) {
        Some("SSH")
    } else if talia_native_client::connect::over_connect(origin) {
        Some("Talia Connect")
    } else {
        None
    }
}

/// An address as it is shown: the one that a machine reached over SSH or Talia Connect is saved
/// under is none.
pub fn address(origin: &str) -> &str {
    if talia_native_client::ssh::over_ssh(origin) {
        "reached over SSH"
    } else if talia_native_client::connect::over_connect(origin) {
        "reached over Talia Connect"
    } else {
        origin
    }
}
