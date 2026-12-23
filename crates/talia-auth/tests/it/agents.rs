//! Agents from outside: the code that approves one, its session, and what ends
//! it. The requests of the sign-in itself are `talia-peers`'.

use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use axum::http::request::Parts;
use serde_json::{Value, json};
use talia_auth::CodeRefused;
use talia_contracts::AuthMcpClientAccess as Access;

use crate::support::{Server, SignedIn, get_with, post};

const DAY: Duration = Duration::from_hours(24);

fn parts() -> Parts {
    Request::new(Body::empty()).into_parts().0
}

async fn approval_code(server: &Server, owner: &SignedIn, access: &str) -> String {
    let body = json!({ "access": access });
    let cookie = [("cookie", owner.cookie.as_str())];
    let answer = server
        .send(post("/api/auth/pairing-token", &body, &cookie))
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(answer.get("purpose"), None, "{answer}");
    answer["credential"].as_str().unwrap().to_owned()
}

async fn agent(server: &Server, access: Access) -> String {
    let revocations = server.links.revocations();
    let session = server
        .links
        .issue_agent(&parts(), "Claude Code", access, revocations)
        .await
        .unwrap();
    session.token
}

async fn mcp(server: &Server, token: &str) -> u16 {
    let bearer = format!("Bearer {token}");
    let request = get_with("/probe/mcp", &[("authorization", &bearer)]);
    server.send(request).await.status
}

#[tokio::test]
async fn an_approval_code_is_good_once_for_five_minutes_and_for_its_level() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let code = approval_code(&server, &owner, "auto").await;
    assert!(code.starts_with("AUTO-"), "{code}");
    let links = &server.links;
    // Not for another level, and never for a link.
    let other = links.spend_approval_code(&code, Access::ReadOnly).await;
    assert_eq!(other, Err(CodeRefused::Unknown));
    let link = links.spend_code(&code, Access::Auto).await;
    assert_eq!(link, Err(CodeRefused::ApprovalCode));
    assert_eq!(links.spend_approval_code(&code, Access::Auto).await, Ok(()));
    let again = links.spend_approval_code(&code, Access::Auto).await;
    assert_eq!(again, Err(CodeRefused::Unknown));

    let late = approval_code(&server, &owner, "auto").await;
    server.clock.advance(Duration::from_mins(6)).await;
    let late = links.spend_approval_code(&late, Access::Auto).await;
    assert_eq!(late, Err(CodeRefused::Unknown));
}

#[tokio::test]
async fn a_revoked_agent_is_shut_out() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let (first, second) = (
        agent(&server, Access::Auto).await,
        agent(&server, Access::ReadOnly).await,
    );
    assert_eq!(mcp(&server, &first).await, 200);

    // As the list of clients revokes one, by its session.
    let cookie = [("cookie", owner.cookie.as_str())];
    let bearer = format!("Bearer {first}");
    let seen = server
        .send(get_with("/probe/mcp", &[("authorization", &bearer)]))
        .await;
    let seen: Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(seen["label"], "Claude Code");
    let body = json!({ "sessionId": seen["sessionId"] });
    let answer = server
        .send(post("/api/auth/clients/revoke", &body, &cookie))
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let shut = [mcp(&server, &first).await, mcp(&server, &second).await];
    assert_eq!(shut, [401, 200]);

    // "Revoke all others" also ends a sign-in approved before it.
    let before = server.links.revocations();
    let others = post("/api/auth/clients/revoke-others", &json!({}), &cookie);
    assert_eq!(server.send(others).await.status, 200);
    assert_eq!(mcp(&server, &first).await, 401);
    assert_eq!(mcp(&server, &second).await, 401);
    let under_way = server
        .links
        .issue_agent(&parts(), "Claude Code", Access::Auto, before)
        .await;
    assert!(under_way.is_err());
}

#[tokio::test]
async fn an_agents_session_ends_after_thirty_days_though_it_is_used() {
    let server = Server::unscripted().await;
    let token = agent(&server, Access::Auto).await;
    server.clock.advance(29 * DAY).await;
    assert_eq!(mcp(&server, &token).await, 200);
    server.clock.advance(2 * DAY).await;
    assert_eq!(mcp(&server, &token).await, 401);
}
