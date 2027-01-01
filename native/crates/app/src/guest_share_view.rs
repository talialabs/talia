//! Sharing a thread with a guest (`GuestShareControls.tsx`): the entry of a row's menu, the dialog
//! that makes the link, the mark over a thread that is shared, and the guest's messages that wait
//! at its end.

use std::sync::Arc;

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::MenuItem;
use talia_native_client::access::Secret;
use talia_native_client::attached;
use talia_native_client::guest_share::{self, Waiting};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_menu::{self as rules, Item};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::guest_share::{Dialog, Step};
use crate::app::{App, Main};
use crate::broadcast_view::or_hidden;
use crate::look::{BODY, Look, SMALL, TINY, TITLE};
use crate::{composer, glance_view, icons, keys, media, recording_view, row_menu};

/// The entry of the menu of a thread's row, for a session that may make the link.
pub(crate) fn menu_item(main: &Main, server: &Arc<str>, thread: &ThreadRow) -> Option<MenuItem> {
    if !main.may_share_with_guests() {
        return None;
    }
    let (of, id) = (Arc::clone(server), thread.id.clone());
    let item = MenuItem::new(rules::words(Item::ShareWithGuest, thread))
        .key(format!("{}-share-with-guest", row_menu::KEY))
        .on_select(move |app: &mut App| {
            if let Some(main) = app.server_mut(&of) {
                main.close_row_menu();
                main.open_guest_share(&id);
            }
        });
    Some(item)
}

/// The dialog, on the screen of the thread's server, shown or not.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let up = |screen: &Main| screen.guest_dialog().is_some();
    let Some((server, main)) = app.screen_with(main, up) else {
        return;
    };
    let Some(open) = main.guest_dialog() else {
        return;
    };
    let look = &app.look(dark);
    let closed = Arc::clone(&server);
    let card = col()
        .key("guest-dialog")
        .role("dialog")
        .label("Share with guest")
        .w(480.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, move |app: &mut App| close(app, &closed))
        .child(
            col()
                .gap(4.0)
                .child(text("Share with guest").font(TITLE).color(look.text))
                .child(
                    text(
                        "The guest sees the thread as you do, including command output and the \
                         agent\u{2019}s reasoning. Each message they send waits for you.",
                    )
                    .font(SMALL.lh(18.0))
                    .color(look.muted)
                    .wrap(),
                ),
        )
        .children(match &open.step {
            Step::Created(link) => Some(shown(look, open, &server, link)),
            _ => None,
        })
        .child(
            text(terms(main, open, app))
                .key("guest-terms")
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
        .children(match &open.step {
            Step::Failed(why) => Some(
                col()
                    .key("guest-error")
                    .role("alert")
                    .child(text(why.as_str()).font(SMALL).color(look.failed).wrap()),
            ),
            _ => None,
        })
        // By key: the link and an error come and go above it.
        .child(
            row()
                .key("guest-actions")
                .gap(8.0)
                .child(el().grow(1.0))
                .children(actions(look, main, open, &server)),
        );
    layer.push(
        col()
            .key("guest-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .px(24.0)
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}

/// How long the link holds, and what becomes of the one before.
fn terms(main: &Main, open: &Dialog, app: &App) -> &'static str {
    if matches!(open.step, Step::Created(_)) {
        return "The link works once and expires in 24 hours. It is shown only here: copy it now.";
    }
    if main.is_at_the_port_at_home() {
        return guest_share::UNENCRYPTED;
    }
    // The server would refuse it.
    if main.guest_messages_wait(&open.thread) {
        return "Answer the waiting messages first. Then you can make a new link.";
    }
    match main.guest_share_of(&open.thread) {
        Some(Some(share)) if !share.expired(app.now) => {
            "The link works once and expires in 24 hours. A new link ends the current one."
        }
        Some(_) => "The link works once and expires in 24 hours.",
        // Of a thread that is not open nobody has said whether it is shared.
        None => "The link works once and expires in 24 hours. A new link ends one made before.",
    }
}

/// The link and what copies it. It is hidden where a pairing link is, and the accessibility tree
/// does not have it.
fn shown(look: &Look, open: &Dialog, server: &Arc<str>, link: &Secret) -> El {
    let (of, copied) = (Arc::clone(server), link.clone());
    let copy = Button::new(if open.copied() { "Copied" } else { "Copy" })
        .variant(Variant::Outline)
        .size(Size::Compact)
        .build(look.paint())
        .label("Copy guest link")
        .on_press(move |_: &mut App, tx: &mut Tx| {
            let of = Arc::clone(&of);
            tx.copy_then(copied.reveal().to_owned(), move |app: &mut App, said, _| {
                app.note_guest_link_copied(&of, said.is_ok());
            });
        })
        .key("guest-copy")
        .press_on_return()
        .autofocus();
    row()
        .key("guest-link")
        .gap(8.0)
        .px(10.0)
        .py(6.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .items_center()
        .child(
            col().grow(1.0).min_w(0.0).child(or_hidden(
                look,
                // Secure and shown, as a pairing link.
                text(link.reveal().to_owned())
                    .secure()
                    .revealed(true)
                    .key("guest-link-text")
                    .label("Guest link")
                    .font(TINY.mono())
                    .color(look.text)
                    .wrap_anywhere(),
                TINY,
            )),
        )
        .child(copy)
}

fn actions(look: &Look, main: &Main, open: &Dialog, server: &Arc<str>) -> Vec<El> {
    let creating = open.step == Step::Creating;
    let leaves = |words: &str, variant, key: &'static str| {
        let of = Arc::clone(server);
        Button::new(words)
            .variant(variant)
            .size(Size::Compact)
            .disabled(creating)
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                close(app, &of);
                composer::focus_shown(app, tx);
            })
            .key(key)
            .press_on_return()
    };
    if matches!(open.step, Step::Created(_)) {
        return vec![leaves("Done", Variant::Default, "guest-done")];
    }
    let waits = main.guest_messages_wait(&open.thread);
    let of = Arc::clone(server);
    let create = Button::new(if creating {
        "Creating…"
    } else {
        "Create link"
    })
    .variant(Variant::Default)
    .size(Size::Compact)
    .disabled(waits || !main.can_make_guest_link())
    .busy(creating)
    .build(look.paint())
    .on_press(move |app: &mut App| {
        if let Some(main) = app.server_mut(&of) {
            main.create_guest_link();
        }
    })
    .key("guest-create")
    .press_on_return()
    .autofocus();
    vec![leaves("Cancel", Variant::Secondary, "guest-cancel"), create]
}

