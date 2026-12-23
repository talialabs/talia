//! `talia import` as a person runs it, on the home of a T3 Code with an
//! Antigravity that has been used and signed in to.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use serde_json::json;
use talia_contracts_rpc::{
    OrchestrationDispatchCommandRpc, OrchestrationSubscribeShellRpc, ServerGetUsageSummaryRpc,
};
use talia_prims::{Clock as _, DateTimeUtc, SystemClock};
use talia_store::rusqlite::Connection;
use talia_store::{Options, OwnerLock, StateDir, Store};

use crate::busy;
use crate::client::Client;
use crate::first_turn::use_fake_claude;
use crate::server::{Home, PATIENCE, Server, command, path};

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

fn import_command(home: &Home, source: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_talia"));
    command
        .env_clear()
        .env("PATH", path())
        .env("HOME", home.path().join("home"))
        .env(talia_agent_scope::SWITCH, "")
        .arg("import")
        .arg("--from")
        .arg(source)
        .arg("--to")
        .arg(home.base_dir())
        .stdin(Stdio::null());
    command
}

async fn import(home: &Home, source: &Path) -> Output {
    let ran = import_command(home, source).output().await;
    ran.expect("the import runs")
}

/// Every file below `folder` with its checksum. Not read here: a process that closes
/// a file gives up the locks its SQLite has on it.
async fn checksums(folder: &Path) -> String {
    let done = tokio::process::Command::new("find")
        .arg(folder)
        .args(["-type", "f", "-exec", "cksum", "{}", ";"])
        .output()
        .await
        .expect("the checksums");
    let told = String::from_utf8_lossy(&done.stdout);
    let mut lines: Vec<&str> = told.lines().collect();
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
    let before = checksums(&source).await;
    let done = import(&home, &source).await;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let progress = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(done.status.success(), "{progress}");
    assert_eq!(checksums(&source).await, before, "the source changed");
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
    for (path, bytes) in files(&home.base_dir()) {
        let mut parts = bytes.windows(LOGIN.len());
        let has_login = parts.any(|part| part == LOGIN.as_bytes());
        assert!(!has_login, "{} has the login", path.display());
    }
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

/// One record that cannot be read refuses neither the import nor the start of
/// the server on it, and the thread it belongs to does not go on.
#[tokio::test]
async fn a_thread_that_cannot_be_read_whole_is_there_and_at_rest() {
    let home = Home::new();
    let source = home.path().join("source");
    let state = StateDir::new(source.join("userdata"));
    let store = Store::open(Options::new(state.clone())).await;
    store.expect("a database").close().await;
    {
        let database = Connection::open(state.database()).expect("the database");
        busy::load(&database);
        let broken = "UPDATE orchestration_v2_projection_runs SET payload_json = '{}'
             WHERE thread_id = 'parity-asking' AND status = 'running'";
        assert_eq!(database.execute(broken, []).expect("a broken record"), 1);
    }
    let before = checksums(&source).await;
    let done = import(&home, &source).await;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    let progress = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(done.status.success(), "{progress}");
    assert_eq!(checksums(&source).await, before, "the source changed");
    let named = "  Parity thread (parity-asking): one of its turns cannot be read\n";
    assert!(said.contains(named), "{said}");

    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    let listed = client
        .open::<OrchestrationSubscribeShellRpc>(json!({"requestCompletionMarker": true}))
        .await;
    let listed = serde_json::to_string(&listed.expect("the thread list").1).expect("JSON");
    for thread in ["parity-asking", "parity-talk", "parity-tree"] {
        assert!(listed.contains(thread), "{thread}: {listed}");
    }
    drop(client);
    server.stop().await;
    let database = Connection::open(home.state_dir().join("statev2.sqlite")).expect("the copy");
    let at_work = "SELECT COUNT(*) FROM orchestration_v2_projection_runs WHERE status IN
         ('queued', 'preparing', 'starting', 'running', 'waiting')";
    let at_work: i64 = { database.query_row(at_work, [], |row| row.get(0)) }.expect("a number");
    assert_eq!(at_work, 0);
}

/// T3 Code was moving these to another machine, which talia has no link to: the
/// first start takes none of them up, and each takes a message.
#[tokio::test]
async fn a_thread_that_was_moving_stays_and_nothing_starts_for_it() {
    let home = Home::new();
    let source = home.path().join("source");
    let state = StateDir::new(source.join("userdata"));
    let store = Store::open(Options::new(state.clone())).await;
    store.expect("a database").close().await;
    let threads = [
        ("parity-asking", "departing"),
        ("parity-talk", "pending"),
        ("parity-tree", "departing"),
    ];
    {
        let database = Connection::open(state.database()).expect("the database");
        busy::load(&database);
        for (thread, state) in threads {
            let mut handoff = json!({"state": state, "handoffId": thread,
                "environmentId": "env-other", "label": "Other machine"});
            if thread == "parity-asking" {
                handoff["confirmingImport"] = json!(true);
            }
            let moving = "UPDATE orchestration_v2_projection_threads
                 SET payload_json = json_set(payload_json, '$.handoff', json(?2))
                 WHERE thread_id = ?1";
            let changed = database.execute(moving, [thread, &handoff.to_string()]);
            assert_eq!(changed.expect("a move"), 1);
        }
    }
    let done = import(&home, &source).await;
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    assert!(done.status.success(), "{said}");
    assert!(said.contains("being moved to another machine"), "{said}");
    use_fake_claude(&home);
    let count = |sql: &str, thread: &str| -> i64 {
        let database = Connection::open(home.state_dir().join("statev2.sqlite")).expect("the copy");
        let sql = format!("SELECT COUNT(*) FROM {sql} AND thread_id = ?1");
        let found = database.query_row(&sql, [thread], |row| row.get(0));
        found.expect("a number")
    };
    let runs = "orchestration_v2_projection_runs WHERE 1";
    let before = threads.map(|(thread, _)| count(runs, thread));

    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    for (thread, _) in threads {
        let sent = client
            .call::<OrchestrationDispatchCommandRpc>(json!({
                "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
                "commandId": format!("command-{thread}"), "threadId": thread,
                "messageId": format!("message-{thread}"),
                "dispatchMode": {"type": "start_immediately"},
                "text": "Go on here", "attachments": [],
            }))
            .await;
        assert!(
            sent.is_some(),
            "{thread}: {}\n{}",
            client.report,
            server.log.text()
        );
    }
    drop(client);
    server.stop().await;

    // The one turn of each is what was asked for just now.
    for ((thread, _), before) in threads.into_iter().zip(before) {
        assert_eq!(count(runs, thread), before + 1, "{thread}");
        let ended = "orchestration_v2_projection_threads
             WHERE payload_json ->> '$.handoff.state' = 'failed'";
        assert_eq!(count(ended, thread), 1, "{thread}");
        let told = "orchestration_v2_projection_messages
             WHERE payload_json ->> '$.text' LIKE '%the move failed%'";
        assert_eq!(count(told, thread), 0, "{thread}");
    }
}

/// An import of a T3 Code home that stands still before its end, and what it
/// says: its `settings.json` is a pipe that nothing has written to yet.
async fn import_under_way(
    home: &Home,
) -> (tokio::process::Child, crate::server::Log, PathBuf, PathBuf) {
    let source = home.path().join("source");
    let state = StateDir::new(source.join("userdata"));
    let store = Store::open(Options::new(state.clone())).await;
    store.expect("a database").close().await;
    let settings = state.path().join("settings.json");
    let made = tokio::process::Command::new("mkfifo")
        .arg(&settings)
        .status();
    assert!(made.await.expect("mkfifo runs").success());
    let mut import = import_command(home, &source)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("the import starts");
    let mut log = crate::server::Log::follow(import.stderr.take().expect("a pipe"));
    let copying = log.wait(|line| line.starts_with("Copying attachments").then_some(()));
    let copying = tokio::time::timeout(PATIENCE, copying).await;
    assert!(copying.ok().flatten().is_some(), "{}", log.text());
    (import, log, source, settings)
}

/// A server that started here would have made `userdata` its own, and the
/// import would end with nothing to show for it.
#[tokio::test]
async fn no_server_starts_on_a_folder_while_an_import_runs_into_it() {
    let home = Home::new();
    let (mut import, log, _, settings) = import_under_way(&home).await;

    let refused = tokio::time::timeout(PATIENCE, command(&home).output()).await;
    let refused = refused.expect("no waiting").expect("the server runs");
    let said = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(78), "{said}");
    assert!(
        said.contains("`talia import` is copying data into") && said.lines().count() == 1,
        "{said}"
    );
    // A server of another version asks only for this.
    let owned = OwnerLock::acquire(&StateDir::new(home.state_dir()));
    assert!(owned.is_err(), "the data is not owned");

    tokio::fs::write(&settings, "{}")
        .await
        .expect("the settings");
    let ended = tokio::time::timeout(PATIENCE, import.wait()).await;
    let ended = ended.expect("the import ends").expect("a status");
    assert!(ended.success(), "{}", log.text());
    Server::start(&home).await.stop().await;
}

#[tokio::test]
async fn what_a_killed_import_held_does_not_stop_a_server() {
    let home = Home::new();
    let (mut import, ..) = import_under_way(&home).await;
    import.kill().await.expect("killed");
    assert!(home.state_dir().join("server-owner.sqlite").exists());

    Server::start(&home).await.stop().await;
}

#[tokio::test]
async fn an_import_into_the_folder_of_a_running_server_is_refused_at_once() {
    let home = Home::new();
    let source = home.path().join("source");
    let state = StateDir::new(source.join("userdata"));
    let store = Store::open(Options::new(state)).await;
    store.expect("a database").close().await;
    let server = Server::start(&home).await;

    let done = import(&home, &source).await;

    let said = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(1), "{said}");
    assert!(
        said.starts_with("Nothing was imported. A talia is running on"),
        "{said}"
    );
    server.stop().await;
}
