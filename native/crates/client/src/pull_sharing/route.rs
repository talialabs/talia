//! Where a pull request call goes (`packages/client-runtime/src/state/pullRequestRouting.ts`): the
//! one function of the app that sends one to another machine than the one that was asked.
//!
//! Only when the person let both machines take part, a call with a pull request in it may go to
//! the other one, which answers with its own access to the code host. Nothing but the host and the
//! account's id crosses over, and the other machine is used only when it signs in as that account.
//! A call that changes something is sent to one machine; it goes to the next one only when the
//! first refused it before anything was done.
//!
//! The rules are held against what the web app's own router does on the same machines
//! (`tests/upstream/pull_routing.mjs`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::Permission;
use crate::client::{Call, NOT_CONNECTED, NOT_REACHED, NOT_SENT_LATE};
use crate::rpc::Refusal;

const READS: [&str; 13] = [
    "pullRequests.summary",
    "pullRequests.stack",
    "pullRequests.detail",
    "pullRequests.preview",
    "pullRequests.checks",
    "pullRequests.activity",
    "pullRequests.artifacts",
    "pullRequests.threadComments",
    "pullRequests.diffFileContents",
    "pullRequests.filesViewed",
    "pullRequests.changeBreakdown",
    "pullRequests.reviewerCandidates",
    "pullRequests.labelCandidates",
];

// Review guides are not shared: each server keeps its own.
const WRITES: [&str; 11] = [
    "pullRequests.setFilesViewed",
    "pullRequests.runAction",
    "pullRequests.update",
    "pullRequests.comment",
    "pullRequests.updateComment",
    "pullRequests.submitReview",
    "pullRequests.replyToThread",
    "pullRequests.setReaction",
    "pullRequests.setThreadResolution",
    "pullRequests.requestReviewers",
    "pullRequests.setLabels",
];

const INVALIDATE: &str = "pullRequests.invalidate";
const ROUTING: &str = "pullRequests.routing";
const ROUTING_IDENTITY: &str = "pullRequests.routingIdentity";
const REPORT_STATE: &str = "pullRequests.reportState";

const PROBE: Duration = Duration::from_secs(2);
const READ: Duration = Duration::from_secs(30);
const FORGET: Duration = Duration::from_secs(1);
const REPORT: Duration = Duration::from_secs(5);
/// A change leaves within this long of the press, or not at all, in milliseconds: what has to be
/// asked first may wait through the computer's sleep, and nothing is done hours later.
pub const SEND_WITHIN: i64 = 15_000;
/// How many pull requests, and how many refused repositories, are remembered.
const HELD: usize = 256;

/// Whether a call of this name is for [`send`] to place.
#[must_use]
pub fn routed(method: &str) -> bool {
    method == INVALIDATE || READS.contains(&method) || WRITES.contains(&method)
}

pub type Answer = Result<Value, Refusal>;

/// What a call came to.
#[derive(Debug)]
pub struct Said {
    pub answer: Answer,
    /// The machine that gave this answer, when it is not the one that was asked.
    pub from: Option<String>,
}

#[derive(Default)]
struct Slot(RefCell<Option<Answer>>);

/// The answer of one machine, when it is there.
pub struct Heard(Rc<Slot>);

/// Where the answer for a [`Heard`] is put. Dropped without one, the answer counts as lost: it
/// may have been done.
pub struct Say(Option<Rc<Slot>>);

/// The two ends of one question to a machine.
#[must_use]
pub fn question() -> (Say, Heard) {
    let slot = Rc::new(Slot::default());
    (Say(Some(Rc::clone(&slot))), Heard(slot))
}

impl Say {
    pub fn answer(mut self, answer: Answer) {
        if let Some(slot) = self.0.take() {
            *slot.0.borrow_mut() = Some(answer);
        }
    }
}

impl Drop for Say {
    fn drop(&mut self) {
        if let Some(slot) = self.0.take() {
            *slot.0.borrow_mut() = Some(Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: "The machine went away before it answered.".to_owned(),
            }));
        }
    }
}

