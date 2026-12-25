//! `keybindings.json` of the state folder (`keybindings.ts`): reading it,
//! bringing it up to the defaults at start, changing it for a client, and
//! telling the config stream.

mod rules;
mod syntax;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use talia_app::{ClientSession, ConfigCompactor, ConfigPart, RpcError};
use tokio::sync::broadcast::{self, error::RecvError};

use crate::atomic::write_atomically;
use crate::schema;
use crate::take_in::Sorted;
use rules::Entry;
pub(crate) use rules::Rule;
use syntax::Resolved;

/// `KEYBINDINGS_DEFAULTS_DIGEST`: a client that sends it has upstream's
/// defaults and can be sent only what differs.
const DEFAULTS_DIGEST: &str = include_str!("../keybindings-defaults-digest");

/// What is in effect, and what is wrong with the file.
#[derive(Debug, PartialEq)]
pub(crate) struct State {
    rules: Vec<Resolved>,
    issues: Vec<Value>,
}

fn resolved_wire(rules: &[Resolved]) -> Value {
    rules.iter().map(Resolved::wire).collect()
}

impl State {
    /// The `keybindings` and `issues` of the config and of an answer.
    fn wire(&self) -> Map<String, Value> {
        Map::from_iter([
            ("keybindings".to_owned(), resolved_wire(&self.rules)),
            ("issues".to_owned(), Value::Array(self.issues.clone())),
        ])
    }
}

/// `KeybindingsConfigError`.
#[derive(Debug, thiserror::Error)]
#[error("Unable to parse keybindings config at {}: {detail}", path.display())]
pub(crate) struct ConfigError {
    path: PathBuf,
    detail: &'static str,
    cause: Option<(&'static str, String)>,
}

impl ConfigError {
    fn wire(&self) -> Value {
        let mut wire = json!({
            "_tag": "KeybindingsConfigParseError",
            "configPath": self.path.to_string_lossy(),
            "detail": self.detail,
        });
        if let (Some((name, message)), Some(fields)) = (&self.cause, wire.as_object_mut()) {
            fields.insert(
                "cause".to_owned(),
                json!({ "name": name, "message": message }),
            );
        }
        wire
    }
}

/// The entries of the file, which may have comments and trailing commas.
fn entries(text: &str) -> Result<Vec<Value>, &'static str> {
    match talia_json::parse_lenient(text) {
        Ok(Value::Array(entries)) => Ok(entries),
        Ok(_) => Err("Expected array"),
        Err(_) => Err("Expected a valid JSON string"),
    }
}

/// The rule of one entry, or what is wrong with it.
fn rule(entry: &Value) -> Result<Rule, String> {
    let decoded =
        schema::decode("KeybindingRule", entry).map_err(|error| format!("SchemaError: {error}"))?;
    Rule::from_decoded(&decoded)
        .filter(|rule| rule.compile().is_some())
        .ok_or_else(|| "SchemaError: Invalid keybinding rule".to_owned())
}

/// The file as it runs (`loadRuntimeCustomKeybindingsConfig`).
#[derive(Default)]
struct Loaded {
    rules: Vec<Rule>,
    issues: Vec<Value>,
    entries: Vec<Value>,
}

