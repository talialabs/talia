//! `<state>/reports`: one file a report, and the switch for agents.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;

use crate::{
    Circumstances, Draft, FiledBy, Held, Issue, Refusal, issue, private_names, scrub, written,
};

/// What the reporter is told of a report that was kept.
pub const KEPT: &str = "Kept in a folder on this machine. Nothing was sent.";

/// Reports agents may file in an hour; a repeat counts too.
const AGENTS_PER_HOUR: usize = 10;
/// Reports the folder holds. Nobody deletes one but its user.
const MOST: usize = 500;
const HOUR: i64 = 3_600_000;
/// Reports that become public issues in a day, however often somebody presses.
pub const SENT_PER_DAY: usize = 5;
/// Issues from the app's report box in a day. A person presses for each, and no
/// day of the agent that repairs them has more.
pub const BOXED_PER_DAY: usize = 20;
/// No report is this large; another file is not read whole.
const LARGEST: u64 = 64 * 1024;
/// Two reports of one place are the same fault from this share of common words.
const SAME: f64 = 0.6;
const FEWEST_WORDS: usize = 3;

/// The folder of a server's data. Its methods read and write files: call them
/// off the async threads.
#[derive(Clone, Debug)]
pub struct Folder(PathBuf);

/// Every report, newest first, and how many files were none.
#[derive(Debug, Default)]
pub struct Listed {
    pub reports: Vec<Map<String, Value>>,
    pub unreadable: usize,
}

impl Folder {
    pub fn of(state_dir: &Path) -> Self {
        Self(state_dir.join("reports"))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    fn switched_off(&self) -> PathBuf {
        self.0.join("agents-may-not-report")
    }

    /// Whether agents are offered the tool: always, until a person switches it
    /// off. What cannot be looked at counts as switched off.
    pub fn offered_to_agents(&self) -> bool {
        matches!(self.switched_off().try_exists(), Ok(false))
    }

    pub fn offer_to_agents(&self, on: bool) -> std::io::Result<()> {
        if !on {
            self.create()?;
            return private_file(
                &self.switched_off(),
                OpenOptions::new().create(true).write(true),
            )
            .map(drop);
        }
        match fs::remove_file(self.switched_off()) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn create(&self) -> std::io::Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)
    }

    /// Keeps a report, or counts one more for the open report of the same
    /// fault. Answers what the reporter is told.
    pub fn file(&self, draft: &Draft, around: &Circumstances) -> Result<Value, Refusal> {
        let mut report = written(draft, around)?;
        let private = private_names(around);
        let public = issue(&report, &private);
        let _turn = self.turn()?;
        let known = self.list()?.reports;
        if around.filed_by == FiledBy::Agent {
            let since = around.now.checked_add_millis(-HOUR);
            let since = since.unwrap_or(around.now).format_iso();
            let times = known
                .iter()
                .filter_map(|it| it.get("byAgentsAt")?.as_array());
            let recent = times.flatten().filter_map(Value::as_str);
            if recent.filter(|at| *at > since.as_str()).count() >= AGENTS_PER_HOUR {
                return Err(Refusal::Invalid(format!(
                    "Agents already filed {AGENTS_PER_HOUR} reports here in the last hour; this one was not kept."
                )));
            }
        }
        if let Some(mut same) = known.iter().find(|it| is_same(it, &report)).cloned() {
            let seen = same.get("seen").and_then(Value::as_u64).unwrap_or(1);
            same.insert("seen".to_owned(), json!(seen.saturating_add(1)));
            same.insert("lastSeenAt".to_owned(), report["lastSeenAt"].clone());
            same.insert("lastVersion".to_owned(), report["version"].clone());
            note_agent(&mut same, around);
            // Said anew so that it can be public, it takes the place of what
            // could not.
            if public.is_ok() && !same.contains_key("sentAt") && issue(&same, &private).is_err() {
                for key in ["expected", "actual", "steps", "version", "system", "agent"] {
                    same.insert(key.to_owned(), report[key].clone());
                }
            }
            self.write(&same)?;
            // In this reporter's words: the other's may come from another project.
            report.insert("id".to_owned(), same["id"].clone());
            report.insert("seen".to_owned(), same["seen"].clone());
            if let Some(issue) = same.get("issue") {
                report.insert("issue".to_owned(), issue.clone());
            }
            return Ok(answer("known", &report, &public));
        }
        if known.len() >= MOST {
            return Err(Refusal::Invalid(format!(
                "The folder holds {MOST} reports already; this one was not kept."
            )));
        }
        note_agent(&mut report, around);
        self.write(&report)?;
        Ok(answer("kept", &report, &public))
    }

    /// Held while a report is changed: the server and the command are two
    /// programs.
    fn turn(&self) -> std::io::Result<File> {
        self.create()?;
        let turn = private_file(
            &self.0.join(".turn"),
            OpenOptions::new().create(true).truncate(false).write(true),
        )?;
        turn.lock()?;
        Ok(turn)
    }

