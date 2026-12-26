//! Who may ask. Without the app's session nothing is shown or sent.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use serde_json::{Value, json};
use talia_app::{ClientSession, Need, RpcError, Want};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_kernel::ReportModel;
use talia_model::ModelSelection;
use talia_report_sender::Reports;
use talia_store::{Error, Options, StateDir, Store};

use crate::support::Server;

/// The session is the one the header names, with the scopes it has there.
struct Sessions;

#[async_trait]
impl SessionCheck for Sessions {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        let id = parts.headers.get(header::AUTHORIZATION);
        let id = id.and_then(|it| it.to_str().ok());
        let id = id.ok_or_else(|| StatusCode::UNAUTHORIZED.into_response())?;
        Ok(ClientSession {
            session_id: id.to_owned(),
            ..ClientSession::default()
        })
    }

    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: Scope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.session_id == "reader" && scope != Scope::OrchestrationRead {
            return Err(StatusCode::FORBIDDEN.into_response());
        }
        Ok(session)
    }

    async fn authenticate_upgrade(
        &self,
        _: &Parts,
        _: TicketUse,
    ) -> Result<ClientSession, Response> {
        Err(StatusCode::UNAUTHORIZED.into_response())
    }

    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn connected(&self, _: &ClientSession) -> Connection {
        unreachable!("no socket is opened")
    }
}

/// Says what it was asked, or no.
struct Model;

#[async_trait]
impl ReportModel for Model {
    async fn write(&self, selection: ModelSelection, prompt: String) -> Result<Value, String> {
        match selection.model.as_str() {
            "none" => Err("It has no room.".to_owned()),
            model => Ok(json!({ "title": prompt, "happened": model })),
        }
    }
}

async fn reports(server: &Server) -> Reports {
    let state = StateDir::new(server.directory.path());
    let store = Store::open(Options::new(state)).await.unwrap();
    let written = store.write(|tx| -> Result<(), Error> {
        for (id, subject, method, device) in [
            ("app", "one-time-token", "bearer-access-token", "desktop"),
            ("bound", "one-time-token", "dpop-access-token", "desktop"),
            ("reader", "one-time-token", "bearer-access-token", "desktop"),
            ("command", "cli", "bearer-access-token", "bot"),
            ("agent", "mcp-client", "bearer-access-token", "bot"),
            (
                "other-agent",
                "mcp-client",
                "bearer-access-token",
                "desktop",
            ),
            (
                "browser",
                "one-time-token",
                "browser-session-cookie",
                "desktop",
            ),
            ("phone", "one-time-token", "bearer-access-token", "mobile"),
            (
                "unnamed",
                "one-time-token",
                "bearer-access-token",
                "unknown",
            ),
        ] {
            tx.execute(
                "INSERT INTO auth_sessions (session_id, subject, scopes, method, \
                 client_device_type, issued_at, expires_at) \
                 VALUES (?1, ?2, '[]', ?3, ?4, 'x', 'x')",
                (id, subject, method, device),
            )?;
        }
        Ok(())
    });
    written.await.unwrap();
    Reports {
        sender: Arc::clone(&server.sender),
        auth: Need::ready(Arc::new(Sessions)),
        store: Need::ready(Arc::new(store)),
        model: Want::ready(Arc::new(Model)),
    }
}

fn request(session: Option<&str>, kind: &str, body: &Value) -> Request {
    let mut request = Request::post("/").header(header::CONTENT_TYPE, kind);
    if let Some(session) = session {
        request = request.header(header::AUTHORIZATION, session);
    }
    request.body(Body::from(body.to_string())).unwrap()
}

async fn read(response: Response) -> Value {
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    serde_json::from_slice(&body.unwrap()).unwrap()
}

const JSON: &str = "application/json";