fn close(app: &mut App, server: &str) {
    if let Some(main) = app.server_mut(server) {
        main.close_guest_share();
    }
}

/// Over the thread while it is shared, also when the link has expired: until somebody ends it.
pub(crate) fn mark(app: &App, main: &Main, dark: bool) -> Option<El> {
    let look = app.look(dark);
    let share = main.thread()?.shared.as_ref()?;
    let pane = main.pane();
    let stop = main.may_operate().then(|| {
        Button::new("Stop sharing")
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .disabled(!main.can_answer_guests())
            .busy(main.guest_busy(&share.id))
            .build(look.paint())
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_with_mut(pane) {
                    main.in_pane(pane, Main::stop_sharing);
                }
            })
            .key("stop-sharing")
    });
    let guest = glance_view::guest(look);
    Some(
        row()
            .key("guest-share")
            .w_full()
            .px(16.0)
            .py(4.0)
            .min_h(32.0)
            .gap(6.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(icon(&icons::USER, 14.0).color(guest))
            .child(
                row().role("status").min_w(0.0).child(
                    text(share.said(app.now, main.guest_links_paused()))
                        .font(TINY)
                        .color(look.muted)
                        .truncate(),
                ),
            )
            .children(stop),
    )
}

/// At the end of the conversation: what the guest wrote and nobody has answered yet.
pub(crate) fn waiting(look: &Look, main: &Main) -> Option<El> {
    let thread = main.thread()?;
    let share = thread.shared.as_ref()?;
    if share.waiting.is_empty() {
        return None;
    }
    let messages = { share.waiting.iter() }
        .map(|message| waits(look, main, &thread.id, share.from(), message));
    Some(
        col()
            .key("guest-messages")
            .role("list")
            .label(guest_share::waiting_words(share.waiting.len()))
            .w_full()
            .max_w(look.column + 2.0 * main.lane_pad())
            .px(main.lane_pad())
            .pt(12.0)
            .pb(16.0)
            .gap(16.0)
            .children(messages),
    )
}

