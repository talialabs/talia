//! `talia pair`: what it prints lets one device in.

use serde_json::json;

use crate::commands::talia;
use crate::server::{Home, Server};
use crate::sign_in::{http, start};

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