    /// Notes that a report is about to be sent, before it is: one that may have
    /// arrived is never sent twice. Refused above the day's number.
    pub fn begin_sending(&self, id: &str, now: DateTimeUtc) -> Result<(), Refusal> {
        let no = |why: &str| Err(Refusal::Invalid(why.to_owned()));
        let _turn = self.turn()?;
        let known = self.list()?.reports;
        if sent_lately(&known, now) >= SENT_PER_DAY {
            return Err(Refusal::Invalid(format!(
                "{SENT_PER_DAY} reports were sent in the last day already. This one can be sent tomorrow."
            )));
        }
        let report = known.into_iter().find(|it| it["id"].as_str() == Some(id));
        let Some(mut report) = report else {
            return no("There is no such report.");
        };
        if report.contains_key("issue") {
            return no("This report is on GitHub already.");
        }
        if report.contains_key("sentAt") {
            return no(
                "This report was sent before and GitHub did not say whether it took it. Look there first.",
            );
        }
        report.insert("sentAt".to_owned(), json!(now.format_iso()));
        self.write(&report)
    }

    /// The address of the issue a report became, or `None` when GitHub surely
    /// has none.
    pub fn end_sending(&self, id: &str, issue: Option<&str>) -> Result<(), Refusal> {
        let _turn = self.turn()?;
        let known = self.list()?.reports;
        let report = known.into_iter().find(|it| it["id"].as_str() == Some(id));
        let Some(mut report) = report else {
            return Err(Refusal::Invalid("There is no such report.".to_owned()));
        };
        match issue {
            Some(issue) => report.insert("issue".to_owned(), json!(issue)),
            None => report.shift_remove("sentAt"),
        };
        self.write(&report)
    }

    /// What became of the issue `id` of the app's report box: when it was sent
    /// and where it is, as far as either is known.
    pub fn boxed(&self, id: &str) -> std::io::Result<Option<Map<String, Value>>> {
        if !is_id(id) {
            return Ok(None);
        }
        let read = fs::read_to_string(self.boxes().join(format!("{id}.json")));
        match read {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            read => match talia_json::from_str(&read?) {
                Ok(Value::Object(noted)) => Ok(Some(noted)),
                // Something was noted, so it may have been sent.
                _ => Ok(Some(Map::new())),
            },
        }
    }

    fn boxes(&self) -> PathBuf {
        self.0.join("box")
    }

    /// Notes that this issue is about to be filed, before it is: one that may
    /// have arrived is never filed twice.
    pub fn begin_box(&self, id: &str, now: DateTimeUtc) -> Result<(), Refusal> {
        let no = |why: String| Err(Refusal::Invalid(why));
        if !is_id(id) {
            return no("There is no such report.".to_owned());
        }
        let _turn = self.turn()?;
        if let Some(noted) = self.boxed(id)? {
            return no(match noted.contains_key("issue") {
                true => "This is on GitHub already.".to_owned(),
                false => "This was sent before and GitHub did not say whether it took it. Look there first.".to_owned(),
            });
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(self.boxes())?;
        let mut noted = Vec::new();
        for entry in fs::read_dir(self.boxes())? {
            let name = entry?.file_name();
            if let Some(id) = name.to_str().and_then(|it| it.strip_suffix(".json")) {
                noted.extend(self.boxed(id)?);
            }
        }
        if sent_lately(&noted, now) >= BOXED_PER_DAY {
            return no(format!(
                "{BOXED_PER_DAY} issues were filed in the last day already. This one can be filed tomorrow."
            ));
        }
        let mut one = Map::new();
        one.insert("sentAt".to_owned(), json!(now.format_iso()));
        self.note_box(id, &one)
    }

    /// The address of the issue, or `None` when GitHub surely has none.
    pub fn end_box(&self, id: &str, issue: Option<&str>) -> Result<(), Refusal> {
        let _turn = self.turn()?;
        let Some(mut noted) = self.boxed(id)? else {
            return Err(Refusal::Invalid("There is no such report.".to_owned()));
        };
        let Some(issue) = issue else {
            return Ok(fs::remove_file(self.boxes().join(format!("{id}.json")))?);
        };
        noted.insert("issue".to_owned(), json!(issue));
        self.note_box(id, &noted)
    }

    fn note_box(&self, id: &str, noted: &Map<String, Value>) -> Result<(), Refusal> {
        Self::whole(&self.boxes(), id, noted)
    }

    /// Every report, newest first. A file that is none is counted and left alone.
    pub fn list(&self) -> std::io::Result<Listed> {
        let mut listed = Listed::default();
        let entries = match fs::read_dir(&self.0) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(listed),
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
                continue;
            };
            match read(&entry, id) {
                Some(report) => listed.reports.push(report),
                None => listed.unreadable += 1,
            }
        }
        let at = |report: &Map<String, Value>| report["createdAt"].as_str().map(str::to_owned);
        listed.reports.sort_by_key(|it| std::cmp::Reverse(at(it)));
        Ok(listed)
    }

    /// Whole or not at all: a reader never sees half a report.
    fn write(&self, report: &Map<String, Value>) -> Result<(), Refusal> {
        let id = report["id"].as_str().filter(|id| is_id(id));
        let id = id.ok_or_else(|| Refusal::Invalid("a report without an id".to_owned()))?;
        Self::whole(&self.0, id, report)
    }

    fn whole(folder: &Path, id: &str, report: &Map<String, Value>) -> Result<(), Refusal> {
        let (made, place) = (
            folder.join(format!(".{id}.new")),
            folder.join(format!("{id}.json")),
        );
        let mut file = private_file(
            &made,
            OpenOptions::new().create(true).truncate(true).write(true),
        )?;
        let text = talia_json::stringify(&Value::Object(report.clone()));
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(fs::rename(&made, &place)?)
    }
}

