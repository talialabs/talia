//! The switch that lets the devices of the account in at home without the tunnel: who may turn it on,
//! and all that turns it off.

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_app::{Feature, HomeDoor, HomeWish, Registry, Want};
use talia_connect::command::Command;
use tokio::sync::watch;

use crate::apps::{ID, MINUTE, held, ready};
use crate::commands::Person;
use crate::endings::passes;
use crate::linking::refused;
use crate::looks::run;
use crate::service::{LOOK, Linked, descriptor, soon};
use crate::support::{Answer, SCOPES, WITHOUT_SERVICE};

const FILE: &str = "connect/devices-at-home.json";
const MAY: &str = "relay:read,relay:write,access:write";

/// Stands for the port of `talia-server`.
#[derive(Clone)]
pub struct Door(Arc<Inner>);

struct Inner {
    possible: bool,
    open: watch::Sender<Vec<Value>>,
    /// What this crate wants of it.
    wish: Mutex<Option<Want<dyn HomeWish>>>,
}

impl Door {
    fn new(possible: bool) -> Self {
        Self(Arc::new(Inner {
            possible,
            open: watch::Sender::default(),
            wish: Mutex::default(),
        }))
    }

    fn is_wanted(&self) -> bool {
        let wish = self.0.wish.lock().unwrap();
        *wish.as_ref().unwrap().get().unwrap().wanted().borrow()
    }
}

impl HomeDoor for Inner {
    fn possible(&self) -> bool {
        self.possible
    }
    fn endpoints(&self) -> watch::Receiver<Vec<Value>> {
        self.open.subscribe()
    }
}

impl Feature for Door {
    fn name(&self) -> &'static str {
        "door"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn HomeDoor>(self.0.clone());
        *self.0.wish.lock().unwrap() = Some(app.wants());
    }
}

/// Linked by an app, with such a door.
async fn server(possible: bool) -> (Linked, Door) {
    let door = Door::new(possible);
    let mut server = Linked::new(ID, &[3; 32], descriptor(ID)).await;
    server.has_ids();
    server.door = Some(door.clone());
    *server.program.lock().unwrap() = crate::apps::runs(0);
    server.start().await;
    server.app_links().await;
    (server, door)
}

fn changes(on: bool, scopes: &str, more: Option<&str>) -> Request<Body> {
    let body = json!({
        "publishAgentActivity": false,
        "accountDevicesAtHome": on,
    });
    let mut request = Request::post("/api/connect/preferences").header(SCOPES, scopes);
    if let Some(more) = more {
        request = request.header(more, "yes");
    }
    request.body(Body::from(body.to_string())).unwrap()
}

async fn switched(server: &Linked, on: bool) -> Answer {
    server.send(changes(on, MAY, None)).await
}

/// On, and followed.
async fn turned_on(server: &Linked, door: &Door) {
    let answer = switched(server, true).await;
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.json()["accountDevicesAtHome"], true);
    soon("it is wanted", || door.is_wanted()).await;
}

/// It is off, and nothing is left of it that a later link could bring back.
async fn is_over(server: &Linked, door: &Door) {
    let over = || !door.is_wanted() && !server.path(FILE).exists();
    server.moves_until(LOOK, "it is over", over).await;
}

#[tokio::test]
async fn it_is_off_until_somebody_who_may_give_access_turns_it_on() {
    let (mut server, door) = server(true).await;
    let state = server.state().await;
    assert_eq!(state["accountDevicesAtHome"], false);
    assert_eq!(state["homeAddresses"], json!([]));
    assert!(!door.is_wanted());

    let refused = server
        .send(changes(true, "relay:read,relay:write", None))
        .await;
    assert_eq!(refused.status, 403);
    assert_eq!(refused.json()["requiredScope"], "access:write");
    // Let in for a day at most, it opens nothing that lasts.
    let refused = server.send(changes(true, MAY, Some(WITHOUT_SERVICE))).await;
    assert_eq!(refused.status, 403);
    assert!(!server.path(FILE).exists());

    turned_on(&server, &door).await;
    let at = json!({ "kind": "lan", "httpBaseUrl": "http://192.168.1.20:3773/" });
    door.0.open.send_replace(vec![at]);
    let state = server.state().await;
    assert_eq!(state["homeAddresses"], json!(["http://192.168.1.20:3773"]));
    // What an app says that does not know of it changes nothing.
    let other = json!({ "publishAgentActivity": false });
    let answer = server.asks("preferences", &other).await;
    assert_eq!(answer.json()["accountDevicesAtHome"], true, "{answer:?}");

    // It takes less to shut it, also without the account service.
    let off = changes(false, "relay:write", Some(WITHOUT_SERVICE));
    let answer = server.send(off).await;
    assert_eq!(answer.json()["accountDevicesAtHome"], false, "{answer:?}");
    is_over(&server, &door).await;
    server.stop().await;
}

fn alone(on: bool) -> Request<Body> {
    let body = json!({ "accountDevicesAtHome": on }).to_string();
    let request = Request::post("/api/connect/preferences").header(SCOPES, MAY);
    request.body(Body::from(body)).unwrap()
}

