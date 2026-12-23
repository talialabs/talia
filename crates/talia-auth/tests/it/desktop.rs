//! `--mode desktop` and `--dev-url`: the desktop app's credential, its
//! readiness proof, and the pages whose cookie counts.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{Desktop, DevWeb, Feature, Registry};

use crate::support::{Server, get_with, post};

pub(crate) struct Given {
    desktop: Option<Desktop>,
    dev: Option<DevWeb>,
}

impl Feature for Given {
    fn name(&self) -> &'static str {
        "given"
    }
    fn register(&self, app: &mut Registry) {
        if let Some(desktop) = &self.desktop {
            app.provides(Arc::new(desktop.clone()));
        }
        if let Some(dev) = &self.dev {
            app.provides(Arc::new(dev.clone()));
        }
    }
}

pub(crate) fn app() -> Given {
    Given {
        desktop: Some(Desktop {
            token: Some("what-the-app-made-up".to_owned()),
            secret: None,
            readiness_secret: Some("a readiness secret".to_owned()),
        }),
        dev: None,
    }
}

async fn exchange(server: &Server, credential: &str) -> (u16, Value) {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair(
            "grant_type",
            "urn:ietf:params:oauth:grant-type:token-exchange",
        )
        .append_pair("subject_token", credential)
        .append_pair(
            "subject_token_type",
            "urn:t3:params:oauth:token-type:environment-bootstrap",
        )
        .append_pair(
            "requested_token_type",
            "urn:ietf:params:oauth:token-type:access_token",
        )
        .finish();
    let request = axum::http::Request::post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form.into())
        .unwrap();
    let answer = server.send(request).await;
    (
        answer.status,
        serde_json::from_str(&answer.body).unwrap_or_default(),
    )
}

#[tokio::test]
async fn the_app_signs_in_again_and_again() {
    let server = Server::start_with(None, &app()).await;
    let me = server.who_is(&[]).await;
    assert_eq!(me["auth"]["policy"], "desktop-managed-local");
    assert_eq!(me["auth"]["bootstrapMethods"], json!(["desktop-bootstrap"]));
    assert_eq!(me["auth"]["sessionCookieName"], "t3_session_3773");

    // Its window, and again after a reload.
    for _ in 0..2 {
        let body = json!({ "credential": "what-the-app-made-up" });
        let answer = server
            .send(post("/api/auth/browser-session", &body, &[]))
            .await;
        assert_eq!(answer.status, 200, "{}", answer.body);
    }
    // A later token exchange ends the one before.
    let (status, first) = exchange(&server, "what-the-app-made-up").await;
    assert_eq!(status, 200, "{first}");
    let first = format!("Bearer {}", first["access_token"].as_str().unwrap());
    let signed_in = server.who_is(&[("authorization", &first)]).await;
    assert_eq!(signed_in["authenticated"], true);
    let (status, second) = exchange(&server, "what-the-app-made-up").await;
    assert_eq!(status, 200, "{second}");
    server.settled().await;
    let ended = server.who_is(&[("authorization", &first)]).await;
    assert_eq!(ended["authenticated"], false);
    let second = format!("Bearer {}", second["access_token"].as_str().unwrap());
    let kept = server.who_is(&[("authorization", &second)]).await;
    assert_eq!(kept["authenticated"], true);

    for wrong in ["", "what-the-app-made-u", "WHAT-THE-APP-MADE-UP"] {
        let (status, _) = exchange(&server, wrong).await;
        assert_ne!(status, 200, "{wrong:?}");
    }
}

#[tokio::test]
async fn a_server_of_no_app_takes_no_such_credential() {
    let server = Server::unscripted().await;
    let (status, _) = exchange(&server, "what-the-app-made-up").await;
    assert_ne!(status, 200);
    let answer = server
        .send(get_with(
            "/.well-known/t3/desktop-readiness?challenge=x",
            &[],
        ))
        .await;
    assert_eq!(answer.status, 404);
}

#[tokio::test]
async fn only_a_server_with_a_secret_for_it_proves_that_it_is_ready() {
    let server = Server::start_with(None, &app()).await;
    let ask = |target: &'static str| server.send(get_with(target, &[]));
    let answer = ask("/.well-known/t3/desktop-readiness?challenge=0f&challenge=no").await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body.len(), 64, "{}", answer.body);
    for target in [
        "/.well-known/t3/desktop-readiness",
        "/.well-known/t3/desktop-readiness?challenge=",
    ] {
        assert_eq!(ask(target).await.status, 404, "{target}");
    }
}

#[tokio::test]
async fn the_development_server_may_send_the_cookie() {
    let given = Given {
        desktop: None,
        dev: Some(DevWeb {
            url: Some("http://localhost:5733/".to_owned()),
            origin: Some("http://localhost:5733".to_owned()),
            allowed_origins: vec!["http://allowed.example".to_owned()],
        }),
    };
    let server = Server::start_with(None, &given).await;
    let me = server.sign_in().await;
    for (origin, known) in [
        ("http://localhost:5733", true),
        ("http://allowed.example", true),
        ("http://localhost:5734", false),
    ] {
        let headers = [("cookie", me.cookie.as_str()), ("origin", origin)];
        let said = server.who_is(&headers).await;
        assert_eq!(said["authenticated"], known, "{origin}");
    }
}