impl Future for Heard {
    type Output = Answer;

    // Whoever drives the router polls it again after each answer: no waker is kept.
    fn poll(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Answer> {
        let answer = self.0.0.borrow_mut().take();
        answer.map_or(Poll::Pending, Poll::Ready)
    }
}

/// The machines as they are at the moment of each question.
pub trait Machines {
    /// Every saved machine, in the order of the list.
    fn known(&self) -> Vec<String>;
    /// What the person let it take part in: read anew every time.
    fn permission(&self, machine: &str) -> Permission;
    fn connected(&self, machine: &str) -> bool;
    /// It runs on this computer.
    fn local(&self, machine: &str) -> bool;
    /// It says it can list checks by themselves.
    fn checks(&self, machine: &str) -> bool;
    /// The clock on the wall, in milliseconds.
    fn now(&self) -> i64;
    fn ask(&self, machine: &str, call: Call) -> Heard;
}

struct Used {
    origin: String,
    key: String,
    /// The pull request as it was asked, with the host that answers for it.
    reference: Map<String, Value>,
    targets: Vec<String>,
}

/// What the router has learned, for as long as the app runs.
#[derive(Default)]
pub struct Memory {
    /// Repositories of a machine whose host cannot be shared: not asked again until it
    /// reconnects.
    unsupported: VecDeque<(String, String)>,
    /// The pull requests that other machines were asked about, to make them forget after a
    /// change.
    used: VecDeque<Used>,
}

impl Memory {
    /// A machine is connected anew: it may know more than before.
    pub fn connected(&mut self, machine: &str) {
        self.unsupported.retain(|(origin, _)| origin != machine);
    }

    fn unsupported(&self, origin: &str, key: &str) -> bool {
        self.unsupported
            .iter()
            .any(|(of, held)| of == origin && held == key)
    }

    fn remember_unsupported(&mut self, origin: &str, key: String) {
        if self.unsupported(origin, &key) {
            return;
        }
        if self.unsupported.len() >= HELD {
            self.unsupported.pop_front();
        }
        self.unsupported.push_back((origin.to_owned(), key));
    }

    fn remember(&mut self, origin: &str, key: &str, reference: Map<String, Value>, target: &str) {
        let held = self
            .used
            .iter()
            .position(|one| one.origin == origin && one.key == key);
        let at = held.unwrap_or_else(|| {
            if self.used.len() >= HELD {
                self.used.pop_front();
            }
            self.used.push_back(Used {
                origin: origin.to_owned(),
                key: key.to_owned(),
                reference,
                targets: Vec::new(),
            });
            self.used.len() - 1
        });
        let targets = &mut self.used[at].targets;
        if !targets.iter().any(|held| held == target) {
            targets.push(target.to_owned());
        }
    }
}

/// The pull request a payload is about, as the wire carries it (`PullRequestRef`).
fn reference(payload: &Value) -> Option<Map<String, Value>> {
    let fields = payload.as_object()?;
    fields.get("projectId")?.as_str()?;
    fields.get("repository")?.as_str()?;
    fields.get("number")?.as_u64()?;
    let names = [
        "projectId",
        "host",
        "expectedAccountId",
        "allowStale",
        "repository",
        "number",
    ];
    Some(
        names
            .iter()
            .filter_map(|name| Some(((*name).to_owned(), fields.get(*name)?.clone())))
            .collect(),
    )
}

fn word<'a>(of: &'a Map<String, Value>, name: &str) -> &'a str {
    of.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn lower(of: &Map<String, Value>, name: &str) -> Option<String> {
    of.get(name)
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
}

/// Project, host and repository: what a machine can or cannot share.
fn repository_key(of: &Map<String, Value>) -> String {
    json!([
        word(of, "projectId"),
        lower(of, "host"),
        lower(of, "repository")
    ])
    .to_string()
}

