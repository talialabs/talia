//! OpenCode Go's usage limits (`usageLimits.ts`). The one file that reads a key
//! OpenCode keeps. The key goes to OpenCode's own usage address and nowhere
//! else, and is read only once the user allows usage access, and only for a
//! server talia starts itself.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use http_body_util::Full;
use hyper::header::{ACCEPT, AUTHORIZATION, HeaderValue, USER_AGENT};
use hyper::{Method, Request};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_prims::datetime::DateTimeUtc;
use talia_prims::{Clock, js, timeout};
use url::Url;

use crate::client::Http;
use crate::process::Env;

pub(crate) const USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const TIMEOUT: Duration = Duration::from_secs(5);
/// `PRAGMA busy_timeout = 100`
const BUSY: Duration = Duration::from_millis(100);
/// What OpenCode's Console is called in the credential table.
const CONSOLE: &str = "https://opencode.ai/console";
const UNREACHABLE: &str = "Could not reach OpenCode Go to read usage.";

/// Why there are no windows.
enum Failure {
    Unsupported,
    Probe(String),
}

/// The limits of the Go subscription whose key `env` leads to. `home` is used
/// when `env` names none.
pub(crate) async fn limits(
    http: &Http,
    url: &str,
    env: &Env,
    home: &Path,
    clock: &dyn Clock,
    checked_at: &str,
) -> Value {
    let read = read(http, url, env.clone(), home.to_owned());
    let failure = match timeout(clock, TIMEOUT, read).await {
        Some(Ok((windows, fingerprint))) => {
            return json!({
                "checkedAt": checked_at,
                "windows": windows,
                "credentialFingerprint": fingerprint,
            });
        }
        Some(Err(failure)) => failure,
        None => Failure::Probe("The OpenCode Go usage check timed out after 5 seconds.".to_owned()),
    };
    let unavailable = match failure {
        Failure::Unsupported => json!({ "reason": "unsupported" }),
        Failure::Probe(message) => json!({ "reason": "probeFailed", "message": message }),
    };
    json!({ "checkedAt": checked_at, "windows": [], "unavailable": unavailable })
}

/// The windows and what tells the key they are of from another one.
async fn read(
    http: &Http,
    url: &str,
    env: Env,
    home: PathBuf,
) -> Result<(Vec<Value>, String), Failure> {
    let source = if set(&env, "OPENCODE_AUTH_CONTENT").is_some() {
        "OPENCODE_AUTH_CONTENT"
    } else {
        "auth.json"
    };
    let unread = || Failure::Probe(format!("Could not read OpenCode credentials ({source})."));
    let keys = tokio::task::spawn_blocking(move || keys(&env, &home))
        .await
        .ok()
        .flatten()
        .ok_or_else(unread)?;
    let mut rest = keys.iter();
    let mut key = rest.next().ok_or(Failure::Unsupported)?;
    let (mut status, mut body) = ask(http, url, key).await?;
    for next in rest {
        if status != 401 && status != 403 {
            break;
        }
        key = next;
        (status, body) = ask(http, url, key).await?;
    }
    // A valid Zen key can exist without a Go subscription.
    if status == 403 {
        return Err(Failure::Unsupported);
    }
    if !(200..300).contains(&status) {
        let hint = if status == 401 {
            " Check the OpenCode Go API key."
        } else {
            ""
        };
        return Err(Failure::Probe(format!(
            "OpenCode Go usage request failed (HTTP {status}).{hint}"
        )));
    }
    let windows = windows(&body).ok_or_else(|| {
        Failure::Probe("T3 Code could not read the OpenCode Go usage response.".to_owned())
    })?;
    Ok((windows, fingerprint(key)))
}

async fn ask(http: &Http, url: &str, key: &str) -> Result<(u16, Vec<u8>), Failure> {
    let unreachable = || Failure::Probe(UNREACHABLE.to_owned());
    let mut bearer = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| unreachable())?;
    bearer.set_sensitive(true);
    let request = Request::builder()
        .method(Method::GET)
        .uri(url)
        .header(AUTHORIZATION, bearer)
        .header(ACCEPT, "*/*")
        // What upstream's `fetch` calls itself.
        .header(USER_AGENT, "node")
        .body(Full::default())
        .map_err(|_| unreachable())?;
    let (status, _, body) = http.fetch(request).await.ok_or_else(unreachable)?;
    Ok((status, body.to_vec()))
}

