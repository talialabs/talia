//! What Muse used (`provider-muse/src/server/usage.ts`): the model events of its
//! sessions' `session.jsonl`, and where Muse keeps them
//! (`MuseUsageHome.ts`), which only Muse itself says.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_claude::launch;
use talia_prims::collate::locale_compare;
use talia_prims::{Clock, js, timeout};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

use crate::records::{Names, Provider, Record, Speed, Totals};

/// How long Muse has to say where its home is.
const STARTUP: Duration = Duration::from_secs(5);
/// How long a Muse that did not say is left alone.
const RETRY: i64 = 30_000;

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a positive number, cut off as Math.trunc does"
)]
fn count(value: &Value) -> u64 {
    value
        .as_f64()
        .filter(|number| *number > 0.0)
        .map_or(0, |number| number as u64)
}

fn filled(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// The record of a line that says what a model used.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a whole number of microseconds"
)]
pub(crate) fn parse(line: &[u8], names: &mut Names, records: &mut Vec<Record>) {
    let Ok(entry) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let payload = &entry["payload"];
    let event = &payload["event"];
    let shape = entry["schema_version"].as_f64() == Some(1.0)
        && entry["record_type"] == "event"
        && entry["payload_type"] == "runtime.session"
        && matches!(entry["payload_schema_version"].as_f64(), Some(1.0 | 3.0))
        && entry["stream"]["kind"] == "session"
        && (payload.get("source_run_record_id").is_none()
            || payload["source_run_record_id"].is_string())
        && (event["kind"] == "model_completed" || event["kind"] == "automated_review_completed")
        && event["usage"].is_object();
    let (Some(id), Some(session)) = (filled(&entry["id"]), filled(&entry["stream"]["id"])) else {
        return;
    };
    let Some(model) = filled(&event["model"]).or_else(|| filled(&event["model"]["model_id"]))
    else {
        return;
    };
    // Microseconds.
    let recorded = entry["recorded_at"]
        .as_f64()
        .filter(|at| at.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(at));
    let (true, Some(recorded)) = (shape, recorded) else {
        return;
    };
    let usage = &event["usage"];
    let input = count(&usage["input_tokens"]);
    let read = [
        &usage["cache_read_tokens"],
        &usage["cached_input_tokens"],
        &usage["cached_tokens"],
    ];
    let cached = read
        .into_iter()
        .find(|value| !value.is_null())
        .map_or(0, count)
        .min(input);
    // The cache's counts are part of the input, reasoning part of the output.
    let created = count(&usage["cache_write_tokens"]).min(input - cached);
    let output = count(&usage["output_tokens"]);
    let totals = Totals {
        input: input - cached - created,
        cached,
        created,
        created_1h: 0,
        output,
        reasoning: output.min(count(&usage["reasoning_tokens"])),
    };
    if totals.all() == 0 {
        return;
    }
    // A copy into another session keeps the id of what it copied.
    let source = payload["source_run_record_id"].as_str().unwrap_or(id);
    records.push(Record {
        provider: Provider::Muse,
        at: (recorded / 1000.0) as i64,
        model: names.of(model),
        priced_as: None,
        session: names.of(session),
        totals,
        cost: None,
        speed: Speed::Standard,
        calls: 0,
        unresolved: None,
        key: Some(json!(["muse", source]).to_string().into()),
    });
}

/// The variables Muse runs with.
fn environment(env: &BTreeMap<OsString, OsString>) -> BTreeMap<OsString, OsString> {
    let mut env: BTreeMap<OsString, OsString> = env
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("META_API_KEY"))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    env.insert("MUSE_NO_AUTO_UPDATE".into(), "1".into());
    env.insert("MISE_OFFLINE".into(), "1".into());
    env
}

fn executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

/// Where the command is, from a path or the `PATH`.
fn find(command: &str, env: &BTreeMap<OsString, OsString>) -> Option<PathBuf> {
    if command.contains('/') {
        let path = PathBuf::from(command);
        return executable(&path).then_some(path);
    }
    let path = env.get(OsStr::new("PATH"))?;
    std::env::split_paths(path)
        .map(|folder| folder.join(command))
        .find(|path| executable(path))
}

/// `binaryPath` of an instance, `muse` if it names none.
pub(crate) fn binary(config: &Value, home: &Path) -> String {
    let given = config["binaryPath"].as_str().map(js::trim);
    let given = given.filter(|path| !path.is_empty()).unwrap_or("muse");
    launch::expand_home(given, home)
}

/// The `museHome` a Muse host answers `initialize` with.
async fn ask(
    program: &Path,
    env: &BTreeMap<OsString, OsString>,
    cwd: &Path,
    clock: &dyn Clock,
) -> Option<PathBuf> {
    let mut child = Command::new(program)
        .args([
            "serve",
            "--disable-shell",
            "--disable-write",
            "--no-session-log",
        ])
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let mut output = BufReader::new(child.stdout.take()?).lines();
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "clientInfo": { "name": "t3_code", "title": "T3 Code", "version": "1" },
            "capabilities": { "requestedCapabilities": [] },
        },
    });
    let answered = async {
        input
            .write_all(format!("{initialize}\n").as_bytes())
            .await
            .ok()?;
        while let Ok(Some(line)) = output.next_line().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message["id"] != 1 {
                continue;
            }
            let result = &message["result"];
            // The one envelope version upstream's SDK takes.
            if result["schema"]["version"].as_f64() != Some(1.0) {
                return None;
            }
            result["schema"]["fingerprint"].as_str()?;
            return filled(&result["museHome"]).map(PathBuf::from);
        }
        None
    };
    let home = timeout(clock, STARTUP, answered).await.flatten();
    // The host ends when its input does.
    drop(input);
    if timeout(clock, Duration::from_secs(1), child.wait())
        .await
        .is_none()
    {
        let _ = child.kill().await;
    }
    home
}