fn matches(reference: &Map<String, Value>, filter: &Map<String, Value>) -> bool {
    word(reference, "projectId") == word(filter, "projectId")
        && lower(reference, "repository") == lower(filter, "repository")
        && reference.get("number") == filter.get("number")
        && (filter.get("host").is_none() || lower(reference, "host") == lower(filter, "host"))
}

/// A field of an error that arrived as the JSON of its fields.
fn field(refusal: &Refusal, name: &str) -> Option<String> {
    let error: Value = serde_json::from_str(&refusal.text).ok()?;
    error[name].as_str().map(str::to_owned)
}

/// Nothing was done: the call may go to another machine.
fn rejected_before_dispatch(refusal: &Refusal) -> bool {
    refusal.never_sent()
        || (refusal.tag == "PullRequestOperationError"
            && field(refusal, "operation").as_deref() == Some("routeIdentity"))
}

/// Both machines have to take part: with reading to read, with "read and act" to change.
fn allowed(machines: &dyn Machines, origin: &str, target: &str, write: bool) -> bool {
    let known = machines.known();
    if !known.iter().any(|one| one == origin) || !known.iter().any(|one| one == target) {
        return false;
    }
    let both = [machines.permission(origin), machines.permission(target)];
    if write {
        both.iter().all(|one| *one == Permission::ReadWrite)
    } else {
        both.iter().all(|one| *one != Permission::Off)
    }
}

/// A question before a call. Before a change it is asked once: asked again after a reconnect, its
/// answer could send the change long after the press.
fn probe(method: &'static str, input: Value, write: bool) -> Call {
    let call = Call::read(method, input).within(PROBE);
    if write { call.once() } else { call }
}

/// The machines of one send, and what is remembered across them.
#[derive(Clone)]
struct Desk {
    machines: Rc<dyn Machines>,
    memory: Rc<RefCell<Memory>>,
    origin: String,
    /// For a change: when it may no longer leave.
    send_by: Option<i64>,
}

/// The read as the origin answers it, asked at most once: when the router falls back to it.
struct Source {
    strict: Call,
    answer: Option<Answer>,
    /// It did not come in time, so the plain read is asked instead.
    lost: bool,
}

impl Source {
    async fn get(&mut self, desk: &Desk) -> Answer {
        if let Some(answer) = &self.answer {
            return answer.clone();
        }
        let answer = desk
            .ask(&desk.origin, self.strict.clone().at_most(READ))
            .await;
        self.lost = answer
            .as_ref()
            .is_err_and(|refusal| refusal.tag == NOT_REACHED);
        self.answer = Some(answer.clone());
        answer
    }
}

