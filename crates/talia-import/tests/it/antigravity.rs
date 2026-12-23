//! `agy` keeps its conversations and its login in one folder below the state
//! folder: the ones come along, the other does not.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use talia_store::HEAD;
use talia_store::rusqlite::Connection;

use crate::home::{Home, changed, contents};

/// `sha256` of the ids "antigravity", "work", "keyed" and "gone".
const FIRST: &str = "ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32";
const WORK: &str = "00e13ed7af55b27622f1d6eab5bec0147e68efe28dc2b12461117afa1a5ed40e";
const KEYED: &str = "78da267198b7f49fd64cdfdfaf3e61513a30c5df0c859da77af27a0f591cdfb7";
const GONE: &str = "283bb9deef02e6843abfb538efa1eca70801bd8a701c3f98191e123496339247";

const OPEN: &str = "11111111-1111-4111-8111-111111111111";
const CLOSED: &str = "22222222-2222-4222-8222-222222222222";
/// In every file that has to stay behind.
const LOGIN: &str = "a-login-that-stays";

fn below(key: &str, path: &str) -> String {
    format!("userdata/providers/antigravity/{key}/{path}")
}

/// A conversation as `agy` writes it; the caller may keep it open.
fn conversation(home: &Home, key: &str, id: &str, says: &str) -> Connection {
    let path = below(key, &format!("antigravity-acp/conversations/{id}.db"));
    home.write(&format!("from/{path}"), "");
    let database = Connection::open(home.from().join(path)).unwrap();
    database
        .execute_batch(&format!(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE steps (idx INTEGER PRIMARY KEY, says TEXT);
             INSERT INTO steps VALUES (1, '{says}');"
        ))
        .unwrap();
    database
}

fn said(home: &Home, key: &str, id: &str) -> String {
    let path = below(key, &format!("antigravity-acp/conversations/{id}.db"));
    let database = Connection::open(home.to().join(path)).unwrap();
    database
        .query_row("SELECT says FROM steps", [], |row| row.get(0))
        .unwrap()
}

