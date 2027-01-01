//! Letting other devices in: pairing links, the list of devices, revoking, network access.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use rune::{ElementInfo, Env, Key, KeyEvent, Runtime};
use talia_native::app::access::Confirm;
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, poll};
use talia_native::connect_switch_scenes::{self, ANYWHERE};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::access::{Ask, NewLink, Reply, Secret};
use talia_native_client::client::{Client, InUse};
use talia_native_client::connect::LinkStep;
use talia_native_client::connection::{State, WayOut};
use talia_native_client::pairing::Pairing;
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, Refusal, Store, http};
use talia_native_testing::{Home, PATIENCE, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, enter, goes_on, later, scene, scene_in, scene_timed, settle};

const CODE: &str = "EXAMPLE2CODE";

fn main_mut(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.main_mut().expect("the main screen")
}

/// The number and the request of the last one about access.
fn asked(runtime: &Runtime<App>) -> (u64, Ask) {
    let last = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Access { number, ask } => Some((*number, ask.clone())),
        _ => None,
    });
    last.expect("a request about access")
}

fn answer(runtime: &mut Runtime<App>, answer: Result<Reply, Refusal>) {
    let (number, _) = asked(runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Access { number, answer });
    });
    settle(runtime);
}

/// Presses it, turning the wheel over the page first where it stands outside the window.
fn press(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..30 {
        let Some((_, y)) = runtime.find(key) else {
            panic!("no {key}");
        };
        if runtime.try_click(key).is_ok() {
            settle(runtime);
            return;
        }
        runtime.wheel(800.0, 450.0, if y > 450.0 { -120.0 } else { 120.0 });
        settle(runtime);
    }
    panic!("{key} did not come into the window");
}

/// Everything a dump of the screen says.
fn said(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

#[test]
fn a_link_is_on_the_screen_only_while_the_page_is_open() {
    let mut runtime = scene("access");
    assert!(runtime.find("qr").is_some());
    let code = main_of(&runtime).link_code("made");
    assert_eq!(code.map(Secret::reveal), Some(CODE));
    // It is in no name, no label and no description of an element.
    let names = { runtime.elements().into_iter() }
        .filter_map(|element| element.accessible_name)
        .collect::<Vec<_>>();
    assert!(
        !names.iter().any(|name| name.contains("token=")),
        "{names:?}"
    );
    // Nor in a value of the accessibility tree, nor in a dump of the elements.
    assert!(runtime.find("url-text").is_some());
    let tree = format!("{:?}", runtime.accessibility_tree());
    assert!(tree.contains("Pairing link"), "no tree: {tree}");
    assert!(!tree.contains(CODE) && !tree.contains("token="), "{tree}");
    assert!(!said(&runtime).contains(CODE));

    press(&mut runtime, "close-settings");
    main_mut(&mut runtime).open_settings(Page::Access);
    settle(&mut runtime);
    assert!(main_of(&runtime).link_code("made").is_none());
    assert!(runtime.find("share-made").is_none());
    assert!(runtime.find("qr").is_none());
    assert!(!said(&runtime).contains(CODE));
}

#[test]
fn a_link_is_gone_when_its_time_is_over() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("access", || scenes::NOW + PASSED.load(SeqCst));
    // The scene's own link holds for ever; this one for five minutes.
    press(&mut runtime, "create-link");
    press(&mut runtime, "link-create");
    let link = NewLink {
        id: "short".into(),
        code: Secret::new("SHORTLIVED23"),
        expires: scenes::NOW + 300_000,
    };
    answer(&mut runtime, Ok(Reply::Link(link)));
    main_mut(&mut runtime).access_event(&serde_json::json!({
        "type": "pairingLinkUpserted", "payload": {"id": "short", "scopes": [],
            "createdAt": "2026-12-21T12:00:00.000Z", "expiresAt": "2026-12-21T12:05:00.000Z"}}));
    runtime.update(|_, _| ());
    settle(&mut runtime);
    assert!(runtime.find("share-short").is_some());

    PASSED.store(301_000, SeqCst);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).link_code("short").is_none());
    assert!(runtime.find("link-short").is_none());
    assert!(!said(&runtime).contains("SHORTLIVED"));
}

/// The machine says of a device that it lets it in without Talia Connect, and until when.
#[test]
fn a_device_that_is_let_in_without_talia_connect_says_so_until_it_is_over() {
    let mut runtime = scene("access");
    let without = |runtime: &Runtime<App>, id: &str| {
        let key = format!("without-connect-{id}");
        let mut all = runtime.elements().into_iter();
        all.find(|one| !one.exiting && one.key.as_deref() == Some(&*key))
            .and_then(|one| one.text)
    };
    assert_eq!(without(&runtime, "phone"), None);
    // The scenes' time is 2026-12-21 12:00.
    for (id, until) in [
        ("phone", "2026-12-22T09:00:00.000Z"),
        ("browser", "2026-12-21T11:00:00.000Z"),
    ] {
        main_mut(&mut runtime).access_event(&serde_json::json!({
            "type": "clientUpserted", "payload": {"sessionId": id, "subject": "cloud-connect",
                "scopes": [], "client": {"label": id, "deviceType": "desktop"},
                "issuedAt": "2026-12-21T09:00:00.000Z", "expiresAt": "2026-12-21T12:10:00.000Z",
                "connected": true, "current": false, "connectOutageUntil": until}}));
    }
    runtime.update(|_, _| ());
    settle(&mut runtime);
    let said = without(&runtime, "phone").expect("it is said");
    assert!(
        said.starts_with("Talia Connect cannot be reached. Let in without it until "),
        "{said}"
    );
    assert_eq!(without(&runtime, "browser"), None, "that is over");
}