impl Desk {
    /// The one way out to a machine: a change that is too late stays here.
    fn ask(&self, machine: &str, call: Call) -> Heard {
        let late = self.send_by.is_some_and(|by| self.machines.now() > by);
        if late && WRITES.contains(&call.method) {
            let (say, heard) = question();
            say.answer(Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: NOT_SENT_LATE.to_owned(),
            }));
            return heard;
        }
        self.machines.ask(machine, call)
    }

    fn here(&self, answer: Answer) -> Said {
        Said { answer, from: None }
    }

    async fn plain(&self, call: Call) -> Said {
        let answer = self.ask(&self.origin, call).await;
        self.here(answer)
    }

    /// Makes the machines in `targets` forget what they hold of these pull requests.
    async fn forget(&self, targets: Vec<(String, Vec<Value>)>) {
        let mut asked = Vec::new();
        for (target, inputs) in targets {
            if target != self.origin && !allowed(&*self.machines, &self.origin, &target, false) {
                continue;
            }
            for input in inputs {
                let call = Call::read(INVALIDATE, input).within(FORGET);
                asked.push(self.ask(&target, call));
            }
        }
        // A reader that does not answer must not hold up the answer of a change.
        for heard in asked {
            let _ = heard.await;
        }
    }

    /// After a change: the origin, and every machine that was asked about this pull request.
    async fn forget_changed(&self, method: &str, asked: &Map<String, Value>) {
        let targets = {
            let memory = self.memory.borrow();
            if memory.used.is_empty() {
                return;
            }
            let mut targets = vec![(self.origin.clone(), vec![asked.clone()])];
            for used in &memory.used {
                if used.origin != self.origin || !matches(&used.reference, asked) {
                    continue;
                }
                for target in used.targets.iter().chain([&self.origin]) {
                    let at = targets
                        .iter()
                        .position(|(held, _)| held == target)
                        .unwrap_or_else(|| {
                            targets.push((target.clone(), Vec::new()));
                            targets.len() - 1
                        });
                    let held = &mut targets[at].1;
                    if !held
                        .iter()
                        .any(|one| one.get("host") == used.reference.get("host"))
                    {
                        held.push(used.reference.clone());
                    }
                }
            }
            targets
        };
        let files = method == "pullRequests.setFilesViewed";
        let inputs = |references: Vec<Map<String, Value>>| {
            let mut inputs: Vec<Value> = references
                .into_iter()
                .map(|reference| {
                    if files {
                        json!({"reference": reference, "filesViewedOnly": true})
                    } else {
                        json!({ "reference": reference })
                    }
                })
                .collect();
            if !files {
                inputs.push(json!({}));
            }
            inputs
        };
        let targets = targets
            .into_iter()
            .map(|(target, references)| (target, inputs(references)))
            .collect();
        self.forget(targets).await;
    }

    /// A refresh the person asked for, or the app: it also reaches the machines that answered.
    async fn invalidate(&self, call: Call) -> Said {
        let input = call.payload.clone();
        let answer = self.ask(&self.origin, call).await;
        if answer.is_err() {
            return self.here(answer);
        }
        let filter = input.get("reference").and_then(reference);
        let mut targets: Vec<(String, Map<String, Value>)> = Vec::new();
        let mut put = |target: &str, reference: &Map<String, Value>| match targets
            .iter_mut()
            .find(|(held, _)| held == target)
        {
            Some(held) => held.1 = reference.clone(),
            None => targets.push((target.to_owned(), reference.clone())),
        };
        for used in &self.memory.borrow().used {
            if used.origin != self.origin
                || filter
                    .as_ref()
                    .is_some_and(|filter| !matches(&used.reference, filter))
            {
                continue;
            }
            for target in &used.targets {
                put(target, &used.reference);
            }
            if filter.is_some() {
                put(&self.origin, &used.reference);
            }
        }
        let targets = targets
            .into_iter()
            .map(|(target, reference)| {
                let mut input = input.clone();
                if filter.is_some() {
                    input["reference"] = Value::Object(reference);
                }
                (target, vec![input])
            })
            .collect();
        self.forget(targets).await;
        self.here(answer)
    }

    /// The other machines that may take this call now.
    fn alternates(&self, method: &str, write: bool) -> Vec<String> {
        let machines = &*self.machines;
        machines
            .known()
            .into_iter()
            .filter(|id| {
                *id != self.origin
                    && allowed(machines, &self.origin, id, write)
                    && machines.connected(id)
                    && (method != "pullRequests.checks" || machines.checks(id))
            })
            .collect()
    }

    /// Places one call. `source` is the origin's strict read of the same, and `call` the read as
    /// it was asked, when [`send`] wraps a read.
    async fn place(&self, call: Call, mut source: Option<(&mut Source, &Call)>) -> Said {
        let method = call.method;
        if method == INVALIDATE {
            return self.invalidate(call).await;
        }
        let write = WRITES.contains(&method);
        let Some(asked) = reference(&call.payload).filter(|_| write || READS.contains(&method))
        else {
            return self.plain(call).await;
        };
        let call = if write { call.once() } else { call };

        let others = self.alternates(method, write);
        let key = repository_key(&asked);
        let mut identity = None;
        if !others.is_empty() && !self.memory.borrow().unsupported(&self.origin, &key) {
            let probe = probe(ROUTING, Value::Object(asked.clone()), write);
            match self.ask(&self.origin, probe).await {
                Ok(found) if found["accountId"].is_string() && found["host"].is_string() => {
                    identity = Some(found);
                }
                Ok(_) => {}
                Err(refusal) => {
                    if refusal.tag == "PullRequestUnavailableError"
                        && field(&refusal, "reason").as_deref() == Some("provider-unsupported")
                    {
                        self.memory
                            .borrow_mut()
                            .remember_unsupported(&self.origin, key.clone());
                    }
                }
            }
        }
        // The origin answers for a host only when it can tell which account it uses: without
        // that, the call goes where it was asked, as it was.
        let Some(identity) = identity else {
            let said = match source {
                Some((source, plain)) => match source.answer.clone() {
                    Some(answer) if !source.lost => self.here(answer),
                    _ => self.plain(plain.clone()).await,
                },
                None => self.plain(call).await,
            };
            self.finish(method, &asked, &said).await;
            return said;
        };

        let mut payload = call.payload.clone();
        payload["host"] = identity["host"].clone();
        payload["expectedAccountId"] = identity["accountId"].clone();
        let guarded = call.to(payload);

        let origin_local = self.machines.local(&self.origin);
        let (near, far): (Vec<_>, Vec<_>) =
            others.into_iter().partition(|id| self.machines.local(id));
        let mut candidates = Vec::new();
        if origin_local && write {
            candidates.push(self.origin.clone());
        }
        candidates.extend(near);
        if !origin_local && write {
            candidates.push(self.origin.clone());
        }
        candidates.extend(far);
        if !write {
            candidates.push(self.origin.clone());
        }

        let used_key = json!([key, asked.get("number")]).to_string();
        let count = candidates.len();
        for (at, target) in candidates.into_iter().enumerate() {
            let other = target != self.origin;
            if other && !self.verified(&target, write, &identity, &asked).await {
                continue;
            }
            let mut answer = if other {
                let call = guarded.clone();
                let call = if write { call } else { call.at_most(READ) };
                self.ask(&target, call).await
            } else {
                match source.as_mut() {
                    Some((source, _)) => source.get(self).await,
                    None => {
                        let call = guarded.clone();
                        let call = if write { call } else { call.at_most(READ) };
                        self.ask(&target, call).await
                    }
                }
            };
            match &mut answer {
                Ok(result) => {
                    if other {
                        self.report(&asked, result);
                    }
                    let mut held = asked.clone();
                    held.insert("host".to_owned(), identity["host"].clone());
                    self.memory
                        .borrow_mut()
                        .remember(&self.origin, &used_key, held, &target);
                    if other && result.get("projectId").is_some() {
                        // The answer speaks of the other machine's project: give it this one's.
                        result["projectId"] = json!(word(&asked, "projectId"));
                        if method == "pullRequests.detail" {
                            result["projectTitle"] = identity["projectTitle"].clone();
                            result["workspaceRoot"] = identity["workspaceRoot"].clone();
                        }
                    }
                }
                Err(refusal) => {
                    let again = !write || rejected_before_dispatch(refusal);
                    if again && at + 1 < count {
                        continue;
                    }
                }
            }
            let said = Said {
                answer,
                from: other.then_some(target),
            };
            self.finish(method, &asked, &said).await;
            return said;
        }
        // Every machine was passed over: the origin takes it, held to its own account.
        let said = match source {
            Some((source, _)) => {
                let answer = source.get(self).await;
                self.here(answer)
            }
            None => self.plain(guarded).await,
        };
        self.finish(method, &asked, &said).await;
        said
    }

    /// Whether `target` signs in to the pull request's host with the origin's account, and may
    /// still be used after it was asked.
    async fn verified(
        &self,
        target: &str,
        write: bool,
        identity: &Value,
        asked: &Map<String, Value>,
    ) -> bool {
        if !allowed(&*self.machines, &self.origin, target, write) {
            return false;
        }
        // A server that does not know this call would also not hold to `expectedAccountId`.
        let input = json!({"host": identity["host"], "repository": asked.get("repository")});
        let probe = probe(ROUTING_IDENTITY, input, write);
        let Ok(found) = self.ask(target, probe).await else {
            return false;
        };
        let host = |of: &Value| of["host"].as_str().map(str::to_ascii_lowercase);
        found["provider"] == identity["provider"]
            && found["accountId"] == identity["accountId"]
            && found["accountId"].is_string()
            && host(&found) == host(identity)
            && allowed(&*self.machines, &self.origin, target, write)
    }

    /// The origin keeps the threads linked to this pull request, and another machine read it:
    /// tell it what state was seen, without waiting.
    fn report(&self, asked: &Map<String, Value>, result: &Value) {
        let Some(state @ ("open" | "closed" | "merged")) = result["state"].as_str() else {
            return;
        };
        let mut reference = asked.clone();
        reference.shift_remove("allowStale");
        reference.shift_remove("expectedAccountId");
        let mut input = json!({"reference": reference, "state": state});
        if let Some(draft) = result["isDraft"].as_bool() {
            input["isDraft"] = json!(draft);
        }
        let call = Call::change(REPORT_STATE, input).within(REPORT);
        drop(self.ask(&self.origin, call));
    }

    /// Marking files as seen may have taken some of them even when it failed.
    async fn finish(&self, method: &str, asked: &Map<String, Value>, said: &Said) {
        if WRITES.contains(&method)
            && (said.answer.is_ok() || method == "pullRequests.setFilesViewed")
        {
            self.forget_changed(method, asked).await;
        }
    }
}

