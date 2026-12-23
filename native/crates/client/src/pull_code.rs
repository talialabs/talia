//! The Code tab of a pull request's page (`PullRequestCodeTab`): its diff in the pages the host
//! sends it in, the commits it can be read by, the files that are marked as viewed, which files
//! start folded, and which are tests. `tests/upstream/pull_code.mjs` records the web app's
//! answers.

pub mod comments;
pub mod context;
pub mod link;
pub mod order;

use std::collections::{HashMap, HashSet};

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::lenient;
use crate::time::millis;

/// The one read of a pull request that the socket does not have: a patch is large.
pub const DIFF: &str = "/api/pull-requests/diff";
pub const FILES_VIEWED: &str = "pullRequests.filesViewed";
pub const SET_FILES_VIEWED: &str = "pullRequests.setFilesViewed";
/// `MAX_FILES_VIEWED_PRESSES`.
pub const PRESSES: usize = 500;

/// What [`DIFF`] answers: one page of the diff (`PullRequestDiffResult`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Page {
    pub patch: String,
    /// Something within this page was left out.
    pub truncated: bool,
    pub next_cursor: Option<String>,
    #[serde(deserialize_with = "lenient::rows")]
    pub omitted_file_stats: Vec<Omitted>,
    #[serde(deserialize_with = "lenient::or_default")]
    pub withheld_files_readable: bool,
}

/// A file whose patch the host kept back.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Omitted {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

/// The payload of [`DIFF`] (`PullRequestDiffInput`).
#[must_use]
pub fn diff_payload(
    reference: &Value,
    cursor: Option<&str>,
    commit: Option<&str>,
    path: Option<&str>,
) -> Value {
    let mut payload = reference.clone();
    for (key, value) in [("cursor", cursor), ("commit", commit), ("path", path)] {
        if let Some(value) = value {
            payload[key] = value.into();
        }
    }
    payload
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Commit {
    pub oid: String,
    pub message_headline: String,
    pub committed_date: String,
    pub changed_files: Option<u64>,
}

/// The commits of an answer of `pullRequests.activity` as the list of scopes has them: GitHub
/// lists them oldest first, in the order of the branch.
#[must_use]
pub fn commits(provider: &str, activity: &Value) -> Vec<Commit> {
    let mut commits: Vec<Commit> = { activity.get("commits") }
        .and_then(|commits| lenient::rows(commits).ok())
        .unwrap_or_default();
    if provider == "github" {
        commits.reverse();
    } else {
        commits.sort_by_key(|commit| std::cmp::Reverse(millis(&commit.committed_date)));
    }
    commits
}

/// Each file's version in a patch, as its `index old..new` line says it.
#[must_use]
pub fn revisions(patch: &str) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let mut path: Option<&str> = None;
    let mut revision: Option<&str> = None;
    let mut keep = |path: &mut Option<&str>, revision: &mut Option<&str>| {
        if let (Some(path), Some(revision)) = (path.take(), revision.take())
            && revision.bytes().any(|byte| byte != b'0')
        {
            found.insert(path.to_owned(), revision.to_owned());
        }
    };
    let mut header = false;
    for line in patch.lines() {
        if let Some(names) = line.strip_prefix("diff --git ") {
            keep(&mut path, &mut revision);
            path = names.rsplit_once(" b/").map(|(_, new)| new);
            header = true;
        } else if line.starts_with("@@") {
            header = false;
        } else if header && let Some(rest) = line.strip_prefix("index ") {
            let new = rest.split_once("..").map(|(_, new)| new);
            revision = new.and_then(|new| new.split(' ').next());
        }
    }
    keep(&mut path, &mut revision);
    found
}