#[test]
fn a_device_loses_access_only_after_the_question() {
    let mut runtime = scene("access");
    let before = actions(&runtime).len();
    press(&mut runtime, "revoke-phone");
    assert_eq!(actions(&runtime).len(), before);
    press(&mut runtime, "revoke-no");
    assert_eq!(actions(&runtime).len(), before);
    assert!(main_of(&runtime).access_question().is_none());

    press(&mut runtime, "revoke-phone");
    let question = main_of(&runtime).access_question().cloned();
    assert!(matches!(question, Some(Confirm::Device { name, .. }) if name == "Phone"));
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "revoke-yes");
    let (_, ask) = asked(&runtime);
    assert_eq!(
        ask,
        Ask::RevokeClient {
            session_id: "phone".into()
        }
    );
    // Pressed again while it is under way, it is not sent again.
    let sent = actions(&runtime).len();
    runtime.click("revoke-phone");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), sent);
    // This app has no button to take its own access.
    assert!(runtime.find("revoke-this").is_none());
}

#[test]
fn what_could_not_be_sent_says_so() {
    let mut runtime = scene("access");
    press(&mut runtime, "revoke-others");
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "revoke-yes");
    assert_eq!(asked(&runtime).1, Ask::RevokeOthers);
    let refusal = Refusal {
        tag: NOT_REACHED.into(),
        text: NOT_CONNECTED.into(),
    };
    answer(&mut runtime, Err(refusal));
    assert_eq!(
        toasted(&runtime),
        toast("Could not revoke other clients", NOT_CONNECTED)
    );
    assert_eq!(main_of(&runtime).access_problem(), Some(NOT_CONNECTED));

    // A refusal of the server has the web app's words.
    press(&mut runtime, "revoke-link-made");
    let refusal = Refusal {
        tag: "Refused".into(),
        text: String::new(),
    };
    answer(&mut runtime, Err(refusal));
    assert_eq!(
        toasted(&runtime),
        toast(
            "Could not revoke pairing link",
            "Failed to revoke pairing link."
        )
    );
}

#[test]
fn the_dialog_makes_a_link_with_the_chosen_permissions() {
    let mut runtime = scene("access");
    press(&mut runtime, "create-link");
    enter(&mut runtime, "Kitchen tablet");
    settle(&mut runtime);
    let (_, ask) = asked(&runtime);
    let Ask::Link { label, scopes } = ask else {
        panic!("{ask:?}")
    };
    assert_eq!(label.as_deref(), Some("Kitchen tablet"));
    assert_eq!(scopes.len(), 16);
    // While it is under way the dialog stays; a second press sends nothing.
    let sent = actions(&runtime).len();
    enter(&mut runtime, "");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), sent);
    let link = NewLink {
        id: "kitchen".into(),
        code: Secret::new(CODE),
        expires: i64::MAX,
    };
    answer(&mut runtime, Ok(Reply::Link(link)));
    assert!(main_of(&runtime).pairing_dialog().is_none());
    assert!(main_of(&runtime).link_is_shared("kitchen"));
}

fn element(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let found = { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}"))
}

/// The line of text of an element.
fn line(runtime: &Runtime<App>, key: &str) -> String {
    element(runtime, key).text.unwrap_or_default()
}

fn off(runtime: &Runtime<App>, key: &str) -> bool {
    element(runtime, key).disabled
}

/// In a narrow window the QR code goes under the link, which keeps a width to be read in, and in a
/// wide one it stands beside it.
#[test]
fn the_pairing_link_is_not_squeezed_by_its_code_in_a_narrow_window() {
    let runtime = scene_in("access", (400.0, 860.0), || scenes::NOW);
    let [left, top, wide, high] = element(&runtime, "share-panel").rect;
    let [_, link, link_wide, link_high] = element(&runtime, "url").rect;
    assert!(
        link_wide >= wide - 1.0,
        "the link has {link_wide} of {wide}"
    );
    let [x, y, w, h] = element(&runtime, "qr").rect;
    assert!(y >= link + link_high, "the code is beside the link");
    assert!(x >= left && x + w <= left + wide, "the code is cut off");
    assert!(y + h <= top + high, "the code runs out of its card");
    crate::still::forget();
    let runtime = scene("access");
    let [_, link, link_wide, _] = element(&runtime, "url").rect;
    let [_, y, ..] = element(&runtime, "scan").rect;
    assert!(link_wide >= 240.0, "{link_wide}");
    assert!((y - link).abs() < 1.0, "the code is under the link");
}

/// In a narrow window the buttons go under the title, and in a wide one they stand beside it.
#[test]
fn the_buttons_of_pairing_are_not_cut_off_in_a_narrow_window() {
    let runtime = scene_in("access", (400.0, 860.0), || scenes::NOW);
    let [_, top, ..] = element(&runtime, "pairing-head").rect;
    for key in ["use-in-another-app", "create-link"] {
        let [x, y, w, _] = element(&runtime, key).rect;
        assert!(x >= 0.0 && x + w <= 384.0, "{key}: {x} to {}", x + w);
        assert!(y >= top + 24.0, "{key} is beside the title");
    }
    crate::still::forget();
    let runtime = scene("access");
    let [_, y, _, h] = element(&runtime, "pairing-head").rect;
    for key in ["use-in-another-app", "create-link"] {
        let [_, at, ..] = element(&runtime, key).rect;
        assert!(at < y + h && h < 48.0, "{key} is under the title");
    }
}