fn windows(body: &[u8]) -> Option<Vec<Value>> {
    let body: Value = serde_json::from_slice(body).ok()?;
    let window = |name: &str, id: &str, kind: &str, label: &str, minutes: Option<u32>| {
        let found = &body["usage"][name];
        let percent = found["percent"].as_f64()?;
        let resets_at = DateTimeUtc::parse(found["resetsAt"].as_str()?)?;
        let mut window = json!({ "id": id, "kind": kind, "label": label });
        if let Some(minutes) = minutes {
            window["windowDurationMins"] = minutes.into();
        }
        window["usedPercent"] = percent.clamp(0.0, 100.0).into();
        window["resetsAt"] = resets_at.format_iso().into();
        Some(window)
    };
    Some(vec![
        window(
            "rolling",
            "go_rolling",
            "session",
            "Go session",
            Some(5 * 60),
        )?,
        window(
            "weekly",
            "go_weekly",
            "weekly",
            "Go weekly",
            Some(7 * 24 * 60),
        )?,
        window("monthly", "go_monthly", "monthly", "Go monthly", None)?,
    ])
}

/// The same key gives the same text on every machine; a key is random enough
/// not to be guessed from it.
fn fingerprint(key: &str) -> String {
    let mut text = String::new();
    for byte in Sha256::digest(format!("opencode-go\0{key}").as_bytes()) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// A variable that is set to something (`a || b`).
fn set<'a>(env: &'a Env, name: &str) -> Option<&'a OsStr> {
    env.get(OsStr::new(name))
        .map(OsString::as_os_str)
        .filter(|value| !value.is_empty())
}

/// The keys to try, the one OpenCode would use first. `None` when the file that
/// should name one does not read.
fn keys(env: &Env, home: &Path) -> Option<Vec<String>> {
    let data = set(env, "XDG_DATA_HOME").map_or_else(
        || {
            let named = set(env, "HOME").or_else(|| set(env, "USERPROFILE"));
            named.map_or(home, Path::new).join(".local/share")
        },
        PathBuf::from,
    );
    let data = data.join("opencode");
    let given = set(env, "OPENCODE_AUTH_CONTENT");
    let contents = match given {
        Some(given) => given.to_string_lossy().into_owned(),
        None => auth_file(&data.join("auth.json"))?,
    };
    let auth: Value = serde_json::from_str(&contents).ok()?;
    let go = auth.as_object()?.get("opencode-go");
    let filed = go
        .filter(|entry| entry["type"] == "api")
        .and_then(|entry| entry["key"].as_str());
    // A key of the file goes over the one of the environment.
    let filed = filed.map(str::to_owned).or_else(|| {
        let key = env.get(OsStr::new("OPENCODE_API_KEY"))?;
        Some(key.to_string_lossy().into_owned())
    });
    let database = env
        .get(OsStr::new("OPENCODE_DB"))
        .map_or(OsStr::new("opencode.db"), OsString::as_os_str);
    let mut found = Vec::new();
    // Credentials given in the environment override the stored ones, the
    // Console's too. A replaced Go key of OpenCode 2 is only in its database.
    if given.is_none() && database != ":memory:" {
        let database = data.join(database);
        found.extend(stored(&database, "opencode"));
        found.extend(stored(&database, "opencode-go"));
    }
    found.extend(filed);
    let mut keys: Vec<String> = Vec::new();
    for key in found {
        let key = js::trim(&key);
        if !key.is_empty() && !keys.iter().any(|known| known == key) {
            keys.push(key.to_owned());
        }
    }
    Some(keys)
}