/// Whether the path names a test or what tests are made of (`isTestChangedFile`).
#[must_use]
pub fn is_test(path: &str) -> bool {
    struct Patterns {
        generated: Regex,
        mocks: Regex,
        tests: Regex,
        classes: Regex,
    }
    static PATTERNS: std::sync::OnceLock<Option<Patterns>> = std::sync::OnceLock::new();
    let build = || {
        Some(Patterns {
            generated: Regex::new(
                r"(?i)(^zz_generated\.|\.generated\.|\.gen\.|\.(g|freezed)\.dart$|\.designer\.cs$|\.g(\.i)?\.cs$|\.pb\.(gw\.)?go$|\.(pb|grpc)\.swift$|\.pb(grpc|enum|json|server)?\.dart$|_pb2(_grpc)?\.pyi?$|_pb\.(js|ts|d\.ts)$|\.pb\.(cc|h)$|\.min\.(js|css)$|\.([cm]?js|jsx|d\.[cm]?ts|css)\.map$)",
            )
            .ok()?,
            mocks: Regex::new(
                r"(?i:\.snap$|\.(mocks?|fixtures?|stubs?|fakes?)\.[^.]+$)|^([Mm]ocks?|[Ff]ixtures?|[Ss]tubs?|[Ff]akes?)([-_.A-Z]|$)",
            )
            .ok()?,
            tests: Regex::new(
                r"(?i)(\.(test|spec|e2e|eval|stories)\.[^.]+$|\.(test|spec)-d\.[cm]?[jt]sx?$|\.cy\.[cm]?[jt]sx?$|_(tests?|spec)\.[^.]+$|^test_.+\.py$|^tests\.py$|^conftest\.py$|^(vitest|jest)\.setup\.[^.]+$)|^(test|spec)\.([cm]?[jt]s|[jt]sx)$",
            )
            .ok()?,
            classes: Regex::new(r"(Tests?|Spec)\.(java|kt|kts|scala|groovy|cs|php|swift|m)$")
                .ok()?,
        })
    };
    let Some(patterns) = PATTERNS.get_or_init(build) else {
        return false;
    };
    let mut segments: Vec<&str> = path.split('/').collect();
    let name = segments.pop().unwrap_or_default();
    let folders: Vec<String> = segments.iter().map(|one| one.to_lowercase()).collect();
    let within = |set: &[&str]| folders.iter().any(|one| set.contains(&one.as_str()));
    let lock = GENERATED_FILES.contains(&name.to_lowercase().as_str());
    if lock
        || patterns.generated.is_match(name)
        || within(&["__generated__", "_generated", "generated"])
    {
        return false;
    }
    patterns.mocks.is_match(name)
        || within(&[
            "__fixtures__",
            "__mocks__",
            "__snapshots__",
            "fakes",
            "fixture",
            "fixtures",
            "mock",
            "mocks",
            "stubs",
            "testdata",
        ])
        || patterns.tests.is_match(name)
        || patterns.classes.is_match(name)
        || within(&[
            "__tests__",
            "__test__",
            "cypress",
            "e2e",
            "evals",
            "spec",
            "specs",
            "test",
            "tests",
        ])
}

const GENERATED_FILES: [&str; 26] = [
    ".terraform.lock.hcl",
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "composer.lock",
    "deno.lock",
    "flake.lock",
    "gemfile.lock",
    "go.sum",
    "go.work.sum",
    "gradle.lockfile",
    "mix.lock",
    "module.bazel.lock",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "package.resolved",
    "packages.lock.json",
    "pdm.lock",
    "pipfile.lock",
    "pixi.lock",
    "pnpm-lock.yaml",
    "podfile.lock",
    "poetry.lock",
    "pubspec.lock",
    "uv.lock",
    "yarn.lock",
];

/// Which files are folded (`pullRequestDiffFold.ts`): what the reader did to each, else what was
/// done to all of them, else whether it is marked as viewed. Tests keep their own, so folding all
/// while they are hidden leaves them as they were.
#[derive(Clone, Debug, Default)]
pub struct Folds {
    source: Group,
    test: Group,
}

#[derive(Clone, Debug, Default)]
struct Group {
    all: Option<bool>,
    chosen: HashMap<String, bool>,
}

impl Folds {
    fn group(&self, test: bool) -> &Group {
        if test { &self.test } else { &self.source }
    }

    /// `folded_by_default`: the setting that diffs start folded.
    #[must_use]
    pub fn folded(&self, file: &str, test: bool, viewed: bool, folded_by_default: bool) -> bool {
        let group = self.group(test);
        let all = group.all.or(folded_by_default.then_some(true));
        { group.chosen.get(file).copied() }.unwrap_or_else(|| all.unwrap_or(viewed))
    }

