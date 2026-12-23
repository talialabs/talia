//! `talia pair` and `talia auth …`: what they print lets somebody in, and what
//! they revoke no longer does.

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use crate::commands::{count, talia};
use crate::server::{Home, Server};
use crate::sign_in::{http, http_with, pair, start};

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
    let cookie = pair(server, code).await;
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

    let asked = [
        "pair",
        "--scope",
        "orchestration:read",
        "--scope",
        "terminal:read",
    ];
    let paired = talia(&home, &asked).await;
    assert_eq!(paired.code, 0, "{}", paired.stderr);
    let given = scopes_of(&server, after(&paired.stdout, "Token: ")).await;
    assert_eq!(given, json!(["orchestration:read", "terminal:read"]));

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
    // It may have been used, and then the device is still signed in.
    assert!(again.stderr.contains("talia auth session list"));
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

/// Seconds between the two times of the row that `which` picks.
fn lasts(home: &Home, table: &str, made: &str, which: &str) -> i64 {
    let query = format!(
        "SELECT CAST(round((julianday(expires_at) - julianday({made})) * 86400) AS INTEGER) \
         FROM {table} WHERE {which}"
    );
    count(home, &query)
}

#[tokio::test]
async fn a_link_and_a_session_end_when_asked() {
    let home = Home::new();
    let (server, _) = start(&home, "0").await;

    let paired = talia(&home, &["pair", "--ttl", "0s"]).await;
    assert_eq!(paired.code, 0, "{}", paired.stderr);
    let code = after(&paired.stdout, "Token: ");
    assert_eq!(pair_browser(&server, code).await, 401, "it has ended");
    let paired = talia(&home, &["pair", "--ttl", "1h"]).await;
    let ends = after(&paired.stdout, "Expires: ");
    let link = format!("expires_at = '{ends}'");
    assert_eq!(
        lasts(&home, "auth_pairing_links", "created_at", &link),
        3600
    );

    let issue = ["auth", "session", "issue", "--ttl", "0s", "--token-only"];
    let ended = talia(&home, &issue).await;
    assert_eq!(ended.code, 0, "{}", ended.stderr);
    assert!(!signed_in(&server, ended.stdout.trim_end()).await);
    let issue = ["auth", "session", "issue", "--ttl", "2h", "--json"];
    let issued = json_of(&home, &issue).await;
    assert!(signed_in(&server, issued["token"].as_str().unwrap()).await);
    let (id, ends) = (issued["sessionId"].as_str(), issued["expiresAt"].as_str());
    let session = format!(
        "session_id = '{}' AND expires_at = '{}'",
        id.unwrap(),
        ends.unwrap()
    );
    assert_eq!(lasts(&home, "auth_sessions", "issued_at", &session), 7200);

    // A token that could not be written out is not success.
    #[cfg(target_os = "linux")]
    {
        use crate::commands::command;

        let base = home.base_dir().display().to_string();
        let args = ["auth", "session", "issue", "--base-dir", &base];
        let full = std::fs::File::options().write(true).open("/dev/full");
        let mut command = command(&home, &home.project(), &args);
        command.stdout(full.expect("a full disk"));
        // Not `output`, which would put a pipe in the full disk's place.
        let lost = command.spawn().expect("talia runs").wait_with_output();
        let lost = lost.await.expect("an output");
        let said = String::from_utf8_lossy(&lost.stderr);
        assert_eq!(lost.status.code(), Some(1), "{said}");
        assert!(said.contains("talia auth session revoke "), "{said}");
    }
    server.stop().await;
}

/// A server of the orchestration protocol before this one: it answers once.
async fn old_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("a caller");
        let mut request = [0; 1024];
        assert!(socket.read(&mut request).await.expect("a request") > 0);
        let body = r#"{"environmentId":"old","label":"old","serverVersion":"0.0.1",
            "orchestrationProtocolVersion":1}"#;
        let answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(answer.as_bytes()).await.expect("it reads");
    });
    origin
}

#[tokio::test]
async fn pair_and_revoke_refuse_what_they_cannot_serve() {
    // A data folder that is not there is not made.
    let home = Home::new();
    let none = talia(&home, &["pair"]).await;
    assert_eq!(none.code, 1);
    let revoked = talia(&home, &["auth", "session", "revoke", "one"]).await;
    assert_eq!((revoked.code, revoked.stdout.as_str()), (1, ""));
    assert!(
        revoked.stderr.contains("there is no signing key"),
        "{}",
        revoked.stderr
    );
    assert!(!home.base_dir().exists(), "a folder was made");

    let (server, _) = start(&home, "0").await;
    let record = home.state_dir().join("server-runtime.json");
    let written = std::fs::read_to_string(&record).expect("the record");
    let links = "SELECT count(*) FROM auth_pairing_links";
    let made = count(&home, links);
    let refused = async |why: &str| {
        let refused = talia(&home, &["pair"]).await;
        assert_eq!(refused.code, 1, "{}", refused.stdout);
        assert!(refused.stderr.contains(why), "{why}: {}", refused.stderr);
        assert_eq!(count(&home, links), made, "a link was made");
    };

    let other = written.replace(&server.origin, &old_server().await);
    std::fs::write(&record, other).expect("written");
    refused("speaks orchestration protocol 1").await;
    std::fs::write(&record, &written).expect("written");

    // As a database of the talia before the last migration would be.
    let database = talia_store::rusqlite::Connection::open(home.state_dir().join("statev2.sqlite"))
        .expect("the database");
    let latest = "DELETE FROM effect_sql_migrations WHERE migration_id = \
                  (SELECT max(migration_id) FROM effect_sql_migrations)";
    assert_eq!(database.execute(latest, []).expect("a row goes"), 1);
    drop(database);
    refused("is at migration").await;

    // A server that was killed leaves its record, and its pid may be anybody's.
    server.kill().await;
    let mut state: Value = serde_json::from_str(&written).expect("JSON");
    state["pid"] = json!(std::process::id());
    std::fs::write(&record, state.to_string()).expect("written");
    refused("No running talia server found.").await;
}
