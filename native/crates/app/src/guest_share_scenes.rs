//! A thread that is shared with a guest: made-up data for its pictures and its tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connect::SignIn;
use talia_native_client::guest_share::Share;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::connect_scenes;
use crate::details_card_scenes::allow;
use crate::scenes::{NOW, Scene, answer_call, invented, show, thread_of, tools};
use crate::{labs_view, settings_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("guest-link", |app| ask(app, false)),
    ("guest-link-dark", |app| ask(app, true)),
    ("guest-link-at-home", |app| at_home(app, false)),
    ("guest-link-at-home-dark", |app| at_home(app, true)),
    ("guest-link-made", |app| made(app, false)),
    ("guest-link-made-dark", |app| made(app, true)),
    ("guest-link-again", |app| again(app, false)),
    ("guest-link-again-dark", |app| again(app, true)),
    ("guest-link-active", |app| shared(app, false, &active())),
    ("guest-link-active-dark", |app| shared(app, true, &active())),
    ("guest-link-expired", |app| shared(app, false, &expired())),
    ("guest-link-expired-dark", |app| {
        shared(app, true, &expired());
    }),
    ("guest-link-paused", |app| paused(app, false)),
    ("guest-link-paused-dark", |app| paused(app, true)),
    ("guest-link-waits", |app| waits(app, false)),
    ("guest-link-waits-dark", |app| waits(app, true)),
    ("guest-messages", |app| shared(app, false, &messages())),
    ("guest-messages-dark", |app| shared(app, true, &messages())),
    ("guest-hidden", |app| shared(app, false, &hidden())),
    ("guest-hidden-dark", |app| shared(app, true, &hidden())),
    ("guest-names", |app| names(app, false)),
    ("guest-names-dark", |app| names(app, true)),
    ("guest-long", |app| shared(app, false, &tall(&[90]))),
    ("guest-long-dark", |app| shared(app, true, &tall(&[90]))),
    ("guest-long-two", |app| shared(app, false, &tall(&[16, 16]))),
    ("guest-long-two-dark", |app| {
        shared(app, true, &tall(&[16, 16]));
    }),
    ("guest-first", |app| first(app, false)),
    ("guest-first-dark", |app| first(app, true)),
    ("guest-labs", |app| labs(app, false)),
    ("guest-labs-dark", |app| labs(app, true)),
];

/// What the owner's own session may.
pub const OWNER: [&str; 3] = [
    "access:write",
    "orchestration:read",
    "orchestration:operate",
];

/// The link of the pictures. Nobody answers at this address.
pub const LINK: &str =
    "https://talia.example.org/guest#share-1.Zm9yLXRoZS1waWN0dXJlcy1vbmx5LW5vLXNpZ25hdHVyZQ";

fn share(expires: &str, guest: Option<&str>, messages: &Value) -> Value {
    json!({
        "id": "share-1", "host": "talia.example.org",
        "createdAt": "2026-12-21T09:00:00.000Z", "expiresAt": expires,
        "guestName": guest, "messages": messages,
    })
}

/// A link that nobody has opened.
#[must_use]
pub fn active() -> Value {
    share("2026-12-22T09:00:00.000Z", None, &json!([]))
}

fn expired() -> Value {
    share("2026-12-21T11:00:00.000Z", Some("Ada"), &json!([]))
}

/// A guest who wrote twice, once with a file, after a message that was sent.
#[must_use]
pub fn messages() -> Value {
    let message = |id: &str, status: &str, text: &str, files: Value| {
        json!({"id": id, "text": text, "status": status, "attachments": files,
            "submittedAt": "2026-12-21T11:58:00.000Z"})
    };
    share(
        "2026-12-22T09:00:00.000Z",
        Some("Ada"),
        &json!([
            message("guest-0", "sent", "Does the lamp turn now?", json!([])),
            message(
                "guest-1",
                "pending",
                "Could you also dim it while a ship is close?\nThe keeper asked for that.",
                json!([]),
            ),
            message(
                "guest-2",
                "pending",
                "The times are in here.",
                json!([{
                    "type": "file", "id": "guest-file", "name": "times.csv",
                    "mimeType": "text/csv", "sizeBytes": 2_048,
                }])
            ),
        ]),
    )
}

/// A guest whose message, name and file have characters that a screen does not draw.
#[must_use]
pub fn hidden() -> Value {
    share(
        "2026-12-22T09:00:00.000Z",
        Some("A\u{200B}da"),
        &json!([{
            "id": "guest-1", "status": "pending", "submittedAt": "2026-12-21T11:58:00.000Z",
            "text": "Looks good, thanks!\u{E0068}\u{E0069}\nThe times\u{200B} are in here.",
            "attachments": [{
                "type": "file", "id": "guest-file", "name": "times\u{202E}vsc.sh",
                "mimeType": "text/plain", "sizeBytes": 2_048,
            }],
        }]),
    )
}

