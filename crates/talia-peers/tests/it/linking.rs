//! The steps of `upstream/links.mjs`, which played them with two upstream
//! servers.

use std::os::unix::fs::PermissionsExt as _;

use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::support::{Expected, Side, plain};

struct Steps {
    expected: Expected,
    names: Vec<(String, &'static str)>,
}

impl Steps {
    fn check(&mut self, step: &str, answer: &Value) {
        self.compare(step, "answer", answer);
    }

    fn compare(&mut self, step: &str, key: &str, got: &Value) {
        let got: Value = serde_json::from_str(&plain(&got.to_string(), &self.names)).unwrap();
        let upstreams = self.expected.take(step)[key].clone();
        // What an agent is told has talia's names.
        let mut told = upstreams.clone();
        talia_agent_names::told(&mut told);
        if got != told {
            assert_eq!(got, upstreams, "{step}");
        }
    }
}

fn exchanges(side: &Side, of_sign_in: bool) -> Value {
    let all = std::mem::take(&mut *side.exchanges.lock().unwrap());
    let shown = all.into_iter().filter(|exchange| {
        exchange.path.starts_with("/oauth") || (of_sign_in && exchange.path.starts_with("/.well"))
    });
    shown
        .map(|exchange| {
            let mut shown = json!({
                "method": exchange.method,
                "path": exchange.path,
                "contentType": exchange.kind,
                "body": exchange.body,
                "status": exchange.answer.status,
            });
            if of_sign_in {
                shown["answerType"] = json!(exchange.answer.header("content-type"));
                shown["cacheControl"] = json!(exchange.answer.header("cache-control"));
            }
            shown["answer"] = if exchange.path.starts_with("/.well") {
                json!("<descriptor>")
            } else {
                json!(exchange.answer.body)
            };
            let shown = shown.as_object_mut().unwrap();
            shown.retain(|_, value| !value.is_null());
            Value::Object(shown.clone())
        })
        .collect()
}

fn token_files(side: &Side) -> Vec<(String, u32)> {
    let files = std::fs::read_dir(side.secrets()).unwrap();
    files
        .map(|file| file.unwrap())
        .map(|file| (file.file_name().into_string().unwrap(), file))
        .filter(|(name, _)| name.starts_with("peer-link-"))
        .map(|(name, file)| (name, file.metadata().unwrap().permissions().mode() & 0o777))
        .collect()
}

#[tokio::test]
async fn links_as_two_upstream_servers_do() {
    let mut a = Side::start("left").await;
    let mut b = Side::start("right").await;
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed = silent.local_addr().unwrap().port();
    drop(silent);
    let mut steps = Steps {
        expected: Expected::read("links.json"),
        names: vec![
            ("left-environment".to_owned(), "<left>"),
            ("right-environment".to_owned(), "<right>"),
            (format!("localhost:{}", b.port), "localhost:<right port>"),
            (b.port.to_string(), "<wire>"),
            (closed.to_string(), "<closed>"),
        ],
    };
    let right = json!({ "environmentId": "right-environment" });
    let capabilities = |side: &Side| side.descriptor["capabilities"].clone();
    // These two test servers announce nothing but links.
    for (step, side) in [
        ("what the left one says it can do", &a),
        ("what the right one says it can do", &b),
    ] {
        let expected = steps.expected.take(step)["answer"].clone();
        for (name, value) in expected.as_object().unwrap() {
            assert_eq!(&capabilities(side)[name], value, "{name}");
        }
    }

    let at = b.origin();
    let input =
        |code: &str, access: &str| json!({ "url": at, "access": access, "pairingCode": code });
    let check = &mut |step: &str, answer: Value| steps.check(step, &answer);
    let link = async |side: &Side, input: Value| side.call("peerLinks.link", input).await;
    check(
        "list, without links",
        a.call("peerLinks.list", json!({})).await,
    );
    check(
        "link with an unknown code",
        link(&a, input("ABCDEFGH2345", "full-access")).await,
    );
    check(
        "link with an app approval code",
        link(&a, input("FULL-ABCDEFGH2345", "full-access")).await,
    );
    let narrow = b.code(json!({ "scopes": ["orchestration:read"] })).await;
    check(
        "link with a code of too few scopes",
        link(&a, input(&narrow, "full-access")).await,
    );
    check(
        "the same code for less access",
        link(&a, input(&narrow, "read-only")).await,
    );
    check(
        "a code with less than full access hands out no client",
        a.call("peerLinks.pairClient", right.clone()).await,
    );

    let body = json!({ "access": "auto", "purpose": "peer-link", "label": "for left" });
    let answer = b.post("/api/auth/pairing-token", &body, true).await;
    check(
        "a code for a link",
        json!({ "status": answer.status, "body": answer.json() }),
    );
    let answer = b
        .post(
            "/api/auth/pairing-token",
            &json!({ "purpose": "peer-link" }),
            true,
        )
        .await;
    check(
        "a code for a link without an access",
        json!({ "status": answer.status, "body": answer.body }),
    );
    let auto = b.link_code("auto").await;
    check(
        "a link's code for another access",
        link(&a, input(&auto, "full-access")).await,
    );
    let sign_in = async |side: &Side, code: &str| {
        let body = json!({ "credential": code });
        json!(
            side.post("/api/auth/browser-session", &body, false)
                .await
                .status
        )
    };
    check(
        "a link's code signs in no browser",
        sign_in(&b, &auto).await,
    );
    let typed = format!(
        " {}-{}-{} ",
        &auto[..4],
        &auto[4..8],
        auto[8..].to_lowercase()
    );
    check(
        "a link's code, typed in groups",
        link(&a, input(&typed, "auto")).await,
    );
    check(
        "the same code once more",
        link(&a, input(&auto, "auto")).await,
    );

    let full = b.link_code("full-access").await;
    b.exchanges.lock().unwrap().clear();
    check(
        "link with full access",
        link(&a, input(&full, "full-access")).await,
    );
    steps.compare("what went over the wire", "exchanges", &exchanges(&b, true));
    let check = &mut |step: &str, answer: Value| steps.check(step, &answer);
    check("list", a.call("peerLinks.list", json!({})).await);
    check("names", a.call("peerLinks.names", json!({})).await);
    let clients = b.first_of("subscribeAuthAccess", json!({})).await;
    let clients: Value = clients["payload"]["clientSessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|session| session["client"]["deviceType"] == "bot")
        .map(|session| {
            json!({
                "label": session["client"]["label"],
                "deviceType": session["client"]["deviceType"],
                "subject": session["subject"],
                "scopes": session["scopes"],
                "permissions": session["permissions"],
                "method": session["method"],
                "connected": session["connected"],
                "current": session["current"],
            })
        })
        .collect();
    check("the link among the clients of the right one", clients);
    let files = token_files(&a);
    let shown = files.iter().map(|(name, mode)| {
        assert_eq!(name.len(), "peer-link-.bin".len() + 32);
        json!(["peer-link-<hex>.bin", format!("{mode:o}")])
    });
    check("the token's file", shown.collect());

    let paired = a.call("peerLinks.pairClient", right.clone()).await;
    check("a code for this client", paired.clone());
    check(
        "which signs it in",
        sign_in(&b, paired["credential"].as_str().unwrap()).await,
    );
    let wanted = json!({ "environmentId": "right-environment", "access": "auto" });
    let paired = a.call("peerLinks.pairLink", wanted).await;
    check("a code for a link of another environment", paired.clone());
    check(
        "which signs in no browser",
        sign_in(&b, paired["credential"].as_str().unwrap()).await,
    );
    let nobody = json!({ "environmentId": "nobody" });
    check(
        "a code for an environment that is not linked",
        a.call("peerLinks.pairClient", nobody).await,
    );

    let to =
        |url: &str| json!({ "url": url, "access": "full-access", "pairingCode": "ABCDEFGH2345" });
    check("no address", link(&a, to("right")).await);
    check("another protocol", link(&a, to("ftp://127.0.0.1/")).await);
    check(
        "plain http to another machine",
        link(&a, to("http://user:word@192.0.2.1:3773/path")).await,
    );
    check("this environment", link(&a, to(&a.origin())).await);
    check(
        "an address nobody listens at",
        link(&a, to(&format!("http://127.0.0.1:{closed}"))).await,
    );
    let mut picked = to(&at);
    picked["expectedEnvironmentId"] = json!("right-environment");
    picked["expectedLabel"] = json!("right");
    check(
        "the picked environment on this machine",
        link(&a, picked).await,
    );
    let elsewhere = to(&format!("http://localhost:{}", b.port));
    check(
        "a linked environment at another address",
        link(&a, elsewhere).await,
    );
    // `strangers.rs` has a server that is something else.
    steps.expected.take("something else");
    let check = &mut |step: &str, answer: Value| steps.check(step, &answer);

    a = a.again().await;
    check(
        "list after a restart",
        a.call("peerLinks.list", json!({})).await,
    );
    b.down().await;
    check(
        "list while the right one is down",
        a.call("peerLinks.list", json!({})).await,
    );
    check(
        "a code while it is down",
        a.call("peerLinks.pairClient", right.clone()).await,
    );
    b = b.again().await;
    check(
        "list when it is back",
        a.call("peerLinks.list", json!({})).await,
    );
    let paired = a.call("peerLinks.pairClient", right.clone()).await;
    check("a code when it is back", paired["type"].clone());

    b.exchanges.lock().unwrap().clear();
    check("unlink", a.call("peerLinks.unlink", right.clone()).await);
    steps.compare(
        "what ends the session there",
        "exchanges",
        &exchanges(&b, false),
    );
    let check = &mut |step: &str, answer: Value| steps.check(step, &answer);
    check(
        "list after unlinking",
        a.call("peerLinks.list", json!({})).await,
    );
    check(
        "unlink again",
        a.call("peerLinks.unlink", right.clone()).await,
    );
    assert!(token_files(&a).is_empty());
    check("files left", json!([]));

    a.link(&b).await;
    b.post("/api/auth/clients/revoke-others", &json!({}), true)
        .await;
    check(
        "a link the right one ended",
        a.call("peerLinks.pairClient", right).await,
    );
    check("is still listed", a.call("peerLinks.list", json!({})).await);
    assert!(
        steps.expected.left().is_empty(),
        "{:?}",
        steps.expected.left()
    );
}
