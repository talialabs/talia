//! The switch that lets the devices of the account in at home without the tunnel: who may turn it on,
//! and all that turns it off.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_app::{Feature, HomeDoor, HomeWish, Registry, Want};
use tokio::sync::watch;

use crate::apps::ID;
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

#[tokio::test]
async fn it_stays_on_over_a_restart_and_is_shut_while_the_server_stops() {
    let (mut server, door) = server(true).await;
    turned_on(&server, &door).await;
    server.stop().await;
    assert!(!door.is_wanted());
    server.start().await;
    soon("it is wanted again", || door.is_wanted()).await;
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

#[tokio::test]
async fn it_ends_when_the_machine_is_taken_out_of_the_account_or_another_takes_over() {
    for is_other in [false, true] {
        let (mut server, door) = server(true).await;
        turned_on(&server, &door).await;
        let link = server.files.link().unwrap().unwrap();
        let link = if is_other {
            talia_connect::Link {
                user: "user_2".to_owned(),
                ..link
            }
        } else {
            talia_connect::Link {
                revoked: true,
                ..link
            }
        };
        server.files.set_link(&link).unwrap();
        is_over(&server, &door).await;
        server.stop().await;
    }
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
