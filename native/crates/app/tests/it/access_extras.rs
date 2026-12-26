//! Sharing & access: the machine's icon and the preview tunnel.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Server};
use talia_native::settings_scenes;
use talia_native::{SIZE, host_with};
use talia_native_client::access::{Ask, Reply, WRITE};
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, scene, settle};

const UPDATE: &str = "server.updateSettings";

/// A server with a tunnel, whose settings are `settings`.
fn config(settings: &Value) -> Value {
    let mut config = settings_scenes::config(46);
    config["environment"] = json!({
        "capabilities": {"previewTunnelSetting": true},
        "platform": {"os": "linux", "machine": "desktop"},
    });
    for (key, value) in settings.as_object().into_iter().flatten() {
        config["settings"][key] = value.clone();
    }
    config
}

fn heard(runtime: &mut Runtime<App>, config: &Value) {
    runtime.update(|app, _| app.main_mut().expect("main").set_config(config));
    settle(runtime);
}

/// The page, for a session that may change access and settings.
fn page(settings: &Value) -> Runtime<App> {
    let mut runtime = scene("access");
    heard(&mut runtime, &config(settings));
    runtime
}

/// The payloads of the changes of settings, with their numbers.
fn changes(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scene has no server");
    };
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == UPDATE => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn answered(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let (number, _) = changes(runtime).pop().expect("a change was sent");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

/// The number of the last question about what this session may do.
fn session_asked(runtime: &Runtime<App>) -> u64 {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scene has no server");
    };
    let numbers = actions.iter().rev().find_map(|action| match action {
        Action::Access {
            number,
            ask: Ask::Session,
        } => Some(*number),
        _ => None,
    });
    numbers.expect("the session was asked about")
}

fn said(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

fn lost() -> Refusal {
    Refusal {
        tag: NOT_REACHED.into(),
        text: NOT_CONNECTED.into(),
    }
}

fn open(runtime: &Runtime<App>) -> bool {
    assert!(runtime.find("preview-tunnel").is_some(), "no switch");
    main_of(runtime).tunnel_open()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_into_view(key.to_owned()));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

#[test]
fn the_tunnel_is_closed_until_opened_and_holds_what_the_server_says() {
    let mut runtime = page(&json!({"enablePreviewTunnel": false}));
    assert!(!open(&runtime));
    press(&mut runtime, "preview-tunnel");
    assert_eq!(
        changes(&runtime).pop().expect("sent").1,
        json!({"patch": {"enablePreviewTunnel": true}})
    );
    answered(&mut runtime, Ok(json!({"enablePreviewTunnel": true})));
    assert!(open(&runtime));
    // Read again after a new connection.
    heard(&mut runtime, &config(&json!({"enablePreviewTunnel": true})));
    assert!(open(&runtime));
    press(&mut runtime, "preview-tunnel");
    answered(&mut runtime, Ok(json!({"enablePreviewTunnel": false})));
    assert!(!open(&runtime));
}

/// The page is asked anew each time it is opened: what the session may do comes after it is drawn.
#[test]
fn an_access_not_yet_known_says_nothing_and_the_switch_keeps_its_place() {
    let mut runtime = scene("access");
    heard(
        &mut runtime,
        &config(&json!({"enablePreviewTunnel": false})),
    );
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_settings(Page::General);
    });
    settle(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Access));
    settle(&mut runtime);
    let place = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let switch = elements
            .iter()
            .find(|element| element.accessible_name.as_deref() == Some("Allow the preview tunnel"));
        switch.expect("the switch").path.clone()
    };
    let unknown = place(&runtime);
    assert_eq!(main_of(&runtime).may(WRITE), None);
    assert!(!said(&runtime).contains("cannot change"));

    for (scopes, refused) in [(vec![WRITE.to_owned()], false), (Vec::new(), true)] {
        let number = session_asked(&runtime);
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("main");
            let policy = None;
            let answer = Ok(Reply::Session { scopes, policy });
            main.heard(Event::Access { number, answer });
        });
        settle(&mut runtime);
        assert_eq!(place(&runtime), unknown);
        assert_eq!(said(&runtime).contains("cannot change its access"), refused);
        if !refused {
            // Asked again, as when the page is opened again.
            runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::General));
            settle(&mut runtime);
            runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Access));
            settle(&mut runtime);
        }
    }
}

#[test]
fn a_change_that_was_lost_never_reads_as_closed() {
    for was in [false, true] {
        let mut runtime = page(&json!({"enablePreviewTunnel": was}));
        press(&mut runtime, "preview-tunnel");
        answered(&mut runtime, Err(lost()));
        assert!(open(&runtime), "was {was}");
        // The next press closes it, whatever it was.
        press(&mut runtime, "preview-tunnel");
        assert_eq!(
            changes(&runtime).pop().expect("sent").1,
            json!({"patch": {"enablePreviewTunnel": false}})
        );
        assert!(open(&runtime), "until it is answered");
        answered(&mut runtime, Err(lost()));
        assert!(open(&runtime));
        // The server says how it is.
        heard(
            &mut runtime,
            &config(&json!({"enablePreviewTunnel": false})),
        );
        assert!(!open(&runtime));
    }
}