/// Sends one call of the app where it belongs, and says what came of it.
pub async fn send(
    machines: Rc<dyn Machines>,
    memory: Rc<RefCell<Memory>>,
    origin: String,
    call: Call,
) -> Said {
    let method = call.method;
    let send_by = WRITES.contains(&method).then(|| {
        let pressed = call.pressed_at().unwrap_or_else(|| machines.now());
        pressed.saturating_add(SEND_WITHIN)
    });
    let desk = Desk {
        machines,
        memory,
        origin,
        send_by,
    };
    let asked = reference(&call.payload).filter(|_| READS.contains(&method));
    let Some(asked) = asked else {
        return desk.place(call, None).await;
    };
    let shared = {
        let machines = &*desk.machines;
        let refused = desk
            .memory
            .borrow()
            .unsupported(&desk.origin, &repository_key(&asked));
        !refused
            && machines.known().iter().any(|id| {
                *id != desk.origin
                    && allowed(machines, &desk.origin, id, false)
                    && machines.connected(id)
            })
    };
    if !shared {
        return desk.plain(call).await;
    }
    // A machine may answer from what it kept: while another could answer afresh, ask for fresh.
    let may_be_old = call.payload["allowStale"] != json!(false);
    let mut payload = call.payload.clone();
    payload["allowStale"] = json!(false);
    let strict = call.to(payload);
    let mut source = Source {
        strict: strict.clone(),
        answer: None,
        lost: false,
    };
    let mut first = None;
    if desk.machines.local(&desk.origin) {
        first = source.get(&desk).await.ok();
    }
    let said = match first {
        Some(value) => desk.here(Ok(value)),
        None => desk.place(strict, Some((&mut source, &call))).await,
    };
    let kept = matches!(method, "pullRequests.summary" | "pullRequests.detail");
    if said.answer.is_err() && may_be_old && kept {
        return desk.plain(call).await;
    }
    said
}

/// The refusal of a call whose machine is not there: nothing was sent.
#[must_use]
pub fn not_sent() -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: NOT_CONNECTED.to_owned(),
    }
}