    /// Whether all, or the setting, decides over the viewed mark.
    #[must_use]
    pub fn decided(&self, test: bool, folded_by_default: bool) -> bool {
        self.group(test).all.is_some() || folded_by_default
    }

    pub fn choose(&mut self, file: &str, test: bool, folded: Option<bool>) {
        let group = if test {
            &mut self.test
        } else {
            &mut self.source
        };
        match folded {
            Some(folded) => group.chosen.insert(file.to_owned(), folded),
            None => group.chosen.remove(file),
        };
    }

    /// Folds or unfolds all. `hidden_tests`: tests are hidden, and these are the ones that are
    /// shown all the same.
    pub fn all(&mut self, folded: bool, hidden_tests: Option<&[String]>) {
        let group = Group {
            all: Some(folded),
            chosen: HashMap::new(),
        };
        self.source = group.clone();
        match hidden_tests {
            None => self.test = group,
            Some(shown) => {
                for file in shown {
                    self.choose(file, true, Some(folded));
                }
            }
        }
    }
}

/// One press of a "viewed" box that has not been answered for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Press {
    pub path: String,
    pub viewed: bool,
    pub revision: Option<String>,
}

/// The "viewed" marks of one pull request: what the host last said, and the presses that stand
/// over it until a read could have seen them (`filesViewedStore.ts`). One write is under way at
/// a time, so two presses of a box cannot arrive the other way round.
#[derive(Clone, Debug, Default)]
pub struct Viewed {
    states: Option<HashMap<String, String>>,
    pub truncated: bool,
    /// Presses that stand over the read.
    overlay: HashMap<String, bool>,
    queued: Vec<Press>,
    sending: Vec<Press>,
    /// Written, and to be given up once a read asked after that answers.
    written: HashSet<String>,
    reads: u64,
    /// The number of the first read that can have seen what was written.
    since: u64,
}

impl Viewed {
    #[must_use]
    pub fn is_viewed(&self, path: &str) -> bool {
        self.overlay.get(path).copied().unwrap_or_else(|| {
            let states = self.states.as_ref();
            states.is_some_and(|states| states.get(path).is_some_and(|one| one == "viewed"))
        })
    }

    /// Marked, and pushed to since.
    #[must_use]
    pub fn is_stale(&self, path: &str) -> bool {
        let states = self.states.as_ref();
        !self.overlay.contains_key(path)
            && states.is_some_and(|states| states.get(path).is_some_and(|one| one == "dismissed"))
    }

    /// Of all the host's files (`countViewedFiles`).
    #[must_use]
    pub fn count(&self) -> usize {
        let states = self.states.iter().flatten();
        let held = states
            .filter(|(path, state)| {
                self.overlay
                    .get(*path)
                    .copied()
                    .unwrap_or(*state == "viewed")
            })
            .count();
        let new = { self.overlay.iter() }
            .filter(|(path, viewed)| {
                **viewed && !{ self.states.as_ref() }.is_some_and(|s| s.contains_key(*path))
            })
            .count();
        held + new
    }

    pub fn press(&mut self, path: &str, viewed: bool, revision: Option<String>) {
        self.overlay.insert(path.to_owned(), viewed);
        self.written.remove(path);
        self.queued.retain(|one| one.path != path);
        self.queued.push(Press {
            path: path.to_owned(),
            viewed,
            revision,
        });
    }

    /// What is to be written now: nothing while a write is under way.
    pub fn take(&mut self) -> Option<Vec<Press>> {
        if !self.sending.is_empty() || self.queued.is_empty() {
            return None;
        }
        let rest = self.queued.split_off(self.queued.len().min(PRESSES));
        self.sending = std::mem::replace(&mut self.queued, rest);
        Some(self.sending.clone())
    }