fn loaded(text: &str) -> Loaded {
    let entries = match entries(text) {
        Ok(entries) => entries,
        Err(cause) => {
            let message = format!("expected JSON array (SchemaError: {cause})");
            return Loaded {
                issues: vec![json!({
                    "kind": "keybindings.malformed-config",
                    "message": message,
                })],
                ..Loaded::default()
            };
        }
    };
    let mut found = Loaded::default();
    for (index, entry) in entries.iter().enumerate() {
        match rule(entry) {
            Ok(rule) => found.rules.push(rule),
            Err(message) => {
                tracing::warn!(index, %message, "ignoring invalid keybinding entry");
                found.issues.push(json!({
                    "kind": "keybindings.invalid-entry",
                    "message": message.trim(),
                    "index": index,
                }));
            }
        }
    }
    found.entries = entries;
    found
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Keybindings {
    path: PathBuf,
    /// The ids of the late defaults already looked at, one a line.
    migrations: PathBuf,
    /// Held over each read and rewrite of the file.
    writes: Mutex<()>,
    /// What was read last (`resolvedConfigCache`).
    cache: Mutex<Option<Arc<State>>>,
    /// What listeners were told last (`lastEmittedStateRef`).
    told: Mutex<Option<Arc<State>>>,
    changes: broadcast::Sender<Arc<State>>,
}

impl Keybindings {
    pub(crate) fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("keybindings.json"),
            migrations: state_dir.join("keybindings-migrations"),
            writes: Mutex::default(),
            cache: Mutex::default(),
            told: Mutex::default(),
            changes: broadcast::channel(16).0,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn error(&self, detail: &'static str, cause: Option<(&'static str, String)>) -> ConfigError {
        ConfigError {
            path: self.path.clone(),
            detail,
            cause,
        }
    }

    fn io_error(&self, detail: &'static str) -> impl Fn(io::Error) -> ConfigError + '_ {
        move |error| self.error(detail, Some(("PlatformError", error.to_string())))
    }

    /// The file's text, or `None` without a file.
    fn text(&self) -> Result<Option<String>, ConfigError> {
        let exists = self
            .path
            .try_exists()
            .map_err(self.io_error("failed to access keybindings config"))?;
        if !exists {
            return Ok(None);
        }
        let bytes =
            fs::read(&self.path).map_err(self.io_error("failed to read keybindings config"))?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn write(&self, contents: &str) -> Result<(), ConfigError> {
        write_atomically(&self.path, contents.as_bytes())
            .map_err(self.io_error("failed to write keybindings config"))
    }

    fn write_entries(&self, entries: Vec<Value>) -> Result<(), ConfigError> {
        let entries = Value::Array(entries);
        self.write(&format!("{}\n", talia_json::stringify_pretty(&entries)))
    }

    fn load(&self) -> Result<State, ConfigError> {
        let found = self.text()?.map(|text| loaded(&text)).unwrap_or_default();
        Ok(State {
            rules: rules::with_defaults(rules::compile(&found.rules)),
            issues: found.issues,
        })
    }

    /// What is in effect (`loadConfigState`). A file that cannot be read gives
    /// the defaults here and refuses the whole config ([`Self::readable`]); it
    /// is read again at the next call.
    pub(crate) fn state(&self) -> Arc<State> {
        let mut cache = lock(&self.cache);
        if let Some(state) = cache.as_ref() {
            return state.clone();
        }
        match self.load() {
            Ok(state) => cache.insert(Arc::new(state)).clone(),
            Err(error) => {
                tracing::warn!(%error, "failed to read the keybindings");
                Arc::new(State {
                    rules: rules::with_defaults(Vec::new()),
                    issues: Vec::new(),
                })
            }
        }
    }

    /// Fails while the file cannot be read, as `loadConfigState` does.
    fn readable(&self) -> Result<(), ConfigError> {
        let mut cache = lock(&self.cache);
        if cache.is_none() {
            *cache = Some(Arc::new(self.load()?));
        }
        Ok(())
    }

    fn reload(&self) -> Result<Arc<State>, ConfigError> {
        let mut cache = lock(&self.cache);
        *cache = None;
        Ok(cache.insert(Arc::new(self.load()?)).clone())
    }

    fn tell(&self, state: &Arc<State>) {
        *lock(&self.told) = Some(state.clone());
        // Nobody may be listening.
        let _ = self.changes.send(state.clone());
    }

    /// One `keybindingsUpdated` state per change from now on.
    pub(crate) fn changes(&self) -> broadcast::Receiver<Arc<State>> {
        self.changes.subscribe()
    }

    fn record(&self, ids: &[&str]) -> Result<(), ConfigError> {
        let mut unique: Vec<&str> = Vec::new();
        for id in ids {
            if !unique.contains(id) {
                unique.push(id);
            }
        }
        write_atomically(
            &self.migrations,
            format!("{}\n", unique.join("\n")).as_bytes(),
        )
        .map_err(self.io_error("failed to record keybinding migrations"))
    }

    /// `syncDefaultKeybindingsOnStartup`: a folder without a file gets the
    /// default one; a file gets the defaults it lacks.
    fn sync(&self) -> Result<(), ConfigError> {
        let recorded = fs::read(&self.migrations).unwrap_or_default();
        let recorded = String::from_utf8_lossy(&recorded);
        let mut applied: Vec<&str> = recorded.split('\n').filter(|id| !id.is_empty()).collect();
        let late = || rules::late_ids().map(|id| -> &str { id });
        let Some(text) = self.text()? else {
            self.write(rules::DEFAULT_FILE)?;
            if !late().all(|id| applied.contains(&id)) {
                applied.extend(late());
                self.record(&applied)?;
            }
            return Ok(());
        };
        let found = loaded(&text);
        if !found.issues.is_empty() {
            tracing::warn!("not adding default keybindings to a file with issues");
            return Ok(());
        }
        let backfill = rules::backfill(&found.rules, &found.entries, &applied);
        if let Some(entries) = backfill.file {
            self.write_entries(entries)?;
        }
        if !backfill.settled.is_empty() {
            applied.extend(backfill.settled.into_iter().map(|id| -> &str { id }));
            self.record(&applied)?;
        }
        Ok(())
    }

    /// Brings the file up to date and reads it. A failure is only logged: the
    /// server starts without it.
    pub(crate) fn start(&self) {
        let _writing = lock(&self.writes);
        match self.sync().and_then(|()| self.reload()) {
            Ok(state) => *lock(&self.told) = Some(state),
            Err(error) => tracing::warn!(%error, "failed to start the keybindings"),
        }
    }

    /// After an edit beside the server: tells what changed, if anything did.
    pub(crate) fn revalidate(&self) {
        let _writing = lock(&self.writes);
        let before = lock(&self.told).clone();
        match self.reload() {
            Ok(state) if before.as_ref() != Some(&state) => self.tell(&state),
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "failed to read changed keybindings"),
        }
    }

    /// The entries a change rewrites.
    fn writable(&self) -> Result<Vec<Entry>, ConfigError> {
        let Some(text) = self.text()? else {
            return Ok(Vec::new());
        };
        let entries = entries(&text).map_err(|cause| {
            self.error(
                "expected JSON array",
                Some(("SchemaError", cause.to_owned())),
            )
        })?;
        Ok(entries
            .into_iter()
            .map(|value| Entry {
                rule: rule(&value).ok(),
                value,
            })
            .collect())
    }

    /// Takes the shortcuts of `theirs`, the text of another server's file, that
    /// somebody set there: none for a command, or on keys, that have one here.
    /// Nor one that came before: somebody removed it. Gives what became of each,
    /// and how many cannot be read (one for a file that is no list of them).
    ///
    /// # Errors
    ///
    /// When this file or that text cannot be read, or this file not written.
    pub(crate) fn take_in(
        &self,
        theirs: &str,
        came_before: impl Fn(&Rule) -> bool,
    ) -> Result<(Sorted<Rule>, usize), ConfigError> {
        let theirs = loaded(theirs);
        let _writing = lock(&self.writes);
        let file = self.writable()?;
        let (entries, sorted) = rules::take_in(file, &theirs.rules, came_before);
        if !sorted.taken.is_empty() {
            self.write_entries(entries)?;
            let state = self.reload()?;
            self.tell(&state);
        }
        Ok((sorted, theirs.issues.len()))
    }

    fn change(&self, edit: &Edit) -> Result<Arc<State>, ConfigError> {
        let _writing = lock(&self.writes);
        let file = self.writable()?;
        let entries = match edit {
            Edit::Upsert { rule, replace } => {
                rules::upsert(file, rule, replace.as_ref()).map_err(|rules::NoRoom| {
                    self.error(
                        "Not enough room to save this shortcut and its inherited shortcuts.",
                        None,
                    )
                })?
            }
            Edit::Remove(target) => rules::remove(file, target),
        };
        self.write_entries(entries)?;
        let state = self.reload()?;
        self.tell(&state);
        Ok(state)
    }

    /// `server.upsertKeybinding` or `server.removeKeybinding`, by `method`.
    ///
    /// # Errors
    ///
    /// `Die` for a payload that does not decode, `Fail` with upstream's
    /// `KeybindingsConfigError` otherwise.
    pub(crate) async fn call(
        self: &Arc<Self>,
        method: Method,
        payload: &Value,
    ) -> Result<Value, RpcError> {
        let schema_name = match method {
            Method::Upsert => "rpc:server.upsertKeybinding:payload",
            Method::Remove => "rpc:server.removeKeybinding:payload",
        };
        let input = schema::decode(schema_name, payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        let missing = || RpcError::Die("a rule without a key or a command".to_owned());
        let rule = Rule::from_decoded(&input).ok_or_else(missing)?;
        let edit = match method {
            Method::Upsert => Edit::Upsert {
                rule,
                replace: input.get("replace").and_then(Rule::from_decoded),
            },
            Method::Remove => Edit::Remove(rule),
        };
        let this = self.clone();
        // Runs to its end even when the caller leaves.
        let state = tokio::task::spawn_blocking(move || this.change(&edit))
            .await
            .map_err(|error| RpcError::Die(error.to_string()))?
            .map_err(|error| RpcError::Fail(error.wire()))?;
        Ok(Value::Object(answer(&state, &input)))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Method {
    Upsert,
    Remove,
}

enum Edit {
    Upsert { rule: Rule, replace: Option<Rule> },
    Remove(Rule),
}

/// Whether the client asked for only what differs from the defaults it has
/// (`overridesOnly` or `keybindingsOverridesOnly`, with its digest of them).
fn has_defaults(input: &Value, flag: &str) -> bool {
    input[flag] == true && input["keybindingsDefaultsDigest"] == DEFAULTS_DIGEST.trim()
}

/// `compactKeybindingsResult`.
fn answer(state: &State, input: &Value) -> Map<String, Value> {
    let mut answer = state.wire();
    if has_defaults(input, "overridesOnly")
        && let Some(overrides) = rules::overrides(&state.rules)
    {
        answer.insert("keybindings".to_owned(), resolved_wire(&overrides));
        answer.insert("overridesOnly".to_owned(), Value::Bool(true));
    }
    answer
}

fn updated(state: &State) -> Value {
    json!({ "version": 1, "type": "keybindingsUpdated", "payload": state.wire() })
}

/// Filled into `ConfigParts`: `keybindings`, `issues` and their changes.
pub(crate) struct KeybindingsPart<K>(pub K);

impl<K> ConfigPart for KeybindingsPart<K>
where
    K: Fn() -> Arc<Keybindings> + Send + Sync,
{
    fn current(&self, _session: &ClientSession, input: &Value) -> Map<String, Value> {
        if input["omitKeybindings"] == true {
            return Map::from_iter([
                ("keybindings".to_owned(), json!([])),
                ("issues".to_owned(), json!([])),
            ]);
        }
        (self.0)().state().wire()
    }

    fn refusal(&self, _session: &ClientSession, input: &Value) -> Option<RpcError> {
        if input["omitKeybindings"] == true {
            return None;
        }
        let error = (self.0)().readable().err()?;
        Some(RpcError::Fail(error.wire()))
    }

    fn events(&self, _session: &ClientSession, input: &Value) -> BoxStream<'static, Value> {
        if input["omitKeybindings"] == true {
            return Box::pin(stream::empty());
        }
        let changes = (self.0)().changes();
        Box::pin(stream::unfold(changes, |mut changes| async move {
            loop {
                match changes.recv().await {
                    Ok(state) => return Some((updated(&state), changes)),
                    // Each state is whole: the next one says it all.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return None,
                }
            }
        }))
    }

    fn compactor(
        &self,
        _session: &ClientSession,
        input: &Value,
    ) -> Option<Box<dyn ConfigCompactor>> {
        (input["omitKeybindings"] != true && has_defaults(input, "keybindingsOverridesOnly"))
            .then(|| Box::new(OverridesOnly) as Box<dyn ConfigCompactor>)
    }
}

/// The rules of `holder` as overrides of the defaults, when that says the same.
fn keep_overrides(holder: &mut Map<String, Value>) -> Option<()> {
    let sent = holder.get("keybindings")?.as_array()?;
    let resolved = sent
        .iter()
        .map(Resolved::from_wire)
        .collect::<Option<Vec<_>>>()?;
    let overrides = rules::overrides(&resolved)?;
    holder.insert("keybindings".to_owned(), resolved_wire(&overrides));
    Some(())
}

/// `keybindingsOverridesOnly` in the snapshot, `overridesOnly` in the events.
struct OverridesOnly;

impl ConfigCompactor for OverridesOnly {
    fn snapshot(&mut self, config: &mut Map<String, Value>) -> bool {
        let compacted = keep_overrides(config).is_some();
        if compacted {
            config.insert("keybindingsOverridesOnly".to_owned(), Value::Bool(true));
        }
        compacted
    }

    fn event(&mut self, mut event: Value) -> Value {
        if event["type"] == "keybindingsUpdated"
            && let Some(payload) = event["payload"].as_object_mut()
            && keep_overrides(payload).is_some()
        {
            payload.insert("overridesOnly".to_owned(), Value::Bool(true));
        }
        event
    }
}