#[test]
fn a_tunnel_the_server_says_nothing_of_is_open() {
    let runtime = page(&json!({}));
    assert!(open(&runtime));
}

#[test]
fn without_a_connection_the_tunnel_is_not_said_to_be_closed() {
    let closed = json!({"enablePreviewTunnel": false});
    let mut runtime = page(&closed);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        view.connection = Connection::Connecting { failures: 1 };
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert!(open(&runtime));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        view.connection = Connection::Connected { failures: 0 };
        main.show_at_once(view);
    });
    settle(&mut runtime);
    // Connected again, but the server has not spoken yet.
    assert!(open(&runtime));
    heard(&mut runtime, &config(&closed));
    assert!(!open(&runtime));
}

#[test]
fn the_icon_is_saved_and_nothing_is_kept_for_the_one_that_was_found() {
    let mut runtime = page(&json!({}));
    press(&mut runtime, "machine-icon-trigger");
    press(&mut runtime, "machine-icon-option-cloud");
    assert_eq!(
        changes(&runtime).pop().expect("sent").1,
        json!({"patch": {"environmentIcon": "cloud"}})
    );
    answered(&mut runtime, Ok(json!({"environmentIcon": "cloud"})));
    assert_eq!(main_of(&runtime).server_config().machine().wire(), "cloud");
    press(&mut runtime, "machine-icon-trigger");
    press(&mut runtime, "machine-icon-option-desktop");
    assert_eq!(
        changes(&runtime).pop().expect("sent").1,
        json!({"patch": {"environmentIcon": null}})
    );
}

/// Signs an app in with `link` and waits for the settings page of access.
fn signed_in(store: Store, link: Option<&str>) -> Runtime<App> {
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    if let Some(link) = link {
        runtime.click("link");
        crate::enter(&mut runtime, link);
    }
    until(&mut runtime, "the window", |runtime| {
        runtime.find("open-settings").is_some()
    });
    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Access));
    // The switches are there before the server has said what may be changed, and take no press then.
    until(&mut runtime, "the machine's rows", |runtime| {
        runtime.find("preview-tunnel").is_some() && main_of(runtime).may(WRITE) == Some(true)
    });
    runtime
}

/// What the server keeps: the icon and the tunnel, read again by an app started anew.
#[test]
fn a_real_server_keeps_the_icon_and_the_tunnel() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("home");
    let mut runtime = signed_in(Store::in_home(&folder), Some(&link));
    // The server's default is upstream's: open.
    assert!(open(&runtime));
    press(&mut runtime, "preview-tunnel");
    until(&mut runtime, "the answer", |runtime| {
        let main = main_of(runtime);
        main.server_config().settings()["enablePreviewTunnel"] == false && !main.tunnel_open()
    });
    runtime.update(|app, _| {
        app.main_mut()
            .expect("main")
            .change_settings(json!({"patch": {"environmentIcon": "cloud"}}));
    });
    until(&mut runtime, "the icon", |runtime| {
        main_of(runtime).server_config().machine().wire() == "cloud"
    });
    drop(runtime);

    let runtime = signed_in(Store::in_home(&folder), None);
    assert!(!open(&runtime));
    assert_eq!(main_of(&runtime).server_config().machine().wire(), "cloud");
    drop(server);
}

#[test]
fn the_words_on_a_session_without_the_right_stand_with_the_rows_words() {
    let mut runtime = crate::scene_in("access", (640.0, 640.0), || talia_native::scenes::NOW);
    heard(
        &mut runtime,
        &config(&json!({"enablePreviewTunnel": false})),
    );
    // Asked again, as when the page is opened again.
    for page in [Page::General, Page::Access] {
        runtime.update(move |app, _| app.main_mut().expect("main").open_settings(page));
        settle(&mut runtime);
    }
    let number = session_asked(&runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        let answer = Ok(Reply::Session {
            scopes: Vec::new(),
            policy: None,
        });
        main.heard(Event::Access { number, answer });
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).may(WRITE), Some(false));
    assert!(said(&runtime).contains("cannot change its access"));
    let all = runtime.elements();
    let left = |start: &str| {
        let one = all.iter().find(|one| {
            let words = one.text.as_deref();
            words.is_some_and(|words| words.starts_with(start))
        });
        one.unwrap_or_else(|| panic!("no {start}")).rect[0]
    };
    let note = left("Your session on this environment cannot change its access");
    assert!(
        (note - left("Preview tunnel")).abs() < 0.5,
        "the note hangs over the card's edge"
    );
}