/// Whoever shuts it waits for nobody: not for the account service, which another change asks.
#[tokio::test]
async fn it_is_shut_before_all_else() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    let answer = json!({ "body": { "holdWebhooksWhileOffline": true } });
    let mut wanted = json!({ "publishAgentActivity": true, "holdWebhooksWhileOffline": true });
    // The second time the other change is one that opens it, when it is through.
    for opens in [false, true] {
        if opens {
            wanted["accountDevicesAtHome"] = true.into();
        }
        server.service.answers([held(answer.clone())]);
        let request = Request::post("/api/connect/preferences").header(SCOPES, MAY);
        let request = request.body(Body::from(wanted.to_string())).unwrap();
        let change = tokio::spawn(server.send(request));
        server.service.hears(1).await;
        let answer = server.send(alone(false)).await;
        assert_eq!(answer.status, 200, "{answer:?}");
        assert_eq!(answer.json()["accountDevicesAtHome"], false, "{answer:?}");
        assert!(!server.path(FILE).exists());
        server.service.let_go();
        let changed = change.await.unwrap();
        assert_eq!(changed.status, 200, "{changed:?}");
        assert_eq!(changed.json()["accountDevicesAtHome"], false, "{changed:?}");
        assert_eq!(changed.json()["holdWebhooksWhileOffline"], true);
        assert!(!server.path(FILE).exists());
    }
    is_over(&server, &door).await;
    server.stop().await;
}

#[tokio::test]
async fn an_open_port_is_shown_and_shut_although_the_preferences_cannot_be_read() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    std::fs::write(server.path("connect/preferences.json"), "{").unwrap();
    assert_eq!(server.state().await["accountDevicesAtHome"], true);
    // With the others, which cannot be changed then.
    assert_eq!(switched(&server, false).await.status, 500);
    is_over(&server, &door).await;
    for on in [true, false] {
        let answer = server.send(alone(on)).await;
        assert_eq!(answer.status, 200, "{answer:?}");
        assert_eq!(answer.json()["accountDevicesAtHome"], on, "{answer:?}");
    }
    is_over(&server, &door).await;
    // Upstream's own are still asked for together.
    let half = json!({ "holdWebhooksWhileOffline": true });
    assert_eq!(server.asks("preferences", &half).await.status, 400);
    server.stop().await;
}

/// As in a folder that cannot be written any more.
#[tokio::test]
async fn it_is_shut_although_that_cannot_be_saved() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    let folder = server.path("connect");
    let before = std::fs::metadata(&folder).unwrap().permissions();
    std::fs::set_permissions(&folder, Permissions::from_mode(0o500)).unwrap();
    let answer = server.send(alone(false)).await;
    let is_there = server.path(FILE).exists();
    let state = server.state().await;
    let shut = || !door.is_wanted();
    server.moves_until(LOOK, "it is shut", shut).await;
    std::fs::set_permissions(&folder, before).unwrap();

    assert!(is_there, "the folder can still be written");
    assert_eq!(answer.status, 500, "{answer:?}");
    let said = answer.json()["message"].to_string();
    assert!(
        said.contains("opens again when the server next starts"),
        "{said}"
    );
    assert_eq!(state["accountDevicesAtHome"], false, "{state}");
    // It is tried again, and then it is off for good.
    is_over(&server, &door).await;
    turned_on(&server, &door).await;
    server.stop().await;
}

#[tokio::test]
async fn it_stays_on_over_a_restart_and_is_shut_while_the_server_stops() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    server.stop().await;
    assert!(!door.is_wanted());
    server.start().await;
    soon("it is wanted again", || door.is_wanted()).await;
    let status = async |json| {
        let said = run(&server, Person::default(), Command::Status { json }).await;
        said.unwrap()
    };
    let said: Value = serde_json::from_str(&status(true).await).unwrap();
    assert_eq!(said["accountDevicesAtHome"], true);
    assert!(status(false).await.contains("Local network access: on"));
    server.send(alone(false)).await;
    assert!(!status(false).await.contains("Local network access"));
    server.stop().await;
}

#[tokio::test]
async fn it_ends_with_the_link() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    is_over(&server, &door).await;
    server.stop().await;
}

/// `talia connect unlink` says nothing to the server.
#[tokio::test]
async fn it_ends_with_the_commands_unlink() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    std::fs::remove_file(server.path("connect/wanted.json")).unwrap();
    is_over(&server, &door).await;
    server.stop().await;
}

/// By what the service answers: what a test writes there itself, the server puts right again.
#[tokio::test]
async fn it_ends_when_the_machine_is_taken_out_of_the_account() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    let is_revoked = || server.files.link().unwrap().unwrap().revoked;
    let gone = refused(401, "RelayAuthInvalidError", &json!({ "reason": "x" }));
    server.service.always([("recovery", gone)]);
    server.clock.advance(75 * MINUTE).await;
    soon("it is shut", || !door.is_wanted()).await;
    soon("that is written down", is_revoked).await;
    assert!(!server.path(FILE).exists());

    // The account has it again: a person turns this on again, nobody else.
    server.service.always([("recovery", ready())]);
    let is_back = || !is_revoked();
    server.moves_until(MINUTE, "it is known", is_back).await;
    passes(&server, 2 * LOOK).await;
    assert!(!door.is_wanted() && !server.path(FILE).exists());
    server.stop().await;
}

#[tokio::test]
async fn it_ends_when_another_account_takes_over() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    let link = server.files.link().unwrap().unwrap();
    let user = "user_2".to_owned();
    let link = talia_connect::Link { user, ..link };
    server.files.set_link(&link).unwrap();
    is_over(&server, &door).await;
    server.stop().await;
}

/// Somebody said where the server listens, or it is a server without such a port.
#[tokio::test]
async fn where_it_cannot_be_nothing_is_said_of_it() {
    let (mut server, door) = server(false).await;
    let state = server.state().await;
    assert_eq!(state.get("accountDevicesAtHome"), None);
    assert_eq!(state.get("homeAddresses"), None);
    let answer = switched(&server, true).await;
    assert_eq!(answer.status, 400, "{answer:?}");
    assert!(!door.is_wanted() && !server.path(FILE).exists());
    server.stop().await;
}
