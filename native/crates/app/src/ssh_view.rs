//! "Add environment" over SSH on the pairing screen, and what `ssh` asks, over whatever is shown.

use rune::{El, Tx, col, el, row, text};
use rune_kit::TextInput;
use talia_native_client::ssh::{From as Source, Kind};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::dialog::{Act, Dialog, Question};

use crate::app::App;
use crate::app::add_way::OVER_SSH;
use crate::app::ssh::{Asked, Form, HOST, STRAYS, answer_key, has_field};
use crate::keys;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::sign_in_view::{alert, strong, words};
use crate::starts_view::foot;

/// What a question's card says about the answer.
const KEPT: &str = "The answer goes to ssh and is not kept: after a break you are asked again.";

/// How wide a question is.
const WIDE: f32 = 440.0;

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
            .size(Size::Compact)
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
        let from = key.to_owned();
        let input = TextInput::new(edit)
            .label(label.to_owned())
            .placeholder(hint.to_owned())
            .width(None)
            .disabled(adding)
            .on_edit(move |app: &mut App| match &mut app.ssh.form {
                Some(form) => of(form),
                None => &mut app.nowhere,
            })
            .on_submit(move |app: &mut App, tx: &mut Tx| {
                app.ssh_adds_from(&from, tx, App::ssh_add);
            })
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
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        app.ssh_adds_from(HOST, tx, |app| app.ssh_choose(&chosen));
                    });
                col()
                    .key(format!("item:{name}"))
                    .role("listitem")
                    .child(row)
            }))
    });
    let add = Button::new(match (adding, route.is_some()) {
        (true, true) => "Adding…",
        (true, false) => "Connecting…",
        (false, true) => "Add route",
        (false, false) => "Add environment",
    })
    .variant(Variant::Default)
    .size(Size::Compact)
    .disabled(waits)
    .busy(adding)
    .build(look.paint())
    .on_press(|app: &mut App, tx: &mut Tx| {
        app.ssh_adds_from("ssh-add", tx, App::ssh_add);
    })
    .key("ssh-add");
    let close = Button::new("Close")
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| app.ssh_form(false, tx))
        .key("ssh-close");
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
        // By key: the hosts and a problem come and go above it.
        .child(
            row()
                .key("ssh-buttons")
                .flex_wrap()
                .justify_end()
                .gap(8.0)
                .child(close)
                .child(add),
        )
}

/// Whether the form stands on the page. Its button is then the main one there.
pub fn is_open(app: &App) -> bool {
    let known = app
        .adds_route_to()
        .is_some_and(|id| app.has_way_over_ssh(id));
    app.ssh.form.is_some() && !known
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
    let field = has_field(kind).then(|| {
        let answer = TextInput::new(&asked.answer)
            .label("Response")
            .width(None)
            .secure()
            .on_edit(move |app: &mut App| app.ssh_answer_field(id))
            .on_submit(move |app: &mut App, tx: &mut Tx| app.ssh_answer(id, tx))
            .build(&look.kit)
            .key(answer_key(id));
        col()
            .gap(6.0)
            .child(answer)
            .child(text(KEPT).font(TINY).color(look.muted).wrap())
    });
    let yes = match kind {
        Kind::HostKey => Some("Trust"),
        Kind::Notice => None,
        Kind::Password | Kind::Passphrase | Kind::Code => Some("Submit"),
    };
    let give_up = move |app: &mut App, tx: &mut Tx| app.ssh_cancel(id, tx);
    // Another question is another dialog: no press that was under way for the one answers the next.
    let over = format!("ssh-asks:{id}");
    let act = yes.map(|label| {
        // Its own key for each question: a second click is not the next one's.
        let key = format!("ssh-yes:{id}");
        let read = move |app: &App| app.ssh_was_read(id);
        keys::act_once(&key, label, read, move |app, tx| app.ssh_press_yes(id, tx))
    });
    if asked.quiet {
        let width = WIDE.min(window.0 - 32.0);
        return Some(aside(look, asked, [title, &destination], field, act, width));
    }
    if kind == Kind::HostKey {
        // All that ssh says of the host is what is agreed to: it is read aloud with the question, and
        // where not all of it fits a bar says so.
        let said = format!("{destination}\n\n{}", asked.question.words);
        let no = ("ssh-cancel", "Cancel");
        let question = Question::new(over, "ssh-question", title, give_up, no);
        let question = question.wide(WIDE).words(said).shows_bar();
        // It comes when ssh has got that far: no key that was on its way answers it.
        let question = question.by_itself(true);
        return act.map(|act| question.act(act).build(look.paint()));
    }
    let nothing_typed = asked.answer.text.is_empty();
    let no = foot(
        look,
        "ssh-cancel",
        "Cancel",
        Variant::Secondary,
        false,
        give_up,
    );
    let says = words(look, asked.question.words.as_str()).wrap_anywhere();
    let dialog = Dialog::new(over, "ssh-question", title, give_up)
        .wide(WIDE)
        .words(destination)
        .body([says].into_iter().chain(field))
        .foot([no])
        // What is typed is not lost by a press beside it.
        .closes_outside(nothing_typed);
    let dialog = match has_field(kind) {
        true => dialog.begins_in_body(),
        false => dialog,
    };
    let dialog = match act {
        Some(act) => dialog.act(act.disabled(nothing_typed)),
        None => dialog,
    };
    Some(dialog.build(look.paint()))
}

/// What has the keyboard after a half answered question ended by itself. The keys themselves go
/// nowhere ([`App::ssh_keeps_key`]).
pub fn strays(app: &App) -> Option<El> {
    app.ssh.has_strays().then(|| {
        let place = el().key(STRAYS).label("The question of SSH has ended");
        let place = place.absolute(0.0, 0.0).size(1.0, 1.0);
        // Also over a dialog that the question lay on, whose first button would have it otherwise.
        place.focusable(true).tab_index(-1).modal_exempt(true)
    })
}

/// A question that came while somebody typed: aside, and nothing behind it is held back.
fn aside(
    look: &Look,
    asked: &Asked,
    [title, destination]: [&str; 2],
    field: Option<El>,
    yes: Option<Act>,
    width: f32,
) -> El {
    let id = asked.question.id;
    let nothing_typed = field.is_some() && asked.answer.text.is_empty();
    let card = col()
        .key("ssh-question")
        .role("dialog")
        .label(title)
        .described_by("ssh-machine")
        .w(width)
        .padding(20.0)
        .gap(14.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(strong(look, title))
        .child(words(look, destination).key("ssh-machine"))
        .child(words(look, asked.question.words.as_str()).wrap_anywhere())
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
                        .size(Size::Compact)
                        .build(look.paint())
                        .on_press(move |app: &mut App, tx: &mut Tx| app.ssh_cancel(id, tx))
                        .key("ssh-cancel")
                        .preserve_focus_on_press(true),
                )
                .children(yes.map(|yes| {
                    let yes = yes
                        .disabled(nothing_typed)
                        .aside(look.paint(), Size::Compact);
                    yes.preserve_focus_on_press(true)
                })),
        )
        // A press on the card or its buttons ends there, and takes no keys from what is typed into.
        .preserve_focus_on_press(true)
        .on_press(|_: &mut App| {});
    let over = col().key("ssh-asks").absolute(0.0, 0.0).w_full();
    over.items_end().padding(16.0).child(card)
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