/// A long name of a file, as a guest can give it, with an ending.
#[must_use]
pub fn long_name(ending: &str) -> String {
    "the times of the lamp and of the horn, ".repeat(6) + "all of them." + ending
}

/// A file and a picture with long names, and words after a lot of empty lines.
fn named() -> Value {
    let words = format!("The times are in here.{}Thanks!", "\n".repeat(101));
    share(
        "2026-12-22T09:00:00.000Z",
        Some("Ada"),
        &json!([{
            "id": "guest-1", "status": "pending", "submittedAt": "2026-12-21T11:58:00.000Z",
            "text": words,
            "attachments": [
                {"type": "file", "id": "guest-file", "name": long_name("csv"),
                    "mimeType": "text/csv", "sizeBytes": 2_048},
                {"type": "image", "id": "guest-picture", "name": long_name("png"),
                    "mimeType": "image/png", "sizeBytes": 20_000},
            ],
        }]),
    )
}

/// Messages that wait, `guest-1` and on, each with so many lines between its first and its last.
#[must_use]
pub fn tall(lines: &[usize]) -> Value {
    let messages = { lines.iter().enumerate() }.map(|(index, lines)| {
        let lines: String = (1..=*lines)
            .map(|line| format!("{line}. The lamp turns once in ten seconds.\n"))
            .collect();
        json!({
            "id": format!("guest-{}", index + 1), "status": "pending", "attachments": [],
            "submittedAt": "2026-12-21T11:58:00.000Z",
            "text": format!("This is where it starts.\n{lines}Thanks!"),
        })
    });
    let messages: Vec<Value> = messages.collect();
    share("2026-12-22T09:00:00.000Z", Some("Ada"), &json!(messages))
}

/// Guest links are on, and the session may do what `scopes` says.
pub fn offered(main: &mut Main, scopes: &[&str]) {
    let mut config = main.server_config().value().clone();
    config["settings"]["guestSharingEnabled"] = json!(true);
    main.set_config(&config);
    allow(main, scopes);
}

/// The server says how the open thread is shared; null: not at all.
pub fn say(main: &mut Main, share: &Value) {
    let mut view = main.view.clone();
    if let Some(thread) = &mut view.thread {
        Arc::make_mut(thread).shared = Share::read(share);
    }
    main.show_at_once(view);
}

fn shared(app: &mut App, dark: bool, share: &Value) {
    tools(app, dark);
    share_shown(app, share);
}

/// A guest writes the first message of a thread, longer than the pane.
fn first(app: &mut App, dark: bool) {
    show(app, dark, thread_of(Vec::new(), &[]));
    share_shown(app, &tall(&[40]));
}

fn share_shown(app: &mut App, share: &Value) {
    // Else every link has expired by the day the picture is taken.
    app.hold_clock(|| NOW);
    if let Some(main) = app.main_mut() {
        // As soon as it is shown, the app asks what the session may.
        say(main, share);
        offered(main, &OWNER);
    }
}

fn names(app: &mut App, dark: bool) {
    shared(app, dark, &named());
    if let Some(main) = app.main_mut()
        && let Some(file) = invented(240, 160, 200)
    {
        main.keep_picture_file("guest-picture", file);
    }
}

/// Guest links are switched off while a thread is shared.
fn paused(app: &mut App, dark: bool) {
    shared(app, dark, &active());
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["settings"]["guestSharingEnabled"] = json!(false);
        main.set_config(&config);
    }
}

/// A new link is wanted while a guest's messages wait.
fn waits(app: &mut App, dark: bool) {
    shared(app, dark, &messages());
    if let Some(main) = app.main_mut() {
        main.open_guest_share("t1");
    }
}

fn ask(app: &mut App, dark: bool) {
    let now = app.now;
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        // The menu asks what the session may.
        main.open_title_menu("t1", None, now);
        offered(main, &OWNER);
        main.close_title_menu();
        main.open_guest_share("t1");
    }
}

/// Over the port that the machine opened at home, where it makes no link.
fn at_home(app: &mut App, dark: bool) {
    ask(app, dark);
    if let Some(main) = app.main_mut() {
        connect_scenes::at_the_port_at_home(main);
    }
}

fn made(app: &mut App, dark: bool) {
    ask(app, dark);
    if let Some(main) = app.main_mut() {
        main.create_guest_link();
        let answer = json!({"url": LINK, "share": active()});
        answer_call(main, "guestShare.create", answer);
    }
}

fn again(app: &mut App, dark: bool) {
    shared(app, dark, &active());
    if let Some(main) = app.main_mut() {
        main.open_guest_share("t1");
    }
}

/// "Guest links" in Labs, turned on, while nobody is signed in to Talia Connect.
fn labs(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Labs);
    app.connect.shows(SignIn::Out { why: None });
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({"settings": {"guestSharingEnabled": true}}));
        main.keep_preference(labs_view::ACCEPTED, json!(true));
    }
}
