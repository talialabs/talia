//! The one place through which everything passes that a scripted server is asked, and every
//! answer a test or a scene makes up for it. Scripted answers hide a request no server has: the
//! button does nothing for a person and the test is green.
//!
//! Debug builds only, so nothing of it is in the shipped app. The names are read from
//! `crates/talia-contracts` when a test runs; nothing is copied here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::browser_files::Job;
use talia_native_client::{Action, Event, News, Refusal};

/// A request the scripted server was sent. `name` is a method of the RPC or, from a `/`, the
/// path of an HTTP route; `payload` is what goes with it.
fn request(name: &str, payload: &Value) {
    crate::wire_contract::request(name, payload);
    assert!(
        has(name),
        "the app asks for `{name}`, which the server does not have"
    );
}

/// An answer a test or a scene made up for the request `name` with `payload`. A stream says this
/// once for each value, and for the refusal it ends with.
fn answer(name: &str, payload: &Value, answer: Result<&Value, &Refusal>) {
    let _ = payload;
    crate::wire_contract::answer(name, answer);
}

/// The repository: where this was compiled, or, for a program that GitHub built, the checkout it is
/// started in. Without either no scene can be drawn.
fn repository() -> PathBuf {
    let compiled = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    if compiled.join("crates/talia-contracts").is_dir() {
        return compiled;
    }
    std::env::current_dir().unwrap_or_default()
}

fn has(name: &str) -> bool {
    const ADDED: &str = include_str!("../../../../crates/talia-contracts/src/lib.rs");
    if name.starts_with('/') {
        return served(name);
    }
    static METHODS: OnceLock<Vec<String>> = OnceLock::new();
    let methods = METHODS.get_or_init(|| {
        let path = repository().join("crates/talia-contracts/schema/rpc.json");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let schema: Value = serde_json::from_str(&text).unwrap_or_default();
        let mut methods: Vec<String> = (schema["methods"].as_array().into_iter().flatten())
            .filter_map(|one| one["method"].as_str().map(str::to_owned))
            .collect();
        assert!(
            !methods.is_empty(),
            "no methods in {}: start a program that GitHub built in a checkout of talia",
            path.display()
        );
        // Those that talia has besides (`ADDED_METHODS`).
        let named = ADDED.split("method: \"").skip(1);
        methods.extend(named.filter_map(|rest| rest.split('"').next().map(str::to_owned)));
        methods
    });
    methods.iter().any(|one| one == name)
}

/// Whether the server has a route for `path`. A `{…}` on either side stands for any one part, a
/// `{*…}` of the server's and a route of the server's that ends in `/` for all that follows, and a
/// path of the app's that ends in `/` for any route below it.
fn served(path: &str) -> bool {
    static ROUTES: OnceLock<Vec<String>> = OnceLock::new();
    let routes = ROUTES.get_or_init(|| {
        let mut routes = Vec::new();
        // Only of crates that serve: others write the paths of servers they ask.
        let crates = repository().join("crates");
        for entry in std::fs::read_dir(crates).into_iter().flatten().flatten() {
            let manifest = std::fs::read_to_string(entry.path().join("Cargo.toml"));
            let manifest = manifest.unwrap_or_default();
            let used = manifest
                .split("[dev-dependencies]")
                .next()
                .unwrap_or(&manifest);
            if used.lines().any(|line| line.starts_with("axum")) {
                for source in sources(&entry.path().join("src")) {
                    routes.extend(paths_in(&source));
                }
            }
        }
        assert!(
            !routes.is_empty(),
            "no routes in the server's sources: start a program that GitHub built in a checkout of talia"
        );
        routes
    });
    let path = path.split('?').next().unwrap_or(path);
    routes.iter().any(|route| matches(path, route)) || behind_the_hub(path)
}

/// Paths of a device hub, which the server passes on if its proxy lists them: each part of
/// `path` must be a word of that list.
fn behind_the_hub(path: &str) -> bool {
    const PROXY: &str = include_str!("../../../../crates/talia-devices/src/proxy.rs");
    let words: Vec<&str> =
        (PROXY.split(|one: char| !(one.is_alphanumeric() || one == '-'))).collect();
    path.strip_prefix("/api/").is_some_and(|rest| {
        let listed = |part| words.contains(&part);
        !rest.starts_with("auth") && rest.split('/').all(listed)
    })
}