pub(crate) fn polled(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn connection(runtime: &mut Runtime<App>, state: State) {
    runtime.update(move |app, _| {
        app.main_mut().expect("the main screen").view.connection = state;
    });
    polled(runtime);
}

#[test]
fn two_devices_of_one_name_are_told_apart_before_the_press() {
    let mut runtime = scene("access");
    for (id, address) in [("laptop-1", "192.0.2.21"), ("laptop-2", "192.0.2.22")] {
        main_mut(&mut runtime).access_event(&serde_json::json!({
            "type": "clientUpserted", "payload": {"sessionId": id, "scopes": [],
                "client": {"label": "talia desktop", "deviceType": "desktop", "os": "Linux",
                    "ipAddress": address},
                "issuedAt": "2026-12-19T08:00:00.000Z",
                "lastConnectedAt": "2026-12-21T09:00:00.000Z",
                "connected": false, "current": false}}));
    }
    polled(&mut runtime);
    let first = line(&runtime, "facts-laptop-1");
    assert!(
        first.starts_with("Desktop \u{b7} Linux \u{b7} 192.0.2.21 \u{b7} Paired "),
        "{first}"
    );
    assert!(line(&runtime, "facts-laptop-2").contains("192.0.2.22"));

    press(&mut runtime, "revoke-laptop-2");
    let asked = line(&runtime, "revoke-question-words");
    for part in ["192.0.2.22", "Last seen 3h ago", "Paired "] {
        assert!(asked.contains(part), "{asked}");
    }
    press(&mut runtime, "revoke-no");
    press(&mut runtime, "revoke-others");
    assert!(said(&runtime).contains("Open pairing links stop working too."));
}

#[test]
fn without_a_connection_the_page_says_so_and_changes_nothing() {
    let mut runtime = scene("access");
    assert!(runtime.find("access-away").is_none());
    let waiting = State::Waiting {
        failures: 2,
        reason: "Connection refused".into(),
    };
    connection(&mut runtime, waiting);
    assert!(runtime.find("access-away").is_some());
    for key in [
        "create-link",
        "revoke-others",
        "revoke-link-made",
        "revoke-phone",
    ] {
        assert!(off(&runtime, key), "{key} can be pressed");
    }
    // The link may still be good: it is this app that is away.
    assert!(runtime.find("qr").is_some());

    let refused = State::Blocked {
        reason: "Sign in again".into(),
        way_out: WayOut::Pair,
    };
    connection(&mut runtime, refused);
    assert!(runtime.find("access-away").is_some());
    for key in ["qr", "url-text", "link-made", "device-phone", "create-link"] {
        assert!(runtime.find(key).is_none(), "{key} is still there");
    }
    assert!(main_of(&runtime).link_code("made").is_none());
}

/// A link is made under a clock that is `skew` off the server's: it is shown for its five minutes.
fn a_link_with_a_clock_off(clock: fn() -> i64, passed: &AtomicI64) {
    let mut runtime = scene_timed("access", clock);
    assert!(runtime.find("share-made").is_some());
    assert!(line(&runtime, "expires-made").starts_with("Expires in "));
    assert!(!line(&runtime, "expires-made").contains('h'));
    assert!(main_of(&runtime).link_code("made").is_some());
    // The one that was open before is shown too.
    assert!(runtime.find("link-elsewhere").is_some());

    passed.store(301_000, SeqCst);
    polled(&mut runtime);
    assert!(runtime.find("link-made").is_none());
    assert!(runtime.find("link-elsewhere").is_none());
    assert!(main_of(&runtime).link_code("made").is_none());
}

#[test]
fn a_clock_six_minutes_ahead_or_behind_does_not_matter() {
    static AHEAD: AtomicI64 = AtomicI64::new(0);
    static BEHIND: AtomicI64 = AtomicI64::new(0);
    a_link_with_a_clock_off(|| scenes::NOW + 360_000 + AHEAD.load(SeqCst), &AHEAD);
    a_link_with_a_clock_off(|| scenes::NOW - 360_000 + BEHIND.load(SeqCst), &BEHIND);
}

#[test]
fn a_link_made_without_the_list_is_shown() {
    let mut runtime = scene("access");
    press(&mut runtime, "close-settings");
    main_mut(&mut runtime).open_settings(Page::Access);
    settle(&mut runtime);
    let may = vec!["access:write".to_owned()];
    let policy = None;
    answer(
        &mut runtime,
        Ok(Reply::Session {
            scopes: may,
            policy,
        }),
    );
    assert!(!said(&runtime).contains("Loading pairing links"));
    assert!(said(&runtime).contains("cannot view pairing links"));

    press(&mut runtime, "create-link");
    press(&mut runtime, "link-create");
    let link = NewLink {
        id: "blind".into(),
        code: Secret::new(CODE),
        expires: scenes::NOW + 300_000,
    };
    answer(&mut runtime, Ok(Reply::Link(link)));
    assert!(runtime.find("link-blind").is_some());
    assert!(runtime.find("url-text").is_some());
    press(&mut runtime, "revoke-link-blind");
    answer(&mut runtime, Ok(Reply::Revoked(true)));
    assert!(runtime.find("link-blind").is_none());
}

#[test]
fn a_link_that_was_already_used_is_not_called_revoked() {
    let mut runtime = scene("access");
    press(&mut runtime, "revoke-link-made");
    answer(&mut runtime, Ok(Reply::Revoked(false)));
    let words = "This link was already used or over. Check the list of devices.";
    assert_eq!(main_of(&runtime).access_problem(), Some(words));
    assert_eq!(
        toasted(&runtime),
        toast("Could not revoke pairing link", words)
    );
}

/// What a camera reads of the QR code on the screen.
fn scanned(runtime: &Runtime<App>) -> String {
    let qr = element(runtime, "qr");
    let [left, top, width, height] = qr.rect;
    // Four pixels a point; a module is a whole number of points.
    let scale = 4.0;
    let inside = format!("{}/", qr.path);
    let dark: Vec<[f32; 4]> = { runtime.elements().into_iter() }
        .filter(|one| one.path.starts_with(&inside))
        .map(|one| one.rect)
        .collect();
    assert!(dark.len() > 50, "{}", dark.len());
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (across, down) = ((width * scale) as usize, (height * scale) as usize);
    let mut picture = rqrr::PreparedImage::prepare_from_greyscale(across, down, |x, y| {
        #[expect(clippy::cast_precision_loss)]
        let (x, y) = (
            left + (x as f32 + 0.5) / scale,
            top + (y as f32 + 0.5) / scale,
        );
        let black = dark.iter().any(|[from_x, from_y, w, h]| {
            x >= *from_x && x < from_x + w && y >= *from_y && y < from_y + h
        });
        if black { 0 } else { 255 }
    });
    let grids = picture.detect_grids();
    let (_, read) = grids.first().expect("a code").decode().expect("readable");
    read
}

#[test]
fn the_qr_code_reads_as_the_link() {
    let runtime = scene("access");
    assert_eq!(
        scanned(&runtime),
        format!("https://box.example.ts.net/pair#token={CODE}")
    );
}

/// The machine says how its link stands, when it is asked again. The scene's clock goes on.
fn link_stands(runtime: &mut Runtime<App>, state: &serde_json::Value) {
    link_stands_over(runtime, state, true);
}

/// The same over a way over which the machine's word for its addresses counts or does not.
fn link_stands_over(runtime: &mut Runtime<App>, state: &serde_json::Value, is_sure: bool) {
    later(31.0);
    polled(runtime);
    let state = state.clone();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        connect_switch_scenes::says_over(main, &state, is_sure);
    });
    settle(runtime);
}

