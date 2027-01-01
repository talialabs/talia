//! The workflows page: the requests, and what their answers mean (`contracts/src/workflow.ts`).
//! `list` groups the runs as the web app's page does, `feed` tells one run's steps
//! (`client-runtime/src/workflows.ts`).

pub mod about;
pub mod definitions;
pub mod feed;
pub mod list;
pub mod tool;

use std::sync::Arc;

use serde_json::{Value, json};

use crate::own_words;
use crate::time::{self, Millis};

pub const SUBSCRIBE: &str = "workflows.subscribe";
pub const GET: &str = "workflows.get";
pub const RESUME: &str = "workflows.resume";
pub const CANCEL: &str = "workflows.cancel";
pub const ANSWER: &str = "workflows.answer";

/// The stream sends the whole list once, then what changed.
#[must_use]
pub fn subscribe() -> Value {
    json!({ "changes": true })
}

/// Names one run.
#[must_use]
pub fn run(run_id: &str) -> Value {
    json!({ "runId": run_id })
}

/// Answers a question; an empty reason is left out.
#[must_use]
pub fn answer(run_id: &str, name: &str, choice: &str, reason: &str) -> Value {
    let mut payload = json!({ "runId": run_id, "name": name, "choice": choice });
    if !reason.is_empty() {
        payload["reason"] = reason.into();
    }
    payload
}

/// The settings switch of Labs, without which the server has no workflows.
#[must_use]
pub fn enabled(settings: &Value) -> bool {
    settings["workflowsEnabled"] == true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Waiting,
    Paused,
    Completed,
    Stopped,
    Skipped,
    Cancelled,
}

impl Status {
    fn read(value: &Value) -> Option<Self> {
        Some(match value.as_str()? {
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "stopped" => Self::Stopped,
            "skipped" => Self::Skipped,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

/// The step a run is on, as the lists have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub name: String,
    pub started: Millis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub step: Option<Current>,
}

/// An issue, pull request, thread or address a run is about or touched.
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub kind: String,
    pub key: String,
    pub address: Value,
    pub title: String,
    pub url: Option<String>,
    /// The steps that touched it.
    pub steps: Vec<String>,
}

impl Reference {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            kind: string(value, "kind")?,
            key: string(value, "key")?,
            address: value["address"].clone(),
            title: string(value, "title").unwrap_or_default(),
            url: string(value, "url"),
            steps: strings(&value["steps"]),
        })
    }

    /// The issue it is, when its address reads as one.
    #[must_use]
    pub fn issue(&self) -> Option<crate::issues::Reference> {
        if self.kind != "issue" {
            return None;
        }
        let text = |key: &str| string(&self.address, key);
        Some(crate::issues::Reference {
            project_id: text("projectId")?,
            tracker: text("tracker")?,
            host: text("host").unwrap_or_default(),
            scope: text("scope")?,
            key: text("key")?,
        })
    }

    /// The pull request it is, when its address reads as one.
    #[must_use]
    pub fn pull(&self) -> Option<Pull> {
        if self.kind != "pullRequest" {
            return None;
        }
        Some(Pull {
            project: string(&self.address, "projectId")?,
            host: string(&self.address, "host"),
            repository: string(&self.address, "repository")?,
            number: self.address["number"].as_u64()?,
        })
    }

    /// The app has a view of it: an issue, a pull request or a thread. Anything else opens on
    /// the web.
    #[must_use]
    pub fn opens_in_app(&self) -> bool {
        self.issue().is_some() || self.pull().is_some() || self.thread().is_some()
    }

    /// The same thing, however far the two know of it.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        self.kind == other.kind && self.key == other.key
    }

    /// The thread it is, in this environment.
    #[must_use]
    pub fn thread(&self) -> Option<&str> {
        (self.kind == "thread")
            .then(|| self.address["threadId"].as_str())
            .flatten()
    }

    /// What a chip calls it: `#412`, a tracker's key, the title or the host.
    #[must_use]
    pub fn label(&self) -> String {
        match self.kind.as_str() {
            "pullRequest" => {
                if let Some(number) = self.address["number"].as_u64() {
                    return format!("#{number}");
                }
            }
            "issue" => {
                if let Some(key) = self.address["key"].as_str() {
                    let number = key.bytes().all(|byte| byte.is_ascii_digit());
                    return if number {
                        format!("#{key}")
                    } else {
                        key.to_owned()
                    };
                }
            }
            _ => {}
        }
        if !self.title.is_empty() {
            return self.title.clone();
        }
        let host = self
            .url
            .as_deref()
            .and_then(|url| url::Url::parse(url).ok());
        host.and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_else(|| self.kind.clone())
    }
}

