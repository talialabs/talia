//! Sharing & access: the machine's icon and the preview tunnel.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Server};
use talia_native::settings_scenes;
use talia_native::{SIZE, host_with};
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
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_settings(Page::Access);
    });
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
fn the_icon_is_saved_and_nothing_is_kept_for_the_one_that_was_found() {
    let mut runtime = page(&json!({}));
    press(&mut runtime, "machine-icon");
    press(&mut runtime, "machine-icon/cloud");
    assert_eq!(
        changes(&runtime).pop().expect("sent").1,
        json!({"patch": {"environmentIcon": "cloud"}})
    );
    answered(&mut runtime, Ok(json!({"environmentIcon": "cloud"})));
    assert_eq!(main_of(&runtime).server_config().machine().wire(), "cloud");
    press(&mut runtime, "machine-icon");
    press(&mut runtime, "machine-icon/desktop");
    assert_eq!(
        changes(&runtime).pop().expect("sent").1,
        json!({"patch": {"environmentIcon": null}})
    );
}

/// Signs an app in with `link` and waits for the settings page of access.
fn signed_in(store: Store, link: &str) -> Runtime<App> {
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    if runtime.find("link").is_some() {
        runtime.click("link");
        crate::enter(&mut runtime, link);
    }
    until(&mut runtime, "the window", |runtime| {
        runtime.find("open-settings").is_some()
    });
    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Access));
    until(&mut runtime, "the machine's rows", |runtime| {
        runtime.find("preview-tunnel").is_some()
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
    let mut runtime = signed_in(Store::in_home(&folder), &link);
    assert!(!open(&runtime), "closed until somebody opens it");
    press(&mut runtime, "preview-tunnel");
    until(&mut runtime, "the answer", |runtime| {
        let main = main_of(runtime);
        main.server_config().settings()["enablePreviewTunnel"] == true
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

    let runtime = signed_in(Store::in_home(&folder), &link);
    assert!(open(&runtime));
    assert_eq!(main_of(&runtime).server_config().machine().wire(), "cloud");
    drop(server);
}