/// Its height counts for whether the beginning of a message is in sight.
pub(crate) fn measured(it: El, main: &Main, id: &str) -> El {
    let (pane, key) = (main.pane(), format!("{}:{id}", main.pane_key()));
    it.on_layout_tx(
        move |app: &mut App, [_, _, _, height]: [f32; 4], tx: &mut Tx| {
            let main = app.main_with_mut(pane);
            if !main.is_some_and(|main| main.note_guest_height(&key, height)) {
                tx.live_only();
            }
        },
    )
}

fn waits(look: &Look, main: &Main, thread: &str, name: &str, message: &Waiting) -> El {
    let guest = glance_view::guest(look);
    let pane = main.pane();
    let attached = attached::attached(&message.attachments);
    let files = media::above(
        look,
        &attached,
        main.sent_pictures(),
        &message.id,
        main.open.contains(&media::files_key(&message.id)),
        (main, None),
        |file, total| recording_view::sent(look, main, thread, file, total),
    );
    let answer = |words: &str, send: bool, variant| {
        let id = message.id.clone();
        let key = if send { "guest-send" } else { "guest-dismiss" };
        let button = Button::new(words)
            .variant(variant)
            .size(Size::Compact)
            .disabled(!main.can_answer_guests())
            .busy(main.guest_busy(&message.id))
            .build(look.paint())
            .label(format!("{words} message from {name}"))
            .key(key);
        // The next message's button comes to where this one was: a press that was for this one must
        // not send what nobody has read.
        keys::comes(button, format!("{}:{id}:{key}", main.pane_key())).on_press(keys::meant_here(
            move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_with_mut(pane) {
                    main.in_pane(pane, |main| main.resolve_guest_message(&id, send));
                }
            },
        ))
    };
    let answers = main.may_operate().then(|| {
        row()
            .key("answers")
            .gap(4.0)
            .items_center()
            .child(answer("Dismiss", false, Variant::Ghost))
            .child(answer("Send", true, Variant::Default))
    });
    // The agent is told the name and the type of each file. The cards above cut a name, and a picture
    // has none: so here is all of it.
    let names = attached.iter().map(|file| {
        let words = match file.mime.as_str() {
            "" => file.name.clone(),
            mime => format!("{} ({mime})", file.name),
        };
        text(words)
            .key(format!("file-name:{}", file.id))
            .font(TINY)
            .color(look.muted)
            .wrap_anywhere()
            .selectable(true)
    });
    let long = main.guest_message_is_long(&message.id).then(|| {
        text("Long message: starts further up")
            .key("guest-long")
            .font(TINY)
            .color(look.waiting)
    });
    let words = (!message.text.is_empty()).then(|| {
        text(message.text.as_str())
            .key("words")
            .font(BODY.lh(22.0))
            .color(look.text)
            .wrap_anywhere()
            .selectable(true)
    });
    // Nor does the keyboard go on to the next one's.
    let card = format!("guest-message:{}:{}", main.pane_key(), message.id);
    keys::hands_on_nothing(col(), card)
        .key(format!("guest-message:{}", message.id))
        .role("listitem")
        .label(format!("{name} (guest)"))
        .w_full()
        .items_end()
        .gap(4.0)
        .child(
            text(name)
                .key("guest-name")
                .font(TINY)
                .color(guest)
                .wrap_anywhere(),
        )
        .child(measured(
            // Not a message of the thread yet: a line in dashes, and no ground.
            col()
                .key("guest-bubble")
                .max_w_frac(0.8)
                .padding(12.0)
                .gap(8.0)
                .radius(14.0)
                .border(1.0, guest.alpha(0.5))
                .border_dash(4.0, 3.0)
                .children(files)
                .children(names)
                .children(words),
            main,
            &message.id,
        ))
        .children(long)
        .children(answers)
}