/// Where a pull request of a reference is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pull {
    pub project: String,
    pub host: Option<String>,
    pub repository: String,
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub id: String,
    pub workflow: String,
    pub title: String,
    pub status: Status,
    /// Why it is paused, what it waits on, or how it ended.
    pub detail: Option<String>,
    pub result: Value,
    pub pauses: u64,
    pub retired: bool,
    pub resumes: Option<Millis>,
    pub parent: Option<String>,
    pub parent_step: Option<String>,
    pub tags: Vec<String>,
    pub subject: Option<Reference>,
    pub progress: Progress,
    pub started: Millis,
    pub updated: Millis,
    pub ended: Option<Millis>,
}

impl Run {
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let at = |key: &str| value[key].as_str().and_then(time::millis);
        let progress = &value["progress"];
        let step = &progress["step"];
        Some(Self {
            id: string(value, "runId")?,
            workflow: string(value, "workflow")?,
            title: string(value, "title")?,
            status: Status::read(&value["status"])?,
            detail: own(value, "detail"),
            result: value["result"].clone(),
            pauses: value["pauses"].as_u64().unwrap_or(0),
            retired: value["retired"] == true,
            resumes: at("resumesAt"),
            parent: string(value, "parentRunId"),
            parent_step: string(value, "parentStep"),
            tags: strings(&value["tags"]),
            subject: Reference::read(&value["subject"]),
            progress: Progress {
                done: usize::try_from(progress["done"].as_u64().unwrap_or(0)).unwrap_or(0),
                step: string(step, "name").map(|name| Current {
                    name,
                    started: step["startedAt"]
                        .as_str()
                        .and_then(time::millis)
                        .unwrap_or(0),
                }),
            },
            started: at("startedAt")?,
            updated: at("updatedAt")?,
            ended: at("endedAt"),
        })
    }
}

/// A question a run asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub run_id: String,
    pub name: String,
    /// What `ask` was given.
    pub request: Value,
    pub kind: Option<String>,
    pub asked: Millis,
    /// The run's latest agent thread.
    pub thread: Option<ThreadPlace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadPlace {
    pub thread: String,
    /// The linked environment it is in; none for this one.
    pub environment: Option<String>,
}

impl ThreadPlace {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            thread: string(value, "threadId")?,
            environment: string(value, "environmentId"),
        })
    }
}

impl Question {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            run_id: string(value, "runId")?,
            name: string(value, "name")?,
            request: value["request"].clone(),
            kind: string(value, "kind"),
            asked: value["askedAt"].as_str().and_then(time::millis)?,
            thread: ThreadPlace::read(&value["thread"]),
        })
    }

    /// What names it: one run asks one question of a name at a time.
    #[must_use]
    pub fn key(&self) -> String {
        question_key(&self.run_id, &self.name)
    }
}

fn question_key(run_id: &str, name: &str) -> String {
    talia_json::stringify(&json!([run_id, name]))
}

/// A workflow the server has registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workflow {
    pub name: String,
    pub triggers: Vec<String>,
    /// The kinds of question it declares, each with its label.
    pub asks: Vec<(String, String)>,
}