#[tokio::test]
async fn only_the_app_sees_and_sends() {
    let server = Server::new();
    server.keep("one", "The program ended at once.");
    let reports = reports(&server).await;
    let shown = server.shown("one").await;
    let shown = json!({ "id": shown.id, "title": shown.title, "body": shown.body });
    for (session, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("command"), StatusCode::FORBIDDEN),
        (Some("agent"), StatusCode::FORBIDDEN),
        (Some("other-agent"), StatusCode::FORBIDDEN),
        (Some("browser"), StatusCode::FORBIDDEN),
        (Some("phone"), StatusCode::FORBIDDEN),
        (Some("unnamed"), StatusCode::FORBIDDEN),
        (Some("nobody"), StatusCode::FORBIDDEN),
    ] {
        let listed = reports.list(request(session, JSON, &json!({}))).await;
        assert_eq!(listed.status(), status, "{session:?}");
        let sent = reports.send(request(session, JSON, &shown)).await;
        assert_eq!(sent.status(), status, "{session:?}");
        let looked = reports.look(request(session, JSON, &json!({}))).await;
        assert_eq!(looked.status(), status, "{session:?}");
        let checked = reports.check(request(session, JSON, &shown)).await;
        assert_eq!(checked.status(), status, "{session:?}");
        let filed = reports.send_box(request(session, JSON, &shown)).await;
        assert_eq!(filed.status(), status, "{session:?}");
        let written = reports.write(request(session, JSON, &asked("m"))).await;
        assert_eq!(written.status(), status, "{session:?}");
    }
    let written = reports
        .write(request(Some("reader"), JSON, &asked("m")))
        .await;
    assert_eq!(written.status(), StatusCode::FORBIDDEN);
    let filed = reports
        .send_box(request(Some("reader"), JSON, &shown))
        .await;
    assert_eq!(filed.status(), StatusCode::FORBIDDEN);
    let sent = reports.send(request(Some("reader"), JSON, &shown)).await;
    assert_eq!(sent.status(), StatusCode::FORBIDDEN);
    assert_eq!(server.count(), 0);

    for session in ["app", "bound", "reader"] {
        let listed = reports.list(request(Some(session), JSON, &json!({}))).await;
        assert_eq!(read(listed).await["reports"][0]["id"], "one");
    }
    let sent = reports.send(request(Some("app"), JSON, &shown)).await;
    assert_eq!(read(sent).await["sent"], true);
    assert_eq!(server.count(), 1);
}

fn asked(model: &str) -> Value {
    json!({ "selection": { "instanceId": "codex", "model": model }, "prompt": "Write." })
}

#[tokio::test]
async fn a_model_writes_and_files_nothing() {
    let server = Server::new();
    let reports = reports(&server).await;
    let written = reports.write(request(Some("app"), JSON, &asked("m"))).await;
    let answer = json!({ "answer": { "title": "Write.", "happened": "m" } });
    assert_eq!(read(written).await, answer);
    let refused = reports.write(request(Some("app"), JSON, &asked("none")));
    assert_eq!(
        read(refused.await).await,
        json!({ "why": "It has no room." })
    );
    let half = reports.write(request(Some("app"), JSON, &json!({ "prompt": "x" })));
    assert_eq!(half.await.status(), StatusCode::BAD_REQUEST);
    let foreign = reports.write(request(Some("app"), "text/plain", &asked("m")));
    assert_eq!(foreign.await.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(server.count(), 0);
}

#[tokio::test]
async fn a_form_of_another_site_or_half_a_text_is_refused() {
    let server = Server::new();
    server.keep("one", "The program ended at once.");
    let reports = reports(&server).await;
    let shown = server.shown("one").await;
    let whole = json!({ "id": shown.id, "title": shown.title, "body": shown.body });
    for (kind, body, status) in [
        ("text/plain", &whole, StatusCode::UNSUPPORTED_MEDIA_TYPE),
        (JSON, &json!({ "id": "one" }), StatusCode::BAD_REQUEST),
        (
            JSON,
            &json!("x".repeat(70_000)),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let sent = reports.send(request(Some("app"), kind, body)).await;
        assert_eq!(sent.status(), status);
        let filed = reports.send_box(request(Some("app"), kind, body)).await;
        assert_eq!(filed.status(), status);
    }
    assert_eq!(server.count(), 0);
}
