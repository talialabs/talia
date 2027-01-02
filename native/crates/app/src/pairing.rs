//! The first screen: the link a server prints when it starts.

use rune::{El, Key, KeyEvent, Mods, ScrollSpec, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::{App, Pairing, Phase, Screen};
use crate::logo;
use crate::look::{HEADING, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::opened::opened;
use crate::ssh_view::{name_of_way, saved_at, server_at};

pub const FIELD: &str = "link";

/// Escape puts away "Add environment", as it closes the web app's dialog: what "Cancel" does,
/// and only where that button is. Not under a question that lies over the page.
pub(crate) fn escape(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let offered = matches!(&app.screen, Screen::Pairing(pairing)
        if !matches!(pairing.phase, Phase::Unopened { .. } | Phase::Replace { .. }));
    let asked = app.ssh.asked().is_some()
        || app.quit_question().is_some()
        || app.parting().is_some()
        || (app.updater.asking() && app.updater.update().is_some());
    let leaves = offered && !asked && event.key == Key::Escape && event.mods == Mods::NONE;
    let leaves = leaves && !tx.key_repeat() && app.can_go_back();
    if leaves {
        app.leave_pairing(tx);
    }
    leaves
}

/// `high` is the window's height.
pub fn view(app: &App, pairing: &Pairing, dark: bool, high: f32) -> El {
    let look = app.look(dark);
    if matches!(pairing.phase, Phase::Starting(_)) {
        let empty = col().key("starting").w_full().h_full();
        return empty.fill(look.window).window_drag();
    }
    let asking = pairing.phase == Phase::Asking;
    // With a server already paired this is where another one is added.
    let more = app.can_go_back();
    let route = { pairing.expected.as_ref() }.filter(|_| pairing.adds_route);
    let (title, words) = if let Some((_, name)) = route {
        (
            format!("Add a route to {name}"),
            "Pair this machine again over another address, such as its Tailscale name. It joins the existing routes instead of adding a second machine.",
        )
    } else if more {
        (
            "Add environment".to_owned(),
            "Pair another environment to this client. Start it with “talia serve” and paste the link after “Pairing URL:”.",
        )
    } else {
        (
            "Connect to your server".to_owned(),
            "Start it with “talia serve” and paste the link after “Pairing URL:”.",
        )
    };
    let field = TextInput::new(&pairing.link)
        .label("Pairing link")
        .placeholder("http://127.0.0.1:4773/pair#token=…")
        .width(None)
        .disabled(asking)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Pairing(pairing) => &mut pairing.link,
            Screen::Main(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, _: &mut Tx| app.pair())
        .build(&look.kit)
        // It carries a pairing code, which the web app's own field for one masks.
        .data(crate::broadcast_view::Mask::Field)
        .key(FIELD);
    let code = TextInput::new(&pairing.code)
        .label("Pairing code")
        .placeholder("PAIRCODE")
        .width(None)
        .disabled(asking)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Pairing(pairing) => &mut pairing.code,
            Screen::Main(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, _: &mut Tx| app.pair())
        .build(&look.kit)
        .data(crate::broadcast_view::Mask::Field)
        .key("code");
    let or_code = shown_by_tab("by-code")
        .gap(4.0)
        .child(
            text("Or give only the server’s address above, and its pairing code here.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        .child(code);
    let wanted = { pairing.expected.as_ref() }.filter(|_| route.is_none());
    let wanted = wanted.map(|(_, name)| {
        text(format!(
            "Give the code of {name}. Another server is refused."
        ))
        .font(TINY)
        .color(look.muted)
        .wrap()
    });
    // Not for a field that a link filled: a Return on its way would connect to where it leads.
    let field = if pairing.filled.is_none() {
        opened(field, FIELD)
    } else {
        field
    };
    let problem = match &pairing.phase {
        Phase::Refused(reason) => Some(alert(look, reason)),
        Phase::Editing
        | Phase::Asking
        | Phase::Opening
        | Phase::Starting(_)
        | Phase::Unopened { .. }
        | Phase::Replace { .. } => None,
    };
    let saved = match &pairing.phase {
        Phase::Opening => Some(
            text("Opening…")
                .role("status")
                .font(SMALL)
                .color(look.muted),
        ),
        Phase::Unopened {
            environment_id,
            label,
            words,
        } => Some(unopened(app, dark, environment_id, label, words)),
        _ => None,
    };
    let rests = { !more && !matches!(pairing.phase, Phase::Unopened { .. }) }
        .then(|| all_off(app, look))
        .flatten();
    let said = app.machines.said.as_deref().or(app.machines.damaged);
    let said = said.map(|words| alert(look, words));
    // Connect is the person's answer to a link, so where it leads is said.
    let linked = pairing.filled.as_ref().and_then(|_| {
        // Of what the fields hold now, which may have been changed since: what Connect would do.
        let typed = (&pairing.link.text, &pairing.code.text);
        let origin = talia_native_client::Pairing::from_fields(typed.0, typed.1)
            .ok()?
            .origin;
        let press = if route.is_some() {
            "“Add route”"
        } else {
            "Connect"
        };
        let words = format!(
            "A link filled this in. {press} pairs this app with {origin}; press it only if you \
             asked for that."
        );
        Some(alert(look, &words))
    });
    let (save_again, saving) = app.machines.save_again_words();
    let unsaved = app.machines.unsaved_words().map(|words| {
        col()
            .key("unkept")
            .gap(8.0)
            .child(alert(look, &words))
            .child(
                Button::new(save_again)
                    .variant(Variant::Ghost)
                    .size(Size::Compact)
                    .unavailable(saving)
                    .build(look.paint())
                    .on_press(|app: &mut App| app.save_again())
                    .key("save-again"),
            )
    });
    // A server that cannot be opened is not gone back to.
    let cancel = more && !matches!(pairing.phase, Phase::Unopened { .. });
    let question = match &pairing.phase {
        Phase::Replace { was, session, .. } => {
            let words = replace_words(pairing, was, &session.origin);
            Some(replace(app, dark, words))
        }
        _ => None,
    };
    let connect = question.is_none().then(|| {
        let words = match (route.is_some(), asking) {
            (true, true) => "Adding…",
            (true, false) => "Add route",
            (false, true) => "Connecting…",
            (false, false) => "Connect",
        };
        // One main button on the page: that of the form that was opened last.
        let variant = if crate::ssh_view::is_open(app) {
            Variant::Secondary
        } else {
            Variant::Default
        };
        Button::new(words)
            .variant(variant)
            .size(Size::Compact)
            .disabled(app.ssh.adding())
            .busy(asking)
            .build(look.paint())
            .on_press(|app: &mut App| app.pair())
            .key("connect")
    });
    // The question has its own way out.
    let connect_shown = connect.is_some();
    let ssh = connect_shown.then(|| {
        col()
            .key("ssh")
            .gap(12.0)
            .child(crate::ssh_view::form(app, look))
    });
    // Where there is a way back, Escape takes it, from a field as well: the web's dialog closes.
    let leaves = cancel && connect_shown;
    let escapes = move |card: El| {
        if leaves {
            card.on_escape(|app: &mut App, tx: &mut Tx| app.leave_pairing(tx))
        } else {
            card
        }
    };
    let page = col().w_full().min_h(high).center().child(escapes(
        col()
            .key("pairing")
            .w(420.0)
            .max_w_full()
            .padding(24.0)
            .gap(12.0)
            .radius(16.0)
            .fill(look.raised)
            .box_shadow(look.raised_shadow)
            .children((!more).then(|| logo::large(look)))
            .child(text(title).role("heading").font(HEADING).color(look.text))
            .children(
                (!more)
                    .then(|| crate::first_run_view::pairing(app, look))
                    .flatten(),
            )
            .child(text(words).font(SMALL.lh(19.0)).color(look.muted).wrap())
            .children(saved)
            .children(rests)
            .children(
                { connect_shown && !asking && !app.ssh.adding() && app.offers_account_way() }
                    .then(|| account(look)),
            )
            .children(said)
            .children(unsaved)
            .children(wanted)
            .child(shown_by_tab("by-link").child(field))
            .child(or_code)
            .children(linked)
            .children(problem)
            .children(question)
            .children(connect)
            .children(ssh)
            .children(
                (!more)
                    .then(|| crate::connect_view::beside_pairing(look, app))
                    .flatten(),
            )
            .children((cancel && connect_shown).then(|| {
                Button::new("Cancel")
                    .variant(Variant::Ghost)
                    .size(Size::Compact)
                    .build(look.paint())
                    .on_press(|app: &mut App, tx: &mut Tx| app.leave_pairing(tx))
                    .key("cancel-pairing")
            })),
    ));
    col()
        .key("pairing-page")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(look.window)
        .window_drag()
        // What does not fit is reached all the same: a small window, or many machines that ask to join
        // the account. Those are the last of the page, so they push nothing away.
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(page)
}

/// What a field stands in. Rune scrolls to a button that Tab comes to, but not to a field.
fn shown_by_tab(key: &'static str) -> El {
    col()
        .key(key)
        .on_focus_within_change(move |_: &mut App, within, tx: &mut Tx| {
            if within && tx.focus_visible() {
                tx.scroll_into_view(key);
            }
        })
}

/// The machine is in the account too: its way there needs no code.
fn account(look: &Look) -> El {
    row()
        .key("route-of-account")
        .padding(12.0)
        .gap(12.0)
        .items_center()
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .child(
            text("This machine is on your Talia Connect account. Use it as a fallback route.")
                .font(SMALL.lh(19.0))
                .color(look.muted)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(
            Button::new("Add Talia Connect")
                .variant(Variant::Secondary)
                .size(Size::Compact)
                .build(look.paint())
                .on_press(|app: &mut App, tx: &mut Tx| app.add_account_way(tx))
                .key("add-route-of-account"),
        )
}

fn alert(look: &Look, words: &str) -> El {
    text(words)
        .role("alert")
        .font(TINY)
        .color(look.failed)
        .wrap()
}

/// A paired server that cannot be opened: why, what to do about it, and the other servers.
fn unopened(app: &App, dark: bool, environment_id: &str, label: &str, words: &str) -> El {
    let look = app.look(dark);
    let (again, ask) = (environment_id.to_owned(), environment_id.to_owned());
    let known = app.machines.known.iter();
    col()
        .key("unopened")
        .gap(8.0)
        .child(text(label).font(SMALL_MEDIUM).color(look.text).truncate())
        .child(alert(look, words))
        .child(
            Button::new("Try again")
                .variant(Variant::Default)
                .size(Size::Compact)
                .build(look.paint())
                .on_press(move |app: &mut App, tx: &mut Tx| app.try_again(&again, tx))
                .key("try-again"),
        )
        .child(
            Button::new("Remove from this device")
                .variant(Variant::Ghost)
                .size(Size::Compact)
                .build(look.paint())
                .on_press(move |app: &mut App| app.ask_to_remove(Some(&ask)))
                .key("forget"),
        )
        .children(
            { known.filter(|one| one.environment_id != environment_id) }.map(|machine| {
                let id = machine.environment_id.clone();
                if app.is_switched_off(&id) {
                    return switch_on(look, &id, &machine.label);
                }
                Button::new(format!("Open {}", machine.label))
                    .variant(Variant::Ghost)
                    .size(Size::Compact)
                    .build(look.paint())
                    .on_press(move |app: &mut App, tx: &mut Tx| app.switch_machine(&id, tx))
                    .key(format!("open:{}", machine.environment_id))
            }),
        )
}

/// The machines that are saved and switched off, where none is on: the settings, where they are
/// switched on, cannot be reached from here.
fn all_off(app: &App, look: &Look) -> Option<El> {
    let off = app.switched_off();
    let rows: Vec<El> = { off.iter() }
        .map(|(id, label)| switch_on(look, id, label))
        .collect();
    (!rows.is_empty()).then(|| {
        col()
            .key("switched-off")
            .gap(8.0)
            .child(
                text("Every saved environment is switched off.")
                    .font(SMALL)
                    .color(look.muted)
                    .wrap(),
            )
            .children(rows)
    })
}

fn switch_on(look: &Look, id: &str, label: &str) -> El {
    let on = id.to_owned();
    Button::new(format!("Switch on {label}"))
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| app.switch_on(&on, tx))
        .key(format!("switch-on:{id}"))
}

/// What is asked before the address of a saved server is replaced, and the words of no and yes.
pub(crate) fn replace_words(
    pairing: &Pairing,
    was: &str,
    now: &str,
) -> (String, &'static str, String) {
    let says = format!("{} says it is the one {}.", server_at(now), saved_at(was));
    let (over, added) = (name_of_way(was), name_of_way(now).unwrap_or("this address"));
    // A machine of the account gets a way of its own beside that one (`Store::elsewhere`).
    let adds = talia_native_client::connect::over_connect(was);
    if adds {
        (
            format!(
                "{says} Add {added} only if you know that it is your server. Talia Connect stays."
            ),
            "Do not add it",
            format!("Add {added}"),
        )
    } else {
        if let Some([new, old]) = &pairing.hosts {
            let mut words = format!(
                "The server at {new} says it is the one that you reach over SSH at {old}. Replace \
                 that route only if you know that your server moved."
            );
            // "Pair again" was pressed at another route.
            if let Some((_, way)) = pairing.again.as_ref().filter(|(_, way)| way != was) {
                words = match name_of_way(way) {
                    Some(way) => format!("{words} {way} stays as it is."),
                    None => format!(
                        "{words} {way} stays as it is: to pair it again, use its own address."
                    ),
                };
            }
            return (words, "Keep the old one", "Replace SSH".to_owned());
        }
        let that = over.unwrap_or("that address");
        (
            format!("{says} Replace {that} only if you know that your server moved."),
            "Keep the old one",
            format!("Replace {}", over.unwrap_or("the address")),
        )
    }
}

/// Asked before the address of a saved server is replaced.
fn replace(app: &App, dark: bool, (words, keep, yes): (String, &'static str, String)) -> El {
    let look = app.look(dark);
    col()
        .key("replace")
        .gap(8.0)
        .child(
            text(words)
                .role("alert")
                .font(SMALL.lh(19.0))
                .color(look.text)
                .wrap(),
        )
        .child(
            Button::new(keep)
                .variant(Variant::Default)
                .size(Size::Compact)
                .build(look.paint())
                .on_press(|app: &mut App| app.answer_replace(false))
                .key("replace-cancel"),
        )
        .child(
            Button::new(yes)
                .variant(Variant::Ghost)
                .size(Size::Compact)
                .build(look.paint())
                .on_press(|app: &mut App| app.answer_replace(true))
                .key("replace-confirm"),
        )
}