impl Workflow {
    fn read(value: &Value) -> Option<Self> {
        let asks = value["asks"].as_array().into_iter().flatten();
        Some(Self {
            name: string(value, "name")?,
            triggers: strings(&value["triggers"]),
            asks: asks
                .filter_map(|ask| Some((string(ask, "kind")?, string(ask, "label")?)))
                .collect(),
        })
    }
}

/// What the server has said of workflows: recent runs, newest first, and the open questions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub workflows: Vec<Workflow>,
    pub runs: Vec<Arc<Run>>,
    pub questions: Vec<Arc<Question>>,
    /// What is wrong with the definition files now.
    pub problem: Option<String>,
    /// Counts the reloads of the definition files.
    pub revision: Option<u64>,
}

impl Snapshot {
    /// Takes one value of the stream: the whole list, or what changed since the last one
    /// (`applyWorkflowRunsUpdate`).
    pub fn apply(&mut self, value: &Value) {
        if value["_tag"] != "changed" {
            *self = Self {
                workflows: values(&value["workflows"])
                    .filter_map(Workflow::read)
                    .collect(),
                runs: runs(&value["runs"]),
                questions: questions(&value["questions"]),
                problem: string(&value["definition"], "problem"),
                revision: value["definition"]["revision"].as_u64(),
            };
            return;
        }
        let gone = strings(&value["removed"]);
        merge(&mut self.runs, runs(&value["runs"]), &gone, |run| {
            run.id.clone()
        });
        // Newest first; the sort is stable, so runs of one moment keep their order.
        self.runs.sort_by_key(|run| std::cmp::Reverse(run.started));
        let closed: Vec<String> = values(&value["closed"])
            .filter_map(|one| Some(question_key(one["runId"].as_str()?, one["name"].as_str()?)))
            .collect();
        merge(
            &mut self.questions,
            questions(&value["questions"]),
            &closed,
            |question| question.key(),
        );
        self.questions.sort_by(|one, other| {
            (one.asked, &one.run_id, &one.name).cmp(&(other.asked, &other.run_id, &other.name))
        });
    }

    #[must_use]
    pub fn run(&self, id: &str) -> Option<&Arc<Run>> {
        self.runs.iter().find(|run| run.id == id)
    }
}

/// `held` with `changed` put in place of their earlier versions and `gone` left out; new ones
/// come first.
fn merge<T>(held: &mut Vec<T>, changed: Vec<T>, gone: &[String], key: impl Fn(&T) -> String) {
    let mut fresh: Vec<Option<T>> = changed.into_iter().map(Some).collect();
    let mut kept = Vec::with_capacity(held.len());
    for one in held.drain(..) {
        let id = key(&one);
        if gone.contains(&id) {
            continue;
        }
        let next = fresh
            .iter_mut()
            .find(|next| next.as_ref().is_some_and(|next| key(next) == id))
            .and_then(Option::take);
        kept.push(next.unwrap_or(one));
    }
    held.extend(fresh.into_iter().flatten());
    held.append(&mut kept);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Step,
    Wait,
    Agent,
    Ask,
    Sleep,
    Queue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Running,
    Completed,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub name: String,
    pub kind: StepKind,
    pub status: StepStatus,
    pub attempts: u64,
    /// A failure's reason, or when a sleep wakes.
    pub detail: Option<String>,
    pub thread: Option<ThreadPlace>,
    pub result: Value,
    /// What an agent said in closing, when its result is data.
    pub said: Option<String>,
    /// For a step queued for a place in a pool, how many are ahead.
    pub ahead: Option<u64>,
    pub started: Millis,
    pub ended: Option<Millis>,
}