/// Over a way that is not sure.
#[test]
fn where_talia_connect_leads_is_offered_only_as_the_account_has_it() {
    let far = format!("https://{ANYWHERE}");
    let state = connect_switch_scenes::linked_open();
    let mut runtime = scene_timed("access-anywhere", goes_on);
    assert_eq!(main_of(&runtime).link_address("made"), Some(far.clone()));
    link_stands_over(&mut runtime, &state, false);
    let near = "http://192.0.2.10:4773";
    let main = main_of(&runtime);
    assert_eq!(main.link_connect_address("made"), None);
    assert_eq!(main.link_address("made").as_deref(), Some(near));
    assert_eq!(main.mcp_url(), None);
    assert!(!said(&runtime).contains(ANYWHERE));
    assert!(said(&runtime).contains("signed in to the account that this machine is in"));

    // The account has the machine elsewhere, then there.
    runtime.update(|app, _| app.list_shown("https://prod-fedcba9876543210.example.org"));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).link_connect_address("made"), None);
    assert!(!said(&runtime).contains(ANYWHERE));
    let listed = far.clone();
    runtime.update(move |app, _| app.list_shown(&listed));
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.link_connect_address("made"), Some(far.clone()));
    assert_eq!(main.mcp_url().expect("a URL").0, format!("{far}/mcp"));
}

/// The switch is on already, so it is not what helps.
#[test]
fn use_in_another_app_says_why_there_is_no_url() {
    let mut runtime = scene_timed("access-cloud-on", goes_on);
    main_mut(&mut runtime).origin = "http://192.0.2.10:4773".into();
    link_stands_over(&mut runtime, &connect_switch_scenes::linked_open(), false);
    assert!(said(&runtime).contains("The URL is not known here."));
    assert!(runtime.find("not-public").is_none() && !said(&runtime).contains(ANYWHERE));
}

#[test]
fn the_talia_connect_address_is_in_a_link_only_when_chosen_and_open() {
    let near = format!("http://192.0.2.10:4773/pair#token={CODE}");
    let far = format!("https://{ANYWHERE}/pair#token={CODE}");
    let mut runtime = scene_timed("access-anywhere-offered", goes_on);
    let warned = |runtime: &Runtime<App>| runtime.find("from-anywhere").is_some();
    assert!(runtime.find("address-1").is_some());
    assert_eq!((scanned(&runtime), warned(&runtime)), (near.clone(), false));

    press(&mut runtime, "address-1");
    assert_eq!((scanned(&runtime), warned(&runtime)), (far, true));
    press(&mut runtime, "address-0");
    assert_eq!((scanned(&runtime), warned(&runtime)), (near.clone(), false));
    press(&mut runtime, "address-1");

    // The choice is of this link: the next one begins with the other address.
    let main = main_of(&runtime);
    assert!(main.link_from_anywhere("made"));
    assert_eq!(
        main.link_address("elsewhere").as_deref(),
        Some("http://192.0.2.10:4773")
    );

    // The tunnel closes.
    link_stands(&mut runtime, &connect_switch_scenes::linked());
    assert!(runtime.find("address-1").is_none());
    assert_eq!((scanned(&runtime), warned(&runtime)), (near, false));
}