type Command_ = (PathBuf, Vec<(OsString, OsString)>);

const SAVED: &str = "usage-muse-home-cache-v1.json";

/// The homes of earlier runs, each under a hash of what it was asked with:
/// the variables can hold keys and are never written.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    version: u64,
    entries: IndexMap<String, PathBuf>,
}

/// `keyHash`: of the command and its variables.
fn key_hash(command: &str, env: &BTreeMap<OsString, OsString>) -> Option<String> {
    let mut variables: Vec<(&str, &str)> = env
        .iter()
        .filter_map(|(name, value)| Some((name.to_str()?, value.to_str()?)))
        .collect();
    variables.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    let text = talia_json::to_string(&(command, variables)).ok()?;
    Some(crate::hex(&Sha256::digest(text)))
}

/// What was found out about one command and its variables.
enum Asked {
    Home(PathBuf),
    /// It did not say, and is left alone until then.
    Silent(i64),
    /// It is being asked; what it says comes over the channel.
    Asking(watch::Receiver<Option<Option<PathBuf>>>),
}

#[derive(Default)]
struct State {
    answers: HashMap<Command_, Asked>,
    saved: Option<Saved>,
}

/// What is known of a Muse's home.
pub(crate) enum Found {
    Home(PathBuf),
    /// Not installed, or it did not say.
    Nothing,
    /// It has not answered yet.
    Asking,
}

/// Where each Muse said its home is.
#[derive(Default)]
pub(crate) struct Homes(tokio::sync::Mutex<State>);

impl Homes {
    /// The home of the Muse that `command` starts, asked once and saved in
    /// `state_dir`. With `wait`, its answer is waited for; without, one that
    /// has not said yet is `Asking`, and is found out about meanwhile.
    pub(crate) async fn home(
        self: &Arc<Self>,
        command: &str,
        env: &BTreeMap<OsString, OsString>,
        cwd: &Path,
        clock: &Arc<dyn Clock>,
        state_dir: &Path,
        wait: bool,
    ) -> Found {
        let env = environment(env);
        let now = clock.now_millis();
        let program = find(command, &env);
        let key: Command_ = (
            command.into(),
            env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        );
        let mut state = self.0.lock().await;
        let mut answer = match state.answers.get(&key) {
            Some(Asked::Home(home)) => return Found::Home(home.clone()),
            Some(Asked::Silent(until)) if now < *until => return Found::Nothing,
            // A lookup whose task is gone is started anew.
            Some(Asked::Asking(answer)) if answer.has_changed().is_ok() => answer.clone(),
            _ => {
                let file = state_dir.join(SAVED);
                if state.saved.is_none() {
                    let text = tokio::fs::read(&file).await.unwrap_or_default();
                    let saved = serde_json::from_slice::<Saved>(&text).ok();
                    state.saved =
                        Some(saved.filter(|saved| saved.version == 1).unwrap_or_default());
                }
                let hash = key_hash(command, &env);
                let known = hash.as_ref().and_then(|hash| {
                    let home = state.saved.as_ref()?.entries.get(hash)?;
                    home.try_exists().unwrap_or(false).then(|| home.clone())
                });
                if let Some(home) = known {
                    state.answers.insert(key, Asked::Home(home.clone()));
                    return Found::Home(home);
                }
                let Some(program) = program else {
                    return Found::Nothing;
                };
                let (said, answer) = watch::channel(None);
                state
                    .answers
                    .insert(key.clone(), Asked::Asking(answer.clone()));
                // On its own, so that a caller that leaves does not end it.
                let homes = Arc::clone(self);
                let (cwd, clock) = (cwd.to_owned(), Arc::clone(clock));
                tokio::spawn(async move {
                    let home = ask(&program, &env, &cwd, &*clock).await;
                    homes.answered(key, home.clone(), hash, &*clock, file).await;
                    let _ = said.send(Some(home));
                });
                answer
            }
        };
        drop(state);
        if !wait && answer.borrow().is_none() {
            return Found::Asking;
        }
        let said = answer.wait_for(Option::is_some).await;
        match said.ok().and_then(|said| said.clone().flatten()) {
            Some(home) => Found::Home(home),
            None => Found::Nothing,
        }
    }

    /// Keeps what a Muse said, and saves it where it said something new.
    async fn answered(
        &self,
        key: Command_,
        home: Option<PathBuf>,
        hash: Option<String>,
        clock: &dyn Clock,
        file: PathBuf,
    ) {
        let mut state = self.0.lock().await;
        let asked = match &home {
            Some(home) => Asked::Home(home.clone()),
            None => Asked::Silent(clock.now_millis() + RETRY),
        };
        state.answers.insert(key, asked);
        if let (Some(home), Some(hash), Some(saved)) = (&home, hash, &mut state.saved)
            && saved.entries.get(&hash) != Some(home)
        {
            saved.version = 1;
            saved.entries.insert(hash, home.clone());
            if let Ok(text) = talia_json::to_string(saved) {
                let written =
                    tokio::task::spawn_blocking(move || crate::store::replace(&file, &text));
                if let Ok(Err(error)) = written.await {
                    tracing::warn!(%error, "where Muse keeps its sessions is not saved");
                }
            }
        }
    }
}
