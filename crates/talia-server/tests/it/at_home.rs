//! The port at home for the devices of the account, on a server that runs: it follows the switch, and is
//! there only where nobody said who reaches the server. What may come over it is checked beside the
//! listener (`src/home.rs`): the machine of a test may be in no such network.
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::connect_hooks::opens;
use crate::connect_request::Service;
use crate::server::{PATIENCE, Server};
use crate::sign_in::http_with;
use crate::tunnel::{Bench, exchange};

const TURNED_ON: &str = "devices at home is turned on";
const TURNED_OFF: &str = "devices at home is turned off";
/// Said once it is asked which networks this machine is in.
const LOOKED: &str = "looked for a cloud machine's metadata service";

async fn says(server: &Server, words: &str) {
    let mut log = server.log.clone();
    let said = log.wait(|line| line.contains(words).then_some(()));
    let said = tokio::time::timeout(PATIENCE, said).await;
    assert_eq!(said, Ok(Some(())), "{words}: {}", server.log.text());
}

/// How the machine stands, after this change if there is one.
async fn state(server: &Server, session: &str, on: Option<bool>) -> Value {
    let header = format!("Authorization: Bearer {session}\r\n");
    let line = match on {
        Some(_) => "POST /api/connect/preferences",
        None => "GET /api/connect/link-state",
    };
    let body = on.map(|on| json!({ "accountDevicesAtHome": on }));
    let answer = http_with(server, line, &header, body.as_ref()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["linked"], true, "{}", answer.body);
    answer.body
}

#[tokio::test]
async fn it_follows_the_switch_and_is_not_there_where_somebody_said_who_gets_in() {
    let bench = Bench::new().await;
    let service = Service::open(&bench.home.state_dir().join("environment-id")).await;
    let variables = service.variables();
    let variables = variables
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    let ask = ["connect", "--for", "theo@example.com"];
    let (well, said) = bench.talia(&ask, &variables).await;
    assert!(well, "{said}");
    *service.status.lock().unwrap() = "approved";
    let (server, _) = bench.start().await;
    opens(&bench, &server).await;
    let issue = ["auth", "session", "issue", "--token-only"];
    let (well, session) = bench.talia(&issue, &[]).await;
    assert!(well, "{session}");
    let session = session.trim();

    // The server has been up for a while.
    let off = state(&server, session, None).await;
    assert_eq!(off["accountDevicesAtHome"], false, "{off}");
    assert_eq!(off["homeAddresses"], json!([]));
    assert!(
        !server.log.text().contains(TURNED_ON),
        "{}",
        server.log.text()
    );
    let on = state(&server, session, Some(true)).await;
    assert_eq!(on["accountDevicesAtHome"], true, "{on}");
    says(&server, TURNED_ON).await;
    says(&server, LOOKED).await;
    // Nobody gets in there without a session of the account.
    let open = state(&server, session, None).await["homeAddresses"].take();
    let addresses = open.as_array().unwrap().iter();
    let addresses = addresses.map(|one| one.as_str().unwrap().strip_prefix("http://").unwrap());
    let addresses: Vec<&str> = addresses.collect();
    for address in &addresses {
        let ask = format!(
            "GET /api/connect/link-state HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\
             Authorization: Bearer {session}\r\n\r\n"
        );
        assert_eq!(exchange(address, &ask).await.status, 403, "{address}");
    }
    let off = state(&server, session, Some(false)).await;
    assert_eq!(off["accountDevicesAtHome"], false, "{off}");
    says(&server, TURNED_OFF).await;
    if !addresses.is_empty() {
        says(&server, "devices at home is shut").await;
    }
    for address in &addresses {
        assert!(TcpStream::connect(address).await.is_err(), "{address}");
    }

    // It is on again, which a server that is started otherwise makes nothing of.
    state(&server, session, Some(true)).await;
    server.stop().await;
    let more: [&[&str]; 3] = [&[], &["--host=127.0.0.1"], &["--lan"]];
    for more in more {
        let (server, _) = bench.start_with(more).await;
        let is_there = more.is_empty();
        let now = state(&server, session, None).await;
        let wanted = is_there.then_some(&Value::Bool(true));
        assert_eq!(now.get("accountDevicesAtHome"), wanted, "{more:?}: {now}");
        if is_there {
            says(&server, TURNED_ON).await;
        } else {
            let log = server.log.text();
            assert!(!log.contains(TURNED_ON), "{more:?}: {log}");
        }
        server.stop().await;
    }
    #[cfg(target_os = "linux")]
    {
        let (server, _) = bench.start_by_app().await;
        let now = state(&server, session, None).await;
        assert_eq!(now.get("accountDevicesAtHome"), None, "{now}");
        assert!(!server.log.text().contains(TURNED_ON));
        server.stop().await;
    }
}