/// The arrows pass over the address that is reached from anywhere, and the link stays as it was.
#[test]
fn an_arrow_over_the_talia_connect_address_does_not_put_it_in_the_link() {
    let near = format!("http://192.0.2.10:4773/pair#token={CODE}");
    let far = format!("https://{ANYWHERE}/pair#token={CODE}");
    let mut runtime = scene("access-anywhere-offered");
    runtime.update(|_, tx| tx.focus("address-0", true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Down));
    settle(&mut runtime);
    assert!(element(&runtime, "address-1").focused);
    assert!(!main_of(&runtime).link_from_anywhere("made"));
    assert_eq!(scanned(&runtime), near);
    runtime.key(KeyEvent::from(Key::Text(" ".into())));
    settle(&mut runtime);
    assert!(main_of(&runtime).link_from_anywhere("made"));
    assert_eq!(scanned(&runtime), far);
    // As the web app's: one of them is on, under the name of the whole.
    let all = element(&runtime, "addresses");
    let name = "Endpoint the pairing QR code and URL use";
    assert_eq!(
        (all.role, all.accessible_name.as_deref()),
        ("radiogroup", Some(name))
    );
    let far = element(&runtime, "address-1");
    let name = format!("Talia Connect: https://{ANYWHERE}");
    assert_eq!((far.role, far.accessible_name), ("radio", Some(name)));
}

#[test]
fn a_machine_reached_over_the_account_has_no_other_address_by_itself() {
    let mut runtime = scene("access-anywhere-offered");
    main_mut(&mut runtime).view.way = Some(InUse {
        saved: "https://0123456789abcdef.connect.invalid".into(),
        origin: format!("https://{ANYWHERE}"),
        refused: Vec::new(),
        pairs: false,
        quick: false,
    });
    settle(&mut runtime);
    // Nothing leads there until the person says so.
    assert_eq!(main_of(&runtime).link_address("made"), None);
    assert!(runtime.find("qr").is_none() && runtime.find("url").is_none());
    assert!(said(&runtime).contains("Choose the address for the link."));
    press(&mut runtime, "address-0");
    assert_eq!(
        scanned(&runtime),
        format!("https://{ANYWHERE}/pair#token={CODE}")
    );
    assert!(runtime.find("from-anywhere").is_some());
}

/// The app was itself paired with such a link, so the address is where it reaches the machine.
#[test]
fn an_app_paired_at_the_talia_connect_address_never_shares_it_by_itself() {
    let nothing = |runtime: &Runtime<App>, when: &str| {
        assert_eq!(main_of(runtime).link_address("made"), None, "{when}");
        for key in ["url", "qr", "from-anywhere", "copy-link-made"] {
            assert!(runtime.find(key).is_none(), "{key} {when}");
        }
    };
    // The second has no form by which it is known: only what the machine said tells.
    for name in [ANYWHERE, "box.example.org"] {
        let offered = || {
            let mut runtime = scene_timed("access-anywhere-offered", goes_on);
            main_mut(&mut runtime).origin = format!("https://{name}");
            let mut open = connect_switch_scenes::linked_open();
            open["tunnelHostname"] = name.into();
            link_stands(&mut runtime, &open);
            nothing(&runtime, "before the choice");
            press(&mut runtime, "address-0");
            let far = format!("https://{name}/pair#token={CODE}");
            assert_eq!(scanned(&runtime), far);
            assert!(runtime.find("from-anywhere").is_some());
            runtime
        };
        let mut runtime = offered();
        let main = main_mut(&mut runtime);
        let mut view = main.view.clone();
        view.connection = State::Connecting { failures: 1 };
        main.show_at_once(view);
        settle(&mut runtime);
        nothing(&runtime, "without a connection");

        let mut runtime = offered();
        main_mut(&mut runtime).show_connect_step(LinkStep::Closing);
        settle(&mut runtime);
        nothing(&runtime, "while it is switched");

        let mut runtime = offered();
        let mut elsewhere = connect_switch_scenes::linked_open();
        elsewhere["managedTunnelActive"] = false.into();
        elsewhere["tunnelHostname"] = serde_json::Value::Null;
        link_stands(&mut runtime, &elsewhere);
        nothing(&runtime, "when the tunnel is closed");
    }

    // Before the machine has said anything.
    let mut runtime = scene("access");
    main_mut(&mut runtime).origin = format!("https://{ANYWHERE}");
    settle(&mut runtime);
    nothing(&runtime, "at the start");
}

#[test]
fn a_link_that_may_set_up_talia_connect_does_not_get_its_address() {
    let mut runtime = scene("access-anywhere");
    let event = serde_json::json!({"type": "pairingLinkUpserted", "payload": {
        "id": "made", "scopes": ["relay:configure"], "subject": "one-time-token",
        "createdAt": "2026-12-21T12:00:00.000Z", "expiresAt": "2026-12-21T12:04:59.000Z"}});
    main_mut(&mut runtime).access_event(&event);
    settle(&mut runtime);
    assert!(!main_of(&runtime).link_from_anywhere("made"));
    assert_eq!(
        scanned(&runtime),
        format!("http://192.0.2.10:4773/pair#token={CODE}")
    );
}

