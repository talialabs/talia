//! `talia pair` and `talia auth …`: what they print lets somebody in, and what
//! they revoke no longer does.

use serde_json::{Value, json};

use crate::commands::{count, talia};
use crate::server::{Home, Server};
use crate::sign_in::{http, http_with, set_cookie, start};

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

/// What the session that `code` makes may do.
async fn scopes_of(server: &Server, code: &str) -> Value {
    let credential = json!({ "credential": code });
    let line = "POST /api/auth/browser-session";
    let paired = http(server, line, None, Some(&credential)).await;
    assert_eq!(paired.status, 200, "{}", paired.head);
    let cookie = set_cookie(&paired);
    let session = http(server, "GET /api/auth/session", Some(&cookie), None).await;
    // `scopes` has only the names that older clients know.
    session.body["permissions"].clone()
}

#[tokio::test]
async fn a_link_gives_the_scopes_it_was_made_for() {
    let home = Home::new();
    let (server, _) = start(&home, "0").await;

    // Blank, as a label, is none.
    let paired = talia(&home, &["pair", "--label", " "]).await;
    assert_eq!(paired.code, 0, "{}", paired.stderr);
    let links = "SELECT count(*) FROM auth_pairing_links";
    let named = format!("{links} WHERE label = 'talia pair'");
    assert_eq!(count(&home, &named), 1);
    let given = scopes_of(&server, after(&paired.stdout, "Token: ")).await;
    let standard = talia_auth::standard_client_scopes();
    assert_eq!(given, serde_json::to_value(standard).expect("scopes"));

    let asked = ["pair", "--scope", "orchestration:read"];
    let paired = talia(&home, &asked).await;
    assert_eq!(paired.code, 0, "{}", paired.stderr);
    let given = scopes_of(&server, after(&paired.stdout, "Token: ")).await;
    assert_eq!(given, json!(["orchestration:read"]));

    let made = count(&home, links);
    let refused = talia(&home, &["pair", "--scope", "review:write"]).await;
    assert_eq!((refused.code, refused.stdout.as_str()), (1, ""));
    assert_eq!(count(&home, links), made, "a link was made");

    // A record with no port is no server to send a device to.
    let record = home.state_dir().join("server-runtime.json");
    let text = std::fs::read_to_string(&record).expect("the record");
    let mut state: Value = serde_json::from_str(&text).expect("JSON");
    state.as_object_mut().expect("an object").remove("port");
    std::fs::write(&record, state.to_string()).expect("written");
    let refused = talia(&home, &["pair"]).await;
    assert_eq!(refused.code, 1, "{}", refused.stdout);
    assert!(refused.stderr.contains("No running talia server found."));
    assert_eq!(count(&home, links), made, "a link was made");
    server.stop().await;
}

async fn signed_in(server: &Server, token: &str) -> bool {
    let header = format!("Authorization: Bearer {token}\r\n");
    let session = http_with(server, "GET /api/auth/session", &header, None).await;
    session.body["authenticated"] == true
}

/// What `talia <args>`, which has to print JSON, says.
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
    assert!(
        paired
            .stdout
            .contains("\nApp link: t3code://pair?pairingUrl=http%3A")
    );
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
    let (id, code) = (
        made["id"].as_str().unwrap(),
        made["credential"].as_str().unwrap(),
    );
    let listed = json_of(&home, &["auth", "pairing", "list", "--json"]).await;
    let listed = talia_json::stringify(&listed);
    assert!(listed.contains(id) && !listed.contains(code), "{listed}");
    // Each message ends with a newline of its own, as upstream's does.
    let revoked = talia(&home, &["auth", "pairing", "revoke", id]).await;
    assert_eq!(
        revoked.stdout,
        format!("Revoked pairing credential {id}.\n\n")
    );
    let again = talia(&home, &["auth", "pairing", "revoke", id]).await;
    assert_eq!(
        again.stdout,
        format!("No active pairing credential found for {id}.\n\n")
    );
    assert_eq!(pair_browser(&server, code).await, 401, "it was revoked");

    let blank = ["auth", "session", "issue", "--json", "--subject", " "];
    let issued = json_of(&home, &blank).await;
    assert_eq!(issued["subject"], "cli-issued-session");
    let id = issued["sessionId"].as_str().unwrap();
    let token = issued["token"].as_str().unwrap();
    assert!(signed_in(&server, token).await);
    let listed = json_of(&home, &["auth", "session", "list", "--json"]).await;
    let listed = talia_json::stringify(&listed);
    assert!(listed.contains(id) && !listed.contains(token), "{listed}");
    let revoked = talia(&home, &["auth", "session", "revoke", id]).await;
    assert_eq!(
        revoked.stdout,
        format!("Revoked session {id}.\n\n"),
        "{}",
        revoked.stderr
    );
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
    assert_eq!(
        revoked.stdout,
        format!("Revoked session {id}.\n\n"),
        "{}",
        revoked.stderr
    );
    let (server, _) = start(&home, "0").await;
    assert!(!signed_in(&server, &token).await, "it was revoked");
    server.stop().await;
}