impl Step {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            name: string(value, "name")?,
            kind: match value["kind"].as_str()? {
                "wait" => StepKind::Wait,
                "agent" => StepKind::Agent,
                "ask" => StepKind::Ask,
                "sleep" => StepKind::Sleep,
                "queue" => StepKind::Queue,
                _ => StepKind::Step,
            },
            status: match value["status"].as_str()? {
                "running" => StepStatus::Running,
                "failed" => StepStatus::Failed,
                _ => StepStatus::Completed,
            },
            attempts: value["attempts"].as_u64().unwrap_or(1),
            detail: own(value, "detail"),
            thread: ThreadPlace::read(value),
            result: value["result"].clone(),
            said: string(value, "said"),
            ahead: value["ahead"].as_u64(),
            started: value["startedAt"].as_str().and_then(time::millis)?,
            ended: value["endedAt"].as_str().and_then(time::millis),
        })
    }
}

/// One run with its steps, in the order they started.
#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub run: Arc<Run>,
    pub steps: Vec<Step>,
    pub references: Vec<Reference>,
    pub questions: Vec<Arc<Question>>,
    /// The runs it invoked.
    pub children: Vec<Arc<Run>>,
}

impl Detail {
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        Some(Self {
            run: Arc::new(Run::read(&value["run"])?),
            steps: values(&value["steps"]).filter_map(Step::read).collect(),
            references: values(&value["references"])
                .filter_map(Reference::read)
                .collect(),
            questions: questions(&value["questions"]),
            children: runs(&value["children"]),
        })
    }
}

fn values(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn runs(value: &Value) -> Vec<Arc<Run>> {
    values(value).filter_map(Run::read).map(Arc::new).collect()
}

fn questions(value: &Value) -> Vec<Arc<Question>> {
    values(value)
        .filter_map(Question::read)
        .map(Arc::new)
        .collect()
}

fn string(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

/// The server's own words.
fn own(value: &Value, key: &str) -> Option<String> {
    let text = value[key].as_str()?;
    Some(own_words::said(text).into_owned())
}

fn strings(value: &Value) -> Vec<String> {
    values(value)
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, started: &str) -> Value {
        json!({"runId": id, "workflow": "ship", "version": 1, "title": id, "status": "running",
            "detail": null, "result": null, "pauses": 0, "retired": false, "resumesAt": null,
            "parentRunId": null, "parentStep": null, "startedAt": started,
            "updatedAt": started, "endedAt": null})
    }

    #[test]
    fn what_changed_is_put_into_the_list() {
        let mut list = Snapshot::default();
        list.apply(
            &json!({"workflows": [{"name": "ship", "version": 1, "triggers": []}],
            "runs": [run("b", "2026-12-22T10:00:00.000Z"), run("a", "2026-12-22T09:00:00.000Z")],
            "questions": [{"runId": "a", "name": "go", "request": {},
                "askedAt": "2026-12-22T09:01:00.000Z", "thread": null}],
            "definition": {"revision": 1, "problem": null}}),
        );
        let mut ended = run("a", "2026-12-22T09:00:00.000Z");
        ended["status"] = "completed".into();
        list.apply(&json!({"_tag": "changed",
            "runs": [ended, run("c", "2026-12-22T11:00:00.000Z")],
            "removed": ["b"], "questions": [], "closed": [{"runId": "a", "name": "go"}]}));
        let ids: Vec<&str> = list.runs.iter().map(|run| run.id.as_str()).collect();
        assert_eq!(ids, ["c", "a"]);
        assert_eq!(list.runs[1].status, Status::Completed);
        assert!(list.questions.is_empty());
        // What changed leaves the workflows as they were.
        assert_eq!(list.workflows.len(), 1);
    }

    #[test]
    fn a_reference_is_called_by_its_number_title_or_host() {
        let reference = |value: Value| Reference::read(&value).unwrap().label();
        assert_eq!(
            reference(json!({"kind": "pullRequest", "key": "k", "address":
                {"number": 12}, "title": "Fix", "url": null})),
            "#12"
        );
        assert_eq!(
            reference(json!({"kind": "issue", "key": "k", "address":
                {"key": "ENG-4"}, "title": "Fix", "url": null})),
            "ENG-4"
        );
        assert_eq!(
            reference(json!({"kind": "url", "key": "k", "address": {},
                "title": "", "url": "https://example.com/a"})),
            "example.com"
        );
    }
}