/// How many of `reports` were sent in the day before `now`.
pub fn sent_lately(reports: &[Map<String, Value>], now: DateTimeUtc) -> usize {
    let since = now.checked_add_millis(-24 * HOUR).unwrap_or(now);
    let since = since.format_iso();
    let sent = reports.iter().filter_map(|it| it.get("sentAt")?.as_str());
    sent.filter(|at| *at > since.as_str()).count()
}

/// Only its owner reads it. A link in its place is not followed.
fn private_file(path: &Path, options: &mut OpenOptions) -> std::io::Result<File> {
    if fs::symlink_metadata(path).is_ok_and(|found| !found.is_file()) {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "something other than a file is in the place of a report",
        ));
    }
    options.mode(0o600).open(path)
}

fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn read(entry: &fs::DirEntry, id: &str) -> Option<Map<String, Value>> {
    // A link is neither, and is not followed.
    if !entry.file_type().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    let file = File::open(entry.path()).ok()?;
    let size = file.take(LARGEST + 1).read_to_string(&mut text).ok()?;
    if u64::try_from(size).ok()? > LARGEST {
        return None;
    }
    let Ok(Value::Object(report)) = talia_json::from_str(&text) else {
        return None;
    };
    let is_report = report.get("format") == Some(&json!(1))
        && report.get("id").and_then(Value::as_str) == Some(id)
        && is_id(id)
        && ["createdAt", "state", "kind", "place", "expected", "actual"]
            .iter()
            .all(|key| report.get(*key).is_some_and(Value::is_string));
    is_report.then_some(report)
}

/// When agents filed it, for their limit: the last ones only.
fn note_agent(report: &mut Map<String, Value>, around: &Circumstances) {
    if around.filed_by != FiledBy::Agent {
        return;
    }
    let mut times = match report.remove("byAgentsAt") {
        Some(Value::Array(times)) => times,
        _ => Vec::new(),
    };
    times.push(json!(around.now.format_iso()));
    let extra = times.len().saturating_sub(AGENTS_PER_HOUR);
    times.drain(..extra);
    report.insert("byAgentsAt".to_owned(), Value::Array(times));
}

/// `canBePublic` is what a person could do with it: nobody else sends it.
fn answer(status: &str, report: &Map<String, Value>, public: &Result<Issue, Held>) -> Value {
    let mut answer = json!({
        "status": status,
        "id": report["id"],
        "seen": report["seen"],
        "expected": report["expected"],
        "actual": report["actual"],
        "steps": report["steps"],
        "note": KEPT,
        "canBePublic": public.is_ok(),
    });
    if let Err(why) = public {
        answer["why"] = json!(why.to_string());
    }
    if let Some(issue) = report.get("issue") {
        answer["issue"] = issue.clone();
        answer["note"] = json!("This fault is on GitHub already.");
    }
    answer
}

/// The words that say what a report is about. What was taken out says nothing.
fn words(report: &Map<String, Value>) -> BTreeSet<String> {
    let text = report.get("actual").and_then(Value::as_str);
    let text = text
        .unwrap_or_default()
        .replace(scrub::REDACTED, " ")
        .to_lowercase();
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= 3)
        .map(str::to_owned)
        .collect()
}

fn is_same(old: &Map<String, Value>, new: &Map<String, Value>) -> bool {
    let equal = |key: &str| old.get(key) == new.get(key);
    if old["state"] != "open" || !["kind", "place", "subject"].into_iter().all(equal) {
        return false;
    }
    let (old, new) = (words(old), words(new));
    if old.len().min(new.len()) < FEWEST_WORDS {
        return old == new && !new.is_empty();
    }
    let count = |number: usize| f64::from(u32::try_from(number).unwrap_or(u32::MAX));
    count(old.intersection(&new).count()) / count(old.union(&new).count()) >= SAME
}
