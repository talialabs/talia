//! `talia pair` and `talia auth …`: what they print lets somebody in, and what
//! they revoke no longer does.

use serde_json::{Value, json};

use crate::commands::talia;
use crate::server::{Home, Server};
use crate::sign_in::{http, http_with, start};

/// The text after `start` on the line that begins with it.
fn after<'a>(text: &'a str, start: &str) -> &'a str {
    text.lines()
        .find_map(|line| line.strip_prefix(start))
        .unwrap_or_else(|| panic!("no {start:?} in {text}"))
}

async fn pair_browser(server: &Server, code: &str) -> u16 {
    let credential = json!({ "credential": code });
    let answer = http(
        server,
        "POST /api/auth/browser-session",
        None,
        Some(&credential),
    )
    .await;
    answer.status
}

async fn signed_in(server: &Server, token: &str) -> bool {
    let header = format!("Authorization: Bearer {token}\r\n");
    let session = http_with(server, "GET /api/auth/session", &header, None).await;
    session.body["authenticated"] == true
}

async fn json_of(home: &Home, args: &[&str]) -> Value {
    let ran = talia(home, args).await;
    assert_eq!(ran.code, 0, "{args:?}: {}", ran.stderr);
    talia_json::parse(&ran.stdout).unwrap_or_else(|error| panic!("{error}: {}", ran.stdout))
}

#[tokio::test]
async fn pair_prints_a_code_that_lets_one_device_in() {
    let home = Home::new();
    let none = talia(&home, &["pair"]).await;
    assert_eq!(none.code, 1);
    assert!(
        none.stderr.contains("No running talia server found."),
        "{}",
        none.stderr
    );

    let (server, _) = start(&home, "0").await;
    let paired = talia(&home, &["pair"]).await;
    assert_eq!(paired.code, 0, "{}", paired.stderr);
    let url = after(&paired.stdout, "Pairing URL: ");
    let code = after(&paired.stdout, "Token: ");
    assert_eq!(url, format!("{}/pair#token={code}", server.origin));
    assert!(paired.stdout.contains("\nApp link: t3code://pair?pairingUrl=http%3A"));
    assert!(paired.stdout.contains('█'), "no QR code: {}", paired.stdout);
    assert!(paired.stdout.contains("only reachable from this machine"));
    assert_eq!(pair_browser(&server, code).await, 200);
    assert_eq!(pair_browser(&server, code).await, 401, "it works once");
    let log = server.log.clone();
    server.stop().await;
    assert!(!log.text().contains(code), "the code is in the log");
}

#[tokio::test]
async fn pairing_codes_and_sessions_are_listed_and_revoked() {
    let home = Home::new();
    let (server, _) = start(&home, "0").await;

    let made = json_of(
        &home,
        &["auth", "pairing", "create", "--label", "a phone", "--json"],
    )
    .await;
    let (id, code) = (made["id"].as_str().unwrap(), made["credential"].as_str().unwrap());
    let listed = json_of(&home, &["auth", "pairing", "list", "--json"]).await;
    let listed = talia_json::stringify(&listed);
    assert!(listed.contains(id) && !listed.contains(code), "{listed}");
    let revoked = talia(&home, &["auth", "pairing", "revoke", id]).await;
    assert_eq!(revoked.stdout, format!("Revoked pairing credential {id}.\n"));
    let again = talia(&home, &["auth", "pairing", "revoke", id]).await;
    assert_eq!(
        again.stdout,
        format!("No active pairing credential found for {id}.\n")
    );
    assert_eq!(pair_browser(&server, code).await, 401, "it was revoked");

    let issued = json_of(&home, &["auth", "session", "issue", "--json"]).await;
    let id = issued["sessionId"].as_str().unwrap();
    let token = issued["token"].as_str().unwrap();
    assert!(signed_in(&server, token).await);
    let listed = json_of(&home, &["auth", "session", "list", "--json"]).await;
    let listed = talia_json::stringify(&listed);
    assert!(listed.contains(id) && !listed.contains(token), "{listed}");
    let revoked = talia(&home, &["auth", "session", "revoke", id]).await;
    assert_eq!(revoked.stdout, format!("Revoked session {id}.\n"), "{}", revoked.stderr);
    assert!(!signed_in(&server, token).await, "it was revoked");

    let log = server.log.clone();
    server.stop().await;
    assert!(!log.text().contains(token), "the token is in the log");

    // Without a server too.
    let token = talia(&home, &["auth", "session", "issue", "--token-only"]).await;
    let token = token.stdout.trim_end().to_owned();
    let listed = json_of(&home, &["auth", "session", "list", "--json"]).await;
    let id = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["subject"] == "cli-issued-session")
        .and_then(|session| session["sessionId"].as_str())
        .unwrap()
        .to_owned();
    let revoked = talia(&home, &["auth", "session", "revoke", &id]).await;
    assert_eq!(revoked.stdout, format!("Revoked session {id}.\n"), "{}", revoked.stderr);
    let (server, _) = start(&home, "0").await;
    assert!(!signed_in(&server, &token).await, "it was revoked");
    server.stop().await;
}