#[test]
fn pair_a_second_client_with_a_link_made_here_and_revoke_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let link = server.pairing_url.clone();
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "pairing", |runtime| {
        runtime.state.main().is_some()
    });

    runtime.click("open-settings");
    runtime.frame(FRAME);
    runtime.click("nav-access");
    until(&mut runtime, "the list", |runtime| {
        let devices = runtime.state.main().and_then(|main| main.devices());
        devices.is_some_and(|devices| devices.len() == 1) && runtime.find("create-link").is_some()
    });

    runtime.click("create-link");
    until(&mut runtime, "the dialog", |runtime| {
        runtime.find("link-create").is_some()
    });
    enter(&mut runtime, "Kitchen tablet");
    until(&mut runtime, "the link", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let links = main.open_links().unwrap_or_default();
        let made = links.iter().any(|one| main.link_code(&one.id).is_some());
        made && main.pairing_dialog().is_none() && runtime.find("url").is_some()
    });
    // The server is on this machine: there is nothing to scan.
    assert!(runtime.find("qr").is_none());
    assert!(runtime.find("no-qr").is_some());
    let main = main_of(&runtime);
    let links = main.open_links().unwrap_or_default();
    let id = links.first().expect("a link").id.clone();
    let code = main.link_code(&id).expect("its code");
    let address = main.link_address(&id).expect("an address");
    let url = talia_native_client::access::pairing_url(&address, code).expect("a link");

    let pairing = Pairing::parse(url.reveal()).expect("a pairing link");
    let session = tokio.block_on(http::pair(&pairing)).expect("a session");
    let mut second = Client::start(session, || {}).expect("a client");
    let connected = tokio.block_on(async {
        let until = second.until(|view| matches!(view.connection, State::Connected { .. }));
        tokio::time::timeout(PATIENCE, until).await
    });
    assert!(
        connected.is_ok_and(|view| view.is_some()),
        "it did not connect"
    );

    let other = |runtime: &Runtime<App>| {
        let devices = runtime.state.main().and_then(|main| main.devices());
        let mut others = devices.into_iter().flatten().filter(|one| !one.current);
        others.next().map(|one| one.session_id.clone())
    };
    until(&mut runtime, "the second device", |runtime| {
        other(runtime).is_some() && runtime.find(&format!("link-{id}")).is_none()
    });
    let device = other(&runtime).expect("the second device");

    let revoke = format!("revoke-{device}");
    runtime.update(move |_, tx| tx.scroll_into_view(revoke));
    crate::settle(&mut runtime);
    runtime.click(&format!("revoke-{device}"));
    until(&mut runtime, "the question", |runtime| {
        runtime.find("revoke-yes").is_some()
    });
    crate::threads::wait_out_a_double_click(&mut runtime);
    runtime.click("revoke-yes");
    until(&mut runtime, "the device to be gone", |runtime| {
        other(runtime).is_none() && runtime.find(&format!("device-{device}")).is_none()
    });
    let refused = tokio.block_on(async {
        let until = second.until(|view| {
            matches!(
                view.connection,
                State::Blocked {
                    way_out: WayOut::Pair,
                    ..
                }
            )
        });
        tokio::time::timeout(PATIENCE, until).await
    });
    assert!(
        refused.is_ok_and(|view| view.is_some()),
        "it still has access"
    );

    // The same server says who reaches it, and gives a code for an agent.
    until(&mut runtime, "who can connect", |runtime| {
        said(runtime).contains("Only this machine can connect.")
    });
    main_mut(&mut runtime).open_mcp_wizard();
    runtime.frame(FRAME);
    runtime.click("app-openclaw");
    runtime.frame(FRAME);
    runtime.click("mcp-next");
    runtime.frame(FRAME);
    runtime.click("mcp-next");
    runtime.frame(FRAME);
    runtime.click("get-code");
    until(&mut runtime, "the approval code", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.approval_code().is_some()
    });

    drop((runtime, second));
    tokio.block_on(server.kill());
}

#[test]
fn the_server_s_addresses_are_said_and_one_is_chosen() {
    let mut runtime = scene("access-network");
    assert!(said(&runtime).contains("Remote access is already configured."));
    assert!(said(&runtime).contains("http://192.0.2.10:4773"));
    assert!(said(&runtime).contains("Devices on your private network"));
    // Tailscale HTTPS has its own row and is not one of the others.
    assert!(runtime.find("tailscale").is_some());
    assert!(runtime.find("endpoint-1").is_some());
    assert!(runtime.find("endpoint-2").is_none());
    // The app is reached over https.
    assert!(said(&runtime).contains("https://box.example.ts.net/mcp"));

    press(&mut runtime, "endpoint-1/set-default");
    let reachable = main_of(&runtime).reachable().expect("an address");
    assert_eq!(reachable.url, "http://198.51.100.7:4773");
    assert!(runtime.find("endpoint-1/default").is_some());
    assert!(runtime.find("endpoint-0/set-default").is_some());
    press(&mut runtime, "more-addresses");
    assert!(runtime.find("endpoint-0").is_none());

    // The choice stays when the page is opened again.
    press(&mut runtime, "close-settings");
    main_mut(&mut runtime).open_settings(Page::Access);
    settle(&mut runtime);
    let may = vec!["environment:maintain".to_owned()];
    let policy = Some("remote-reachable".to_owned());
    answer(
        &mut runtime,
        Ok(Reply::Session {
            scopes: may,
            policy,
        }),
    );
    let reachable = main_of(&runtime).reachable().expect("an address");
    assert_eq!(reachable.url, "http://198.51.100.7:4773");
}

/// Over plain HTTP at home the app does not learn them, which is not as if there were none.
#[test]
fn addresses_that_are_not_shown_over_this_way_are_said_to_be_there() {
    let mut runtime = scene("access-network");
    assert!(runtime.find("copy-address").is_some());
    let mut config = main_of(&runtime).server_config().value().clone();
    let all = config.as_object_mut().expect("an object");
    all.remove("directEndpoints");
    all.insert("directEndpointsWithheld".to_owned(), true.into());
    main_mut(&mut runtime).set_config(&config);
    settle(&mut runtime);
    assert!(runtime.find("reachable").is_some() && runtime.find("copy-address").is_none());
    assert!(said(&runtime).contains("Shown when connected over Talia Connect, HTTPS or SSH."));
}