fn files_below(folder: &Path) -> Vec<String> {
    { contents(folder).into_iter() }
        .filter(|(_, bytes)| bytes.is_some())
        .map(|(path, _)| path.strip_prefix(folder).unwrap().display().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn conversations_come_along_and_the_login_does_not() {
    let home = Home::at(HEAD).await;
    // Its agent is at work: the last of it is only in the log.
    let at_work = conversation(&home, FIRST, OPEN, "still open");
    let closed = conversation(&home, FIRST, CLOSED, "closed");
    closed
        .execute_batch("PRAGMA journal_mode = DELETE")
        .unwrap();
    drop(closed);
    let acp = "antigravity-acp";
    for (path, text) in [
        (format!("{acp}/conversations/{CLOSED}.meta"), "{}"),
        (format!("{acp}/annotations/{CLOSED}.pbtxt"), "note"),
        (format!("{acp}/brain/{CLOSED}/task.md"), "task"),
        (
            format!("{acp}/brain/{CLOSED}/.system_generated/logs/transcript.jsonl"),
            "transcript",
        ),
        (format!("{acp}/acp_token.json"), LOGIN),
        (format!("{acp}/antigravity-oauth-token"), LOGIN),
        (format!("{acp}/antigravity-oauth-token-unified"), LOGIN),
        (format!("{acp}/some-later-login"), LOGIN),
        (format!("{acp}/settings.json"), LOGIN),
        (format!("{acp}/tmp/x"), LOGIN),
        (format!("{acp}/conversation_summaries.db"), LOGIN),
        (format!("{acp}/conversations/token.json"), LOGIN),
        (format!("{acp}/brain/token"), LOGIN),
        ("talia-usage/1/.gemini/antigravity-cli/token".into(), LOGIN),
        ("usage-home/.gemini/antigravity-cli/token".into(), LOGIN),
        ("google_accounts.json".into(), LOGIN),
    ] {
        home.write(&format!("from/{}", below(FIRST, &path)), text);
    }
    let profile = home.from().join(below(FIRST, acp));
    let token = profile.join("acp_token.json");
    let third = "33333333-3333-4333-8333-333333333333";
    symlink(&token, profile.join(format!("conversations/{third}.meta"))).unwrap();
    symlink(&token, profile.join(format!("brain/{CLOSED}/link"))).unwrap();
    symlink(&profile, profile.join(format!("brain/{third}"))).unwrap();
    let then = SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
    let database = profile.join(format!("conversations/{CLOSED}.db"));
    let file = std::fs::File::options().write(true).open(&database);
    file.unwrap().set_modified(then).unwrap();

    let before = contents(&home.from());
    let report = home.import().await.unwrap();
    let mut differs = changed(&before, &contents(&home.from()));
    // Connections of one process share the memory file, and so this test's own
    // writes to it for the import. `talia-server`'s test has two processes.
    let memory = format!("{OPEN}.db-shm");
    differs.retain(|path| !path.ends_with(&memory));
    assert!(differs.is_empty(), "the source changed: {differs:?}");
    drop(at_work);

    let copy = home.to().join(below(FIRST, ""));
    assert_eq!(
        files_below(&copy),
        [
            format!("{acp}/annotations/{CLOSED}.pbtxt"),
            format!("{acp}/brain/{CLOSED}/.system_generated/logs/transcript.jsonl"),
            format!("{acp}/brain/{CLOSED}/task.md"),
            format!("{acp}/conversations/{OPEN}.db"),
            format!("{acp}/conversations/{CLOSED}.db"),
            format!("{acp}/conversations/{CLOSED}.meta"),
        ]
    );
    for (path, bytes) in contents(&home.to()) {
        let bytes = bytes.unwrap_or_default();
        let has = |text: &str| {
            bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        };
        assert!(!has(LOGIN), "{} has the login", path.display());
    }
    assert_eq!(said(&home, FIRST, OPEN), "still open");
    assert_eq!(said(&home, FIRST, CLOSED), "closed");
    let copied = std::fs::metadata(copy.join(format!("{acp}/conversations/{CLOSED}.db"))).unwrap();
    // The Usage page dates by it.
    assert_eq!(copied.modified().unwrap(), then);
    assert_ne!(copied.ino(), std::fs::metadata(&database).unwrap().ino());
    let mode = std::fs::metadata(copy.join(acp)).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o700);

    assert_eq!(report.antigravity.conversations, 2);
    let named: Vec<&Path> = { report.antigravity.not_copied.iter() }
        .map(|(path, _)| path.strip_prefix(&profile).unwrap())
        .collect();
    let expected = [
        format!("conversations/{third}.meta"),
        "conversations/token.json".into(),
        format!("brain/{third}"),
        "brain/token".into(),
        format!("brain/{CLOSED}/link"),
    ];
    assert_eq!(named, expected.map(PathBuf::from));
    let text = report.to_string();
    assert!(!text.contains(LOGIN), "{text}");
    let sentence = "Antigravity: 2 conversations were copied with what belongs to them. Nothing \
                    else of its folder was, and not its login.\n  Sign in again in Settings > \
                    Providers:\n    Antigravity\n";
    assert!(text.contains(sentence), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_account_that_signed_in_is_named() {
    let home = Home::at(HEAD).await;
    let instance = |name: &str, method: &str| {
        json!({"driver": "antigravity", "displayName": name,
               "config": {"authMethod": method, "apiKey": ""}})
    };
    let settings = json!({"providerInstances": {
        "work": instance("At work", "oauth-business"),
        "keyed": instance("With a key", "gemini-api-key"),
    }});
    home.write("from/userdata/settings.json", &settings.to_string());
    for key in [WORK, KEYED, GONE] {
        drop(conversation(&home, key, OPEN, "words"));
    }
    // Signed in, and never used.
    let token = below(FIRST, "antigravity-acp/antigravity-oauth-token");
    home.write(&format!("from/{token}"), LOGIN);
    let report = home.import().await.unwrap();
    let mut names = report.antigravity.sign_in;
    names.sort();
    assert_eq!(names, ["Antigravity", "At work"]);
    // The usage of an account that is gone counts too.
    assert_eq!(report.antigravity.conversations, 3);
    assert_eq!(said(&home, GONE, OPEN), "words");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_that_cannot_be_read_is_named_and_stops_nothing() {
    let home = Home::at(HEAD).await;
    drop(conversation(&home, FIRST, OPEN, "words"));
    let broken = below(FIRST, &format!("antigravity-acp/conversations/{CLOSED}.db"));
    home.write(&format!("from/{broken}"), &"no database ".repeat(100));
    let report = home.import().await.unwrap();
    assert_eq!(report.antigravity.conversations, 1);
    let [(path, why)] = report.antigravity.not_copied.as_slice() else {
        panic!("{report}");
    };
    assert_eq!(path, &home.from().join(&broken));
    assert!(why.contains("not the database"), "{why}");
    assert!(!home.to().join(broken).exists());
}

/// talia drops what was read of a conversation outside the folders it reads.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_read_of_a_conversation_counts_for_its_copy() {
    let home = Home::at(HEAD).await;
    drop(conversation(&home, FIRST, OPEN, "words"));
    let of = |root: &Path, key: &str, id: &str| {
        let path = below(key, &format!("antigravity-acp/conversations/{id}.db"));
        root.join(path).display().to_string()
    };
    let shared = "/home/me/.gemini/antigravity/conversations/a.db";
    let entry = |at: f64| json!({"f": "as it was", "m": [], "c": [[at, 0, 0]]});
    let saved = |root: &Path| {
        json!({"version": 3, "strings": ["a"], "databases": {
            // One is there, one was deleted, with its account.
            of(root, FIRST, OPEN): entry(1500.25),
            of(root, GONE, CLOSED): entry(1501.5),
            shared: entry(1502.5),
        }})
    };
    let name = "userdata/usage-antigravity-cache-v1.json";
    home.write(&format!("from/{name}"), &saved(&home.from()).to_string());
    home.import().await.unwrap();
    let moved = std::fs::read(home.to().join(name)).unwrap();
    let moved: Value = serde_json::from_slice(&moved).unwrap();
    assert_eq!(moved, saved(&home.to()));
}