    /// The write was answered. A refused one takes its presses back.
    pub fn wrote(&mut self, taken: bool) {
        for press in std::mem::take(&mut self.sending) {
            if self.queued.iter().any(|one| one.path == press.path) {
                continue;
            }
            if taken {
                self.written.insert(press.path);
            } else {
                self.overlay.remove(&press.path);
            }
        }
        self.since = self.reads + 1;
    }

    /// The number of a read that is being asked.
    pub fn read_asked(&mut self) -> u64 {
        self.reads += 1;
        self.reads
    }

    /// Takes a read's answer in. An answer older than the newest one asked is dropped.
    pub fn read(&mut self, number: u64, answer: &Value) -> bool {
        #[derive(Deserialize)]
        struct File {
            path: String,
            state: String,
        }
        if number != self.reads {
            return true;
        }
        let Some(files) = answer
            .get("files")
            .and_then(|files| lenient::rows::<_, File>(files).ok())
        else {
            return false;
        };
        let states: HashMap<String, String> = { files.into_iter() }
            .map(|file| (file.path, file.state))
            .collect();
        self.truncated = answer["truncated"] == json!(true);
        let pending: HashSet<&str> = { self.queued.iter().chain(&self.sending) }
            .map(|one| one.path.as_str())
            .collect();
        let settled = number >= self.since;
        let written = &self.written;
        self.overlay.retain(|path, pressed| {
            pending.contains(path.as_str())
                || !(settled && written.contains(path)
                    || states.get(path).is_some_and(|one| one == "viewed") == *pressed)
        });
        let overlay = &self.overlay;
        self.written.retain(|path| overlay.contains_key(path));
        self.states = Some(states);
        true
    }

    /// Whether the host has answered a read.
    #[must_use]
    pub fn is_read(&self) -> bool {
        self.states.is_some()
    }
}

/// The payload of `pullRequests.setFilesViewed`.
#[must_use]
pub fn set_payload(reference: &Value, presses: &[Press]) -> Value {
    let files: Vec<Value> = { presses.iter() }
        .map(|press| {
            let mut file = json!({"path": press.path, "viewed": press.viewed});
            if let Some(revision) = &press.revision {
                file["revision"] = revision.as_str().into();
            }
            file
        })
        .collect();
    let mut payload = reference.clone();
    payload["files"] = files.into();
    payload
}