#[test]
fn the_tailscale_switch_asks_first_and_is_locked_by_a_policy() {
    let mut runtime = scene("access-tailscale-on");
    assert!(said(&runtime).contains("Everyone on your tailnet can reach this server here."));
    assert!(said(&runtime).contains("https://box.example.ts.net"));
    press(&mut runtime, "tailscale-switch");
    assert!(said(&runtime).contains("Disable Tailscale HTTPS?"));
    press(&mut runtime, "tailscale-no");
    assert!(runtime.state.tailnet.question().is_none());

    // It is off, and Tailscale still has the route.
    let runtime = scene("access-tailscale-left");
    let left = "The Tailscale route on port 443 could not be taken down yet";
    assert!(said(&runtime).contains(left));
    assert!(said(&runtime).contains("tailscale serve --https=443 --set-path=/ off"));
    let runtime = scene("access-tailscale-network");
    assert!(said(&runtime).contains("Tailscale is on another network now."));
    let runtime = scene("access-tailscale-program");
    // The command is the end of the words, so that it can be read and copied by itself.
    let left = "The Tailscale route on port 443 leads to another program now. Until it is gone \
                nothing is published on port 8443. Look before you remove it: tailscale serve \
                --https=443 --set-path=/ off";
    let mut all = runtime.elements().into_iter();
    assert!(all.any(|one| one.text.as_deref() == Some(left)));
    // What becomes of somebody's own lines is said before.
    let runtime = scene("access-tailscale-own-lines");
    assert!(said(&runtime).contains("Lines that go: Nice=5."));

    let mut runtime = scene("access-tailscale-managed");
    assert!(said(&runtime).contains("Example's policy does not allow"));
    assert!(!runtime.state.may_publish());
    runtime.update(|app, _| app.press_tailnet());
    assert!(runtime.state.tailnet.question().is_none());

    // The port that was not looked at yet is not taken for the one that was.
    let mut runtime = scene("access-tailscale-setup");
    assert!(said(&runtime).contains("Restart and enable"));
    runtime.update(|app, _| *app.tailnet_port() = rune::TextEdit::new("0"));
    settle(&mut runtime);
    assert!(said(&runtime).contains("Enter a port from 1 to 65535."));
    assert!(!said(&runtime).contains("Restart and enable"));
}

/// Another machine's server is not this computer's to change.
#[test]
fn a_server_elsewhere_has_no_tailscale_switch() {
    let runtime = scene("access-network");
    assert!(runtime.find("tailscale").is_some());
    assert!(runtime.find("tailscale-switch").is_none());
}

#[test]
fn without_the_maintain_scope_nothing_is_said_of_the_network() {
    let mut runtime = scene("access-network");
    press(&mut runtime, "close-settings");
    main_mut(&mut runtime).open_settings(Page::Access);
    settle(&mut runtime);
    let may = vec!["access:read".to_owned()];
    let policy = Some("remote-reachable".to_owned());
    answer(
        &mut runtime,
        Ok(Reply::Session {
            scopes: may,
            policy,
        }),
    );
    assert!(runtime.find("network-access").is_none());
    assert!(runtime.find("reachable").is_none());
    // The address for an agent is for everybody who is let in.
    assert!(runtime.find("copy-mcp").is_some());
}

/// The dialog that gives an agent the server's URL: the level, and the code asked for on a press.
#[test]
fn an_agent_is_given_a_level_and_a_code_for_it() {
    let mut runtime = scene("access-mcp");
    assert!(said(&runtime).contains("Which app?"));
    press(&mut runtime, "app-claude");
    press(&mut runtime, "mcp-next");
    assert!(said(&runtime).contains("What can Claude do?"));
    assert_eq!(main_of(&runtime).mcp_level(), Some("auto"));
    press(&mut runtime, "level-full-access");
    press(&mut runtime, "mcp-next");
    assert!(said(&runtime).contains("Open in Claude"));
    assert!(said(&runtime).contains("https://talia.example.com/mcp"));
    assert!(said(&runtime).contains("Code to approve Full access"));

    press(&mut runtime, "get-code");
    let want = Ask::ApprovalCode {
        access: "full-access",
    };
    assert_eq!(asked(&runtime).1, want);
    answer(&mut runtime, Ok(Reply::Code(Secret::new(CODE))));
    assert!(runtime.find("code-expires").is_some());
    assert!(!said(&runtime).contains(CODE));
    let tree = format!("{:?}", runtime.accessibility_tree());
    assert!(!tree.contains(CODE), "{tree}");

    // Another level takes the code away.
    press(&mut runtime, "mcp-back");
    press(&mut runtime, "level-read-only");
    press(&mut runtime, "mcp-next");
    assert!(main_of(&runtime).approval_code().is_none());
    assert!(runtime.find("get-code").is_some());

    press(&mut runtime, "mcp-done");
    assert!(main_of(&runtime).mcp_wizard().is_none());
}

#[test]
fn a_code_that_does_not_come_is_said_and_a_late_one_is_not_kept() {
    let mut runtime = scene("access-mcp-level");
    press(&mut runtime, "mcp-next");
    press(&mut runtime, "get-code");
    let refused = Refusal {
        tag: "Refused".to_owned(),
        text: String::new(),
    };
    answer(&mut runtime, Err(refused));
    assert!(said(&runtime).contains("Could not get a code from"));
    press(&mut runtime, "get-code");
    press(&mut runtime, "mcp-done");
    answer(&mut runtime, Ok(Reply::Code(Secret::new(CODE))));
    assert!(main_of(&runtime).mcp_wizard().is_none());
    main_mut(&mut runtime).open_mcp_wizard();
    assert!(main_of(&runtime).approval_code().is_none());
}

