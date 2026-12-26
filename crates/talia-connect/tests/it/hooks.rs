//! The webhooks that come over the account service, against what upstream says to
//! the same requests (`tests/upstream/expected/hooks.json`), and where the
//! service takes them.

use std::path::Path;

use serde_json::{Value, json};
use talia_connect::{Link, Tunnel};
use talia_kernel::RelayedDelivery;

use crate::apps::{ready, server as linked};
use crate::linking::{given, text};
use crate::service::{LOOK, soon};
use crate::support::{PORT, Server};

fn recorded() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected/hooks.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn link(recorded: &Value, service: &str, host: &str) -> Link {
    Link {
        service: service.to_owned(),
        issuer: text(&recorded["issuer"]).to_owned(),
        user: "user_recorded".to_owned(),
        credential: "unused".to_owned(),
        service_key: text(&recorded["serviceKey"]).to_owned(),
        host: Some(host.to_owned()),
        tunnel: Some(Tunnel {
            id: "tunnel-1".to_owned(),
            port: PORT,
            since: "then".to_owned(),
        }),
        wish: "then".to_owned(),
        revoked: false,
    }
}

async fn server(recorded: &Value) -> Server {
    Server::start(text(&recorded["environmentId"]), &[3; 32], json!({})).await
}

#[tokio::test]
async fn only_a_note_of_the_service_for_this_very_request_counts() {
    let recorded = recorded();
    let server = server(&recorded).await;
    for is_linked in [false, true] {
        if is_linked {
            let link = link(&recorded, text(&recorded["issuer"]), "unused");
            server.files.set_link(&link).unwrap();
        }
        for case in recorded["cases"].as_array().unwrap() {
            let headers: Vec<(String, String)> = case["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| (name.clone(), text(value).to_owned()))
                .collect();
            let vouched = server.hooks.delivery(text(&case["hookId"]), &headers).await;
            let expected = case["vouched"].as_object().filter(|_| is_linked);
            let expected = expected.map(|delivery| RelayedDelivery {
                id: text(&delivery["deliveryId"]).to_owned(),
                received_at: text(&delivery["receivedAt"]).to_owned(),
            });
            assert_eq!(vouched, expected, "{}", case["words"]);
        }
    }
}

#[tokio::test]
async fn the_service_takes_the_hooks_where_upstream_says() {
    let recorded = recorded();
    let server = server(&recorded).await;
    for it in recorded["addresses"].as_array().unwrap() {
        let mut link = link(&recorded, text(&it["service"]), text(&it["host"]));
        server.files.set_link(&link).unwrap();
        let address = server.hooks.address().await;
        assert_eq!(address.as_deref(), it["address"].as_str(), "{it}");
        // The account took it back, which may be a mistake.
        link.revoked = true;
        server.files.set_link(&link).unwrap();
        assert_eq!(server.hooks.address().await, None, "{it}");
        link.revoked = false;
        // The account has the machine, and no way to it.
        link.tunnel = None;
        server.files.set_link(&link).unwrap();
        assert_eq!(server.hooks.address().await, None, "{it}");
    }
}

/// And who shows it hears of both.
#[tokio::test]
async fn the_address_comes_and_goes_with_the_link() {
    let mut server = linked().await;
    let hooks = server.hooks.clone().unwrap();
    let mut changes = hooks.changes().unwrap();
    assert_eq!(hooks.address().await, None);
    let given = given("tunnel-1").to_string();
    let given = given.replace("prod-0123456789.", "prod-0123456789abcdef.");
    let given = serde_json::from_str(&given).unwrap();
    server.service.answers([given, ready()]);
    assert_eq!(server.brings("user_1").await.status, 200);
    assert!(changes.has_changed().unwrap());
    changes.mark_unchanged();
    let address = format!("{}/v1/hooks/0123456789abcdef", server.service.address);
    assert_eq!(hooks.address().await.as_ref(), Some(&address));

    // The user's own tunnel goes first, and that of the link is closed.
    let own = json!({ "host": "talia.example", "setUpAt": "then" });
    std::fs::create_dir(server.path("tunnel")).unwrap();
    for (own, shown) in [(Some(own), None), (None, Some(&address))] {
        changes.mark_unchanged();
        match own {
            Some(own) => server.write("tunnel/setting.json", &own),
            None => std::fs::remove_file(server.path("tunnel/setting.json")).unwrap(),
        }
        assert_eq!(hooks.address().await.as_ref(), shown);
        server.clock.advance(LOOK).await;
        soon("who shows it hears", || changes.has_changed().unwrap()).await;
    }

    changes.mark_unchanged();
    server.service.answers([json!({ "body": { "ok": true } })]);
    assert_eq!(server.asks("unlink", &Value::Null).await.status, 200);
    assert!(changes.has_changed().unwrap());
    assert_eq!(hooks.address().await, None);
    server.stop().await;
}
