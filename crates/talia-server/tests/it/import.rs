//! `talia import` as a person runs it, on the home of a T3 Code with an
//! Antigravity that has been used and signed in to.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use serde_json::json;
use talia_contracts_rpc::ServerGetUsageSummaryRpc;
use talia_prims::{Clock as _, DateTimeUtc, SystemClock};
use talia_store::rusqlite::Connection;
use talia_store::{Options, StateDir, Store};

use crate::client::Client;
use crate::server::{Home, Server, path};

/// `sha256` of "antigravity", the id of the first account.
const PROFILE: &str = "providers/antigravity/ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32/antigravity-acp";
const CONVERSATION: &str = "11111111-1111-4111-8111-111111111111";
const DELETED: &str = "22222222-2222-4222-8222-222222222222";
const OPEN: &str = "33333333-3333-4333-8333-333333333333";
const LOGIN: &str = "a-login-that-stays";

fn now() -> i64 {
    SystemClock::new().now_millis()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
    std::fs::write(path, text).expect("a file");
}

/// The state folder of the T3 Code.
async fn used_home(source: &Path) -> PathBuf {
    let state = source.join("userdata");
    let store = Store::open(Options::new(StateDir::new(&state))).await;
    store.expect("a database").close().await;
    let profile = state.join(PROFILE);
    write(&profile.join("antigravity-oauth-token"), LOGIN);
    let conversations = profile.join("conversations");
    std::fs::create_dir_all(&conversations).expect("a folder");
    Connection::open(conversations.join(format!("{CONVERSATION}.db")))
        .and_then(|database| database.execute_batch("CREATE TABLE said (words TEXT)"))
        .expect("a conversation");
    // What was used in a conversation that is gone is only here.
    let deleted = conversations.join(format!("{DELETED}.db"));
    let request = json!([
        now(),
        0,
        1,
        1200,
        0,
        0,
        34,
        0,
        "antigravity:11:a",
        0,
        4,
        2,
        []
    ]);
    let read = json!({"version": 3, "strings": ["gemini-3.1-pro", DELETED], "databases": {
        deleted.to_str().expect("a path"): {"f": "as it was", "m": [], "c": [request]},
    }});
    write(
        &state.join("usage-antigravity-cache-v1.json"),
        &read.to_string(),
    );
    // No price list is fetched.
    let prices = json!({"fetchedAtMs": now(), "document": {"gemini-3.1-pro": {
        "litellm_provider": "gemini", "input_cost_per_token": 1e-6, "output_cost_per_token": 5e-6,
    }}});
    write(&state.join("usage-model-rates.json"), &prices.to_string());
    let settings = json!({"defaultAutoPull": true, "providerInstances": {
        "antigravity": {"driver": "antigravity", "enabled": true, "usageAccess": "allowed"},
    }});
    write(&state.join("settings.json"), &settings.to_string());
    state
}

async fn import(home: &Home, source: &Path) -> Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_talia"))
        .env_clear()
        .env("PATH", path())
        .env("HOME", home.path().join("home"))
        .arg("import")
        .arg("--from")
        .arg(source)
        .arg("--to")
        .arg(home.base_dir())
        .stdin(Stdio::null())
        .output()
        .await
        .expect("the import runs")
}

/// Every file below `folder` with its hash. Not read here: a process that closes
/// a file gives up the locks its SQLite has on it.
async fn hashes(folder: &Path) -> String {
    let done = tokio::process::Command::new("find")
        .arg(folder)
        .args(["-type", "f", "-exec", "sha256sum", "{}", ";"])
        .output()
        .await
        .expect("the hashes");
    let mut lines: Vec<String> = { String::from_utf8_lossy(&done.stdout).lines() }
        .map(str::to_owned)
        .collect();
    assert!(!lines.is_empty(), "{}", folder.display());
    lines.sort();
    lines.join("\n")
}

/// Every file below `folder` with its bytes.
fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).expect("a folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.insert(path.clone(), std::fs::read(&path).expect("a file"));
        }
    }
    found
}

#[tokio::test]
async fn antigravity_comes_along_with_its_usage_and_without_its_login() {
    let home = Home::new();
    let source = home.path().join("source");
    let state = used_home(&source).await;
    // `agy` is at work in this one, and the words are only in its log.
    let conversations = state.join(PROFILE).join("conversations");
    let at_work = Connection::open(conversations.join(format!("{OPEN}.db"))).expect("a database");
    let words = "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE said (words TEXT); INSERT INTO said VALUES ('still open');";
    at_work.execute_batch(words).expect("a conversation");
    let before = hashes(&source).await;
    let done = import(&home, &source).await;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let progress = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(done.status.success(), "{progress}");
    assert_eq!(hashes(&source).await, before, "the source changed");
    drop(at_work);

    assert!(!said.contains(LOGIN) && !progress.contains(LOGIN), "{said}");
    for sentence in [
        "Antigravity: 2 conversations were copied",
        "Sign in again in Settings > Providers:\n    Antigravity\n",
        "\"Automatically pull\"",
    ] {
        assert!(said.contains(sentence), "{said}");
    }
    let copy = home.state_dir().join(PROFILE);
    assert!(
        { files(&home.base_dir()).values() }.all(|bytes| !bytes
            .windows(LOGIN.len())
            .any(|part| part == LOGIN.as_bytes())),
        "the login came along"
    );
    let conversation = format!("conversations/{CONVERSATION}.db");
    assert_eq!(
        std::fs::read(copy.join(&conversation)).expect("the copy"),
        std::fs::read(state.join(PROFILE).join(&conversation)).expect("the source"),
    );

    let open = Connection::open(copy.join(format!("conversations/{OPEN}.db")));
    let said = open.and_then(|open| {
        open.query_row("SELECT words FROM said", [], |row| row.get::<_, String>(0))
    });
    assert_eq!(said.expect("the words"), "still open");

    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    let day = |millis: i64| {
        let at = DateTimeUtc::from_millis(millis);
        at.expect("a time").format_iso_date()
    };
    let around = 24 * 60 * 60 * 1000;
    let input = json!({"sinceDay": day(now() - around), "untilDay": day(now() + around),
                       "timeZone": "UTC", "awaitRefresh": true});
    // The second one reads what the first one left.
    for _ in 0..2 {
        let summary = client
            .call::<ServerGetUsageSummaryRpc>(input.clone())
            .await
            .expect("the usage");
        let summary = serde_json::to_string(&summary).expect("JSON");
        assert!(
            summary.contains("gemini-3.1-pro") && summary.contains("1200"),
            "{summary}"
        );
    }
    drop(client);
    server.stop().await;
}