#[test]
fn an_address_no_cloud_reaches_offers_the_apps_that_run_beside_it() {
    let runtime = scene("access-mcp-private");
    assert!(runtime.find("app-openclaw").is_some());
    assert!(runtime.find("app-hermes-agent").is_some());
    assert!(runtime.find("app-claude").is_none());
    assert!(said(&runtime).contains("need a public address"));
}

/// What an app in a cloud needs stands in the dialog, with the switch, until the tunnel is there.
#[test]
fn an_app_in_a_cloud_is_offered_once_talia_connect_leads_to_the_machine() {
    let far = format!("https://{ANYWHERE}/mcp");
    let mut runtime = scene_timed("access-cloud-off", goes_on);
    assert!(runtime.find("app-openclaw").is_some());
    assert!(runtime.find("app-claude").is_none());
    assert!(said(&runtime).contains("Each app still needs your approval."));
    assert!(
        runtime
            .find("not-public/talia-connect-row/talia-connect")
            .is_some()
    );
    // The switch does more than looking again.
    assert!(runtime.find("check-again").is_none());

    // It is open, and nobody has got there yet.
    let mut open = connect_switch_scenes::linked_open();
    open["reachability"] = serde_json::Value::Null;
    for state in [open, connect_switch_scenes::linked_unreached()] {
        link_stands(&mut runtime, &state);
        assert!(runtime.find("app-claude").is_none());
        assert!(runtime.find("check-again").is_some());
    }
    link_stands(&mut runtime, &connect_switch_scenes::linked_open());
    assert!(runtime.find("not-public").is_none());
    press(&mut runtime, "app-claude");
    press(&mut runtime, "mcp-next");
    press(&mut runtime, "mcp-next");
    assert!(runtime.find("hand-over").is_some());
    let url = |runtime: &Runtime<App>| main_of(runtime).mcp_url().expect("an address").0;
    assert_eq!(url(&runtime), far);

    // The tunnel closes: Claude is not opened with an address that it cannot reach.
    link_stands(&mut runtime, &connect_switch_scenes::unlinked());
    assert_eq!(url(&runtime), "http://127.0.0.1:4773/mcp");
    assert!(runtime.find("hand-over").is_none() && runtime.find("get-code").is_none());
    assert!(runtime.find("not-public").is_some());
    link_stands(&mut runtime, &connect_switch_scenes::linked_open());
    assert!(runtime.find("hand-over").is_some());
}

#[test]
fn check_again_has_the_machine_look_at_its_tunnel() {
    let looks = |runtime: &Runtime<App>| {
        let asked = actions(runtime).iter().filter_map(|action| match action {
            Action::Connect { ask, .. } => Some(format!("{ask:?}")),
            _ => None,
        });
        asked.filter(|ask| ask == "Look").count()
    };
    let mut runtime = scene("access-cloud-unreached");
    // The first look at the page asks how it stands.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        connect_switch_scenes::says(main, &connect_switch_scenes::linked_unreached());
    });
    settle(&mut runtime);
    assert!(said(&runtime).contains("port 7844 is blocked"));
    press(&mut runtime, "check-again");
    assert_eq!(looks(&runtime), 1);
    assert!(said(&runtime).contains("Checking\u{2026}"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        connect_switch_scenes::says(main, &connect_switch_scenes::linked_open());
    });
    settle(&mut runtime);
    assert!(runtime.find("app-claude").is_some());
}

#[test]
fn the_page_gives_an_agent_the_address_that_works_from_anywhere() {
    let mut runtime = scene_timed("access-cloud-url", goes_on);
    let far = format!("https://{ANYWHERE}/mcp");
    let give = format!("Tunnel connected. Give this URL to a hosted agent, such as ChatGPT: {far}");
    assert!(said(&runtime).contains(&give));
    link_stands(&mut runtime, &connect_switch_scenes::linked_unreached());
    assert!(said(&runtime).contains("Talia Connect is unreachable right now"));
    link_stands(&mut runtime, &connect_switch_scenes::unlinked());
    assert!(said(&runtime).contains("running on this machine: http://127.0.0.1:4773/mcp"));
    assert!(!said(&runtime).contains(&far));
}

#[test]
fn a_session_gives_an_agent_no_more_than_it_has() {
    let mut runtime = scene("access-mcp");
    press(&mut runtime, "mcp-close");
    press(&mut runtime, "close-settings");
    main_mut(&mut runtime).open_settings(Page::Access);
    settle(&mut runtime);
    let may = vec!["access:write".to_owned(), "orchestration:read".to_owned()];
    let policy = None;
    answer(
        &mut runtime,
        Ok(Reply::Session {
            scopes: may,
            policy,
        }),
    );
    press(&mut runtime, "use-in-another-app");
    assert_eq!(main_of(&runtime).mcp_level(), Some("read-only"));
    assert!(main_of(&runtime).level_refusal("auto").is_some());
    main_mut(&mut runtime).choose_level("full-access");
    assert_eq!(main_of(&runtime).mcp_level(), Some("read-only"));

    // The keyboard comes to it, and it says why it is not given.
    press(&mut runtime, "app-claude");
    press(&mut runtime, "mcp-next");
    let auto = element(&runtime, "level-auto");
    let name = auto.accessible_name.expect("a name");
    assert!(name.contains("This device cannot grant this on"), "{name}");
    assert!(auto.disabled && auto.focusable);
    press(&mut runtime, "level-auto");
    assert_eq!(main_of(&runtime).mcp_level(), Some("read-only"));
}