fn matches(path: &str, route: &str) -> bool {
    let any = |part: &str| part.contains('{');
    let mut asked = path.split('/');
    for (at, served) in route.split('/').enumerate() {
        // `/api/assets/` and what is signed after it.
        let below = at > 0 && served.is_empty() && route.matches('/').count() > 2;
        if served.starts_with("{*") || below {
            return asked.next().is_some();
        }
        match asked.next() {
            Some("") if path.ends_with('/') => return true,
            Some(part) if any(served) || any(part) || part == served => {}
            _ => return false,
        }
    }
    matches!(asked.next(), None | Some(""))
}

/// The text of every Rust file under `folder`, tests left out.
fn sources(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if name != "tests" {
                    folders.push(path);
                }
            } else if name != "tests.rs" && path.extension().is_some_and(|end| end == "rs") {
                found.extend(std::fs::read_to_string(path));
            }
        }
    }
    found
}

/// The paths written in a source, without comments and what follows its tests.
fn paths_in(source: &str) -> Vec<String> {
    let code = source.split("#[cfg(test)]").next().unwrap_or(source);
    let code: Vec<&str> = (code.lines())
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect();
    let code = code.join("\n");
    // `let base = "/api/…"; … "{base}/more"`
    let base = (code.split("let base = \"").nth(1)).and_then(|rest| rest.split('"').next());
    let starts = ["/api/", "/ws", "/oauth", "/.well-known"];
    (code.split('"'))
        .map(|text| match (text.strip_prefix("{base}"), base) {
            (Some(rest), Some(base)) => format!("{base}{rest}"),
            _ => text.to_owned(),
        })
        .filter(|text| starts.iter().any(|start| text.starts_with(start)))
        .filter(|text| !text.contains(char::is_whitespace))
        .collect()
}

/// What one screen's scripted server was asked, so that an answer is known by its request.
#[derive(Default)]
pub(crate) struct Asked {
    calls: HashMap<u64, (&'static str, Value)>,
    streams: HashMap<u64, (&'static str, Value)>,
}

impl Asked {
    pub(crate) fn sent(&mut self, action: &Action) {
        let (asked, number, name, payload) = match action {
            Action::Call { number, call } => (&mut self.calls, number, call.method, &call.payload),
            Action::Follow { number, follow } => {
                (&mut self.streams, number, follow.method, &follow.payload)
            }
            Action::Access { ask, .. } => return request(ask.path(), &Value::Null),
            Action::Upload { path, .. }
            | Action::Fetch {
                source: Source::Path(path) | Source::Sized { path, .. } | Source::Own(path),
                ..
            }
            | Action::BrowserFile {
                job:
                    Job::Download { path, .. } | Job::Served { path, .. } | Job::Upload { path, .. },
                ..
            } => return request(path, &Value::Null),
            _ => return,
        };
        request(name, payload);
        asked.insert(*number, (name, payload.clone()));
    }

    pub(crate) fn heard(&self, event: &Event) {
        match event {
            Event::Answered { number, answer: it } => {
                if let Some((name, payload)) = self.calls.get(number) {
                    answer(name, payload, it.as_ref());
                }
            }
            Event::Streamed { number, news } => {
                let Some((name, payload)) = self.streams.get(number) else {
                    return;
                };
                match news {
                    News::Values(values) => {
                        for value in values {
                            answer(name, payload, Ok(value));
                        }
                    }
                    News::Ended(Some(refusal)) => answer(name, payload, Err(refusal)),
                    News::Ended(None) | News::Again => {}
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The routes the client writes itself, such as those of dictation, never pass a scripted
    /// server: they are read from its sources.
    #[test]
    fn every_route_written_in_the_app_is_one_the_server_has() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let written: Vec<String> = [crates.join("client/src"), crates.join("app/src")]
            .iter()
            .flat_map(|folder| sources(folder))
            .flat_map(|source| paths_in(&source))
            .collect();
        assert!(written.len() > 20, "the app's routes were not found");
        let unknown: Vec<&String> = written.iter().filter(|path| !served(path)).collect();
        assert!(unknown.is_empty(), "no such route: {unknown:?}");
    }

    #[test]
    fn a_name_the_server_does_not_have_is_found() {
        assert!(has("orchestration.dispatchCommand"));
        assert!(has("agentSessions.importChosen"));
        assert!(!has("orchestration.dispatch"));
        assert!(has("/api/auth/session"));
        assert!(!has("/api/auth/sessions"));
        assert!(!has("/api/auth"));
        assert!(has("/api/event-log/events"));
        assert!(!has("/api/folds"));
        assert!(has("/api/assets/signed/a.png"));
    }
}