/// The text of `auth.json`, `{}` where there is none. Only a plain file is read:
/// a named pipe would hold a thread at every check.
fn auth_file(file: &Path) -> Option<String> {
    match std::fs::metadata(file) {
        Ok(found) if found.is_file() => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Some("{}".to_owned()),
        _ => return None,
    }
    let bytes = std::fs::read(file).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    // Upstream's decoder takes a byte order mark off.
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// The key OpenCode's credential table has for `integration`, unless it is one
/// for another server than OpenCode's own. A table that does not read has none.
fn stored(database: &Path, integration: &str) -> Option<String> {
    // Opening a named pipe would wait for its other end.
    if !database.is_file() {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(database, flags).ok()?;
    connection.busy_timeout(BUSY).ok()?;
    let query = "SELECT value FROM credential
        WHERE integration_id = ? AND active IS NOT 0
        ORDER BY active DESC, time_created DESC, id DESC LIMIT 1";
    let value: String = connection
        .query_row(query, [integration], |row| row.get(0))
        .optional()
        .ok()??;
    let value: Value = serde_json::from_str(&value).ok()?;
    if value["type"] != "key" {
        return None;
    }
    let server = match value.get("metadata") {
        None | Some(Value::Null) => None,
        Some(metadata) => metadata.as_object()?.get("server").and_then(Value::as_str),
    };
    if let Some(server) = server {
        let url = Url::parse(server).ok()?;
        let path = url.path().trim_end_matches('/');
        if format!("{}{path}", url.origin().ascii_serialization()) != CONSOLE {
            return None;
        }
    }
    value["key"].as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use talia_prims::ManualClock;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    /// Answers one request a connection by the key it brings, and keeps the
    /// keys. A key it has no answer for is never answered.
    async fn server(answers: Value) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/usage", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let (answers, kept) = (answers.clone(), Arc::clone(&kept));
                tokio::spawn(async move {
                    let mut read = Vec::new();
                    let mut buffer = [0; 4096];
                    while !read.windows(4).any(|at| at == b"\r\n\r\n") {
                        match socket.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(count) => read.extend_from_slice(&buffer[..count]),
                        }
                    }
                    let head = String::from_utf8_lossy(&read).into_owned();
                    let key = head
                        .lines()
                        .filter_map(|line| line.split_once(": "))
                        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                        .and_then(|(_, value)| value.strip_prefix("Bearer "))
                        .unwrap()
                        .to_owned();
                    kept.lock().unwrap().push(key.clone());
                    let Some(answer) = answers.get(&key) else {
                        // Kept open until the other side gives up.
                        let _ = socket.read(&mut buffer).await;
                        return;
                    };
                    let body = answer["body"].as_str().unwrap();
                    let response = format!(
                        "HTTP/1.1 {} X\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                        answer["status"],
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        (url, asked)
    }

    /// The home folder of a case, with its files and databases.
    fn home_of(case: &Value) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let put = |relative: &str| {
            let file = home.path().join(relative);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            file
        };
        for (relative, contents) in case["files"].as_object().into_iter().flatten() {
            std::fs::write(put(relative), contents.as_str().unwrap()).unwrap();
        }
        for (relative, rows) in case["databases"].as_object().into_iter().flatten() {
            let database = Connection::open(put(relative)).unwrap();
            database
                .execute_batch(
                    "CREATE TABLE credential (id TEXT, integration_id TEXT, value TEXT,
                        active INTEGER, time_created INTEGER)",
                )
                .unwrap();
            for row in rows.as_array().unwrap() {
                database
                    .execute(
                        "INSERT INTO credential VALUES (?, ?, ?, ?, ?)",
                        rusqlite::params![
                            row["id"].as_str(),
                            row["integration"].as_str(),
                            row["value"].as_str(),
                            row["active"].as_i64(),
                            row["created"].as_i64(),
                        ],
                    )
                    .unwrap();
            }
        }
        home
    }

    /// Against what upstream reads of the same homes (`tests/oracle`).
    #[tokio::test]
    async fn upstream_reads_the_same() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/limits.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let name = &case["name"];
            let home = home_of(case);
            let root = home.path().to_str().unwrap();
            let mut env = Env::from([("HOME".into(), root.into())]);
            for (variable, value) in case["env"].as_object().into_iter().flatten() {
                let value = value.as_str().unwrap().replace("{home}", root);
                env.insert(variable.into(), value.into());
            }
            let (url, asked) = server(case["responses"].clone()).await;
            let clock = ManualClock::default();
            let mut found = limits(
                &Http::default(),
                &url,
                &env,
                Path::new("/nowhere"),
                &clock,
                "now",
            )
            .await;
            let checked = found.as_object_mut().unwrap().shift_remove("checkedAt");
            assert_eq!(checked, Some("now".into()), "{name}");
            assert_eq!(
                talia_json::stringify(&found),
                talia_json::stringify(&case["expected"]),
                "{name}"
            );
            assert_eq!(json!(*asked.lock().unwrap()), case["asked"], "{name}");
        }
    }

    #[test]
    fn a_named_pipe_is_not_read() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join(".local/share/opencode");
        std::fs::create_dir_all(&data).unwrap();
        for name in ["auth.json", "opencode.db"] {
            let pipe = data.join(name);
            let made = std::process::Command::new("mkfifo").arg(pipe).status();
            assert!(made.unwrap().success());
        }
        // Reading either would wait for a writer that never comes.
        assert_eq!(keys(&Env::new(), home.path()), None);
        std::fs::remove_file(data.join("auth.json")).unwrap();
        assert_eq!(keys(&Env::new(), home.path()), Some(Vec::new()));
    }

    #[tokio::test]
    async fn an_address_that_does_not_answer_is_given_up_after_five_seconds() {
        let home = tempfile::tempdir().unwrap();
        let env = Env::from([("OPENCODE_API_KEY".into(), "k".into())]);
        let (url, asked) = server(json!({})).await;
        let clock = ManualClock::default();
        let (waiting, path) = (clock.clone(), home.path().to_owned());
        let read = tokio::spawn(async move {
            limits(&Http::default(), &url, &env, &path, &waiting, "now").await
        });
        while asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        clock.advance(TIMEOUT).await;
        let found = read.await.unwrap();
        assert_eq!(
            found["unavailable"]["message"],
            "The OpenCode Go usage check timed out after 5 seconds."
        );
    }
}