/// What is said of a diff that could not be read (`describePullRequestDiffError`): a title and
/// what follows it.
#[must_use]
pub fn error_words(error: &str, provider: &str, term: &str) -> (String, String) {
    let limited = Regex::new(r"(?i)\brate limit\b|\brate[-_]limited\b|\btoo many requests\b")
        .is_ok_and(|pattern| pattern.is_match(error));
    if limited {
        (
            format!("{provider} rate limit reached"),
            format!(
                "{provider} is temporarily limiting requests, so this diff couldn't be loaded. \
                 Try again after the limit resets, or view the changes on {provider}."
            ),
        )
    } else {
        (
            "Couldn't load the changes".to_owned(),
            format!(
                "The environment couldn't load this {term}'s diff. Try again, or view the \
                 changes on {provider}."
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::order::{File, Side, review_order};
    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/expected/pull_code.json"))
            .expect("the recorded answers")
    }

    fn side(value: &Value) -> Side<'_> {
        let list = |key: &str| value[key].as_array().expect("a list").iter();
        Side {
            lines: list("lines").filter_map(Value::as_str).collect(),
            hunks: list("hunks")
                .filter_map(Value::as_u64)
                .map(|at| at as usize)
                .collect(),
        }
    }

    #[test]
    fn the_files_are_in_the_web_apps_order() {
        for case in expected()["orders"].as_array().expect("cases") {
            let files: Vec<File<'_>> = { case["files"].as_array().expect("files").iter() }
                .map(|file| File {
                    path: file["path"].as_str().expect("a path"),
                    added: side(&file["added"]),
                    removed: side(&file["removed"]),
                })
                .collect();
            let ordered: Vec<usize> = Vec::deserialize(&case["ordered"]).expect("an order");
            let paths =
                |order: &[usize]| order.iter().map(|&at| files[at].path).collect::<Vec<_>>();
            assert_eq!(paths(&review_order(&files)), paths(&ordered), "{case}");
        }
    }

    #[test]
    fn tests_are_told_as_the_web_app_tells_them() {
        for case in expected()["tests"].as_array().expect("cases") {
            let path = case["path"].as_str().expect("a path");
            assert_eq!(json!(is_test(path)), case["test"], "{path}");
        }
    }

    #[test]
    fn files_fold_as_in_the_web_app() {
        for case in expected()["folds"].as_array().expect("cases") {
            let mut folds = Folds::default();
            for step in case.as_array().expect("steps") {
                if let Some(folded) = step["all"].as_bool() {
                    let hidden = step["hidden"].as_array().map(|list| {
                        { list.iter() }
                            .filter_map(|one| one.as_str().map(str::to_owned))
                            .collect::<Vec<_>>()
                    });
                    folds.all(folded, hidden.as_deref());
                } else {
                    let test = step["test"] == json!(true);
                    let file = step["file"].as_str().expect("a file");
                    folds.choose(file, test, step["folded"].as_bool());
                }
                let mut seen = Vec::new();
                for (file, test) in [("a", false), ("b", false), ("c", true)] {
                    for marked in [false, true] {
                        for by_default in [false, true] {
                            seen.push(folds.folded(file, test, marked, by_default));
                        }
                    }
                }
                assert_eq!(json!(seen), step["folded_now"], "{case}");
            }
        }
    }

    #[test]
    fn viewed_files_are_counted_as_in_the_web_app() {
        for case in expected()["counts"].as_array().expect("cases") {
            let states: Vec<(String, String)> = Vec::deserialize(&case["states"]).expect("states");
            let overlay: Vec<(String, bool)> = Vec::deserialize(&case["overlay"]).expect("overlay");
            let viewed = Viewed {
                states: Some(states.into_iter().collect()),
                overlay: overlay.into_iter().collect(),
                ..Viewed::default()
            };
            assert_eq!(json!(viewed.count()), case["count"], "{case}");
        }
    }

    fn answer(files: &[(&str, &str)]) -> Value {
        let files: Vec<Value> = { files.iter() }
            .map(|(path, state)| json!({"path": path, "state": state}))
            .collect();
        json!({"files": files, "truncated": false})
    }

    #[test]
    fn a_press_stands_until_a_read_has_seen_it_and_a_refused_one_is_taken_back() {
        let mut viewed = Viewed::default();
        let first = viewed.read_asked();
        assert!(viewed.read(first, &answer(&[("a", "dismissed")])));
        assert!(viewed.is_stale("a"));
        viewed.press("a", true, Some("1f".to_owned()));
        assert!(viewed.is_viewed("a") && !viewed.is_stale("a"));
        let sent = viewed.take().expect("one press");
        assert_eq!(
            set_payload(&json!({"number": 1}), &sent),
            json!({"number": 1, "files": [{"path": "a", "viewed": true, "revision": "1f"}]})
        );
        // Pressed again while the first is on its way: it waits for it.
        viewed.press("a", false, None);
        assert_eq!(viewed.take(), None);
        viewed.wrote(true);
        assert!(!viewed.is_viewed("a"));
        assert_eq!(viewed.take().map(|presses| presses.len()), Some(1));
        viewed.wrote(true);
        // A read asked before the write answered does not give the press up.
        let second = viewed.read_asked();
        assert!(viewed.read(second, &answer(&[("a", "dismissed")])));
        // Pushed to between the write and this read: what the host says stands.
        assert!(!viewed.is_viewed("a") && viewed.is_stale("a"));
        viewed.press("b", true, None);
        viewed.take();
        viewed.wrote(false);
        assert!(!viewed.is_viewed("b"));
    }

    #[test]
    fn a_patch_says_each_files_version() {
        let patch = "diff --git a/x y b/x y\nindex 111..222 100644\n--- a/x y\n+++ b/x y\n\
                     @@ -1 +1 @@\n-index 9..8\n+a\ndiff --git a/gone b/gone\n\
                     deleted file mode 100644\nindex 333..000\n";
        assert_eq!(
            revisions(patch),
            HashMap::from([("x y".to_owned(), "222".to_owned())])
        );
    }
}
