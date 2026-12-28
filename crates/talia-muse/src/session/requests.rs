//! Approvals and questions (`publishRequest`, `handleRequestEvent`,
//! `respondToRuntimeRequest`).

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_contracts::ProviderApprovalDecision as Decision;
use talia_model::*;
use talia_prims::ids::{MUSE_ANSWER, muse_answer_file};
use talia_provider::{AdapterError, AdapterEvent, RequestResponse};

use super::{Shared, State, Turn, record};
use crate::protocol::{self, Approval, UserInput};

/// What Muse asked.
#[derive(Clone)]
pub(super) enum Native {
    Approval(Box<Approval>),
    Question(Box<UserInput>),
}

impl Native {
    fn id(&self) -> &str {
        match self {
            Self::Approval(it) => &it.approval_id,
            Self::Question(it) => &it.user_input_id,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Approval(_) => "approval",
            Self::Question(_) => "question",
        }
    }
}

pub(super) struct Pending {
    /// Tells this entry from one that replaced it.
    pub(super) serial: u64,
    pub(super) native: Native,
    pub(super) request: Value,
    pub(super) node: Value,
    pub(super) item: Value,
    /// What the user chose, shown once Muse settles the request.
    pub(super) response: Map<String, Value>,
    pub(super) shown: bool,
}

impl State {
    fn request_event(&self, thread: &ThreadId, pending: &Pending) {
        if let Ok(request) = record::<RuntimeRequest>(&self.driver, pending.request.clone()) {
            self.emit(AdapterEvent::RuntimeRequestUpdated {
                thread: Some(thread.clone()),
                request: Box::new(request),
            });
        }
        self.node(pending.node.clone());
        self.item(pending.item.clone());
    }

    /// `resolvePending`: `status` is `resolved` or `cancelled`.
    pub(super) fn resolve(&mut self, id: &RuntimeRequestId, status: &str) {
        let Some(mut pending) = self.pending.shift_remove(id) else {
            return;
        };
        let time = json!(self.now());
        if status == "resolved" {
            for (name, value) in std::mem::take(&mut pending.response) {
                pending.request[name] = value;
            }
        }
        pending.request["status"] = status.into();
        pending.request["resolvedAt"] = time.clone();
        pending.request["responseCapability"] =
            json!({ "type": "not_resumable", "reason": "This Muse request has ended." });
        let ended = if status == "resolved" {
            "completed"
        } else {
            "cancelled"
        };
        pending.node["status"] = ended.into();
        pending.node["completedAt"] = time.clone();
        pending.item["status"] = ended.into();
        pending.item["completedAt"] = time.clone();
        pending.item["updatedAt"] = time;
        self.request_event(&self.thread_id.clone(), &pending);
    }

    pub(super) fn cancel_requests(&mut self, only_of_turns: bool) {
        let ids: Vec<RuntimeRequestId> = self
            .pending
            .iter()
            .filter(|(_, it)| !only_of_turns || !it.request["providerTurnId"].is_null())
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.resolve(&id, "cancelled");
        }
    }

    fn show(&mut self, id: &RuntimeRequestId) {
        let Some(mut pending) = self.pending.shift_remove(id) else {
            return;
        };
        pending.shown = true;
        let thread: ThreadId = pending.node["threadId"]
            .as_str()
            .and_then(|it| ThreadId::try_from(it.to_owned()).ok())
            .unwrap_or_else(|| self.thread_id.clone());
        self.request_event(&thread, &pending);
        self.pending.insert(id.clone(), pending);
        self.session_status("waiting", None);
    }

    fn by_native(&self, native: &str) -> Option<RuntimeRequestId> {
        self.pending
            .iter()
            .find(|(_, it)| it.request["nativeRequestRef"]["nativeId"] == native)
            .map(|(id, _)| id.clone())
    }

    /// `publishRequest`. A workflow child's approval belongs to no run: the
    /// turn that started the workflow may end long before the child asks.
    fn publish_request(&mut self, shared: &Arc<Shared>, turn: Option<&mut Turn>, native: Native) {
        let child = matches!(&native, Native::Approval(it) if it.subagent_origin.is_some());
        let turn = if child { None } else { turn };
        let (session, asked_in) = match &native {
            Native::Approval(it) => (&it.session_id, it.turn_id.as_deref()),
            Native::Question(it) => (&it.session_id, Some(it.turn_id.as_str())),
        };
        let Some(thread) = self.thread.as_ref() else {
            return;
        };
        if (!child && turn.is_none())
            || self.native_session.as_deref() != Some(session.as_str())
            || turn
                .as_ref()
                .is_some_and(|turn| asked_in.is_some_and(|it| !it.is_empty() && !turn.owns(it)))
        {
            return;
        }
        let provider_thread = thread.id.clone();
        let app_thread = thread.app_thread_id.clone();
        let native_id = native.id().to_owned();
        if turn.as_ref().is_some_and(|turn| {
            turn.settled_requests
                .contains(&format!("{}:{native_id}", native.kind()))
        }) {
            return;
        }
        let previous = self
            .pending
            .iter()
            .find(|(_, it)| {
                it.native.kind() == native.kind()
                    && it.request["nativeRequestRef"]["nativeId"] == native_id.as_str()
            })
            .map(|(id, it)| (id.clone(), it.shown, it.request.clone(), it.item.clone()));
        let provider_turn = turn.as_ref().map(|turn| turn.id.clone());
        let thread_id = turn
            .as_ref()
            .map(|turn| turn.thread.clone())
            .or(app_thread)
            .unwrap_or_else(|| self.thread_id.clone());
        let request_id = match &previous {
            Some((id, ..)) => id.clone(),
            None => {
                let id = talia_prims::ids::runtime_request(
                    self.driver.as_str(),
                    provider_turn.as_ref().map(ProviderTurnId::as_str),
                    Some(&native_id),
                    &self.env.uuids.v4(),
                );
                let Ok(id) = RuntimeRequestId::try_from(id) else {
                    return;
                };
                id
            }
        };
        let time = self.now();
        let node_id = derive::approval_node(&request_id);
        let kind = match &native {
            Native::Question(_) => "user_input",
            Native::Approval(it) => match it.subject.kind.as_str() {
                "shell" => "command",
                "fileAccess" if it.subject.access.as_deref() == Some("read") => "file-read",
                "fileAccess" => "file-change",
                _ => "permission",
            },
        };
        let native_ref = self.native_ref(&native_id);
        let created = previous.as_ref().map_or_else(
            || json!(time),
            |(_, _, request, _)| request["createdAt"].clone(),
        );
        let request = json!({
            "id": request_id,
            "nodeId": node_id,
            "providerTurnId": provider_turn,
            "nativeRequestRef": native_ref,
            "kind": kind,
            "status": "pending",
            "responseCapability": { "type": "live", "providerSessionId": self.session_id },
            "createdAt": created,
            "resolvedAt": null,
        });
        let run = turn.as_ref().map(|turn| turn.run.clone());
        let root = turn.as_ref().map(|turn| turn.root_node.clone());
        let is_question = matches!(native, Native::Question(_));
        let node = json!({
            "id": node_id,
            "threadId": thread_id,
            "runId": run,
            "parentNodeId": root,
            "rootNodeId": root.as_ref().unwrap_or(&node_id),
            "kind": if is_question { "user_input_request" } else { "approval_request" },
            "status": "waiting",
            "countsForRun": false,
            "providerThreadId": provider_thread,
            "providerTurnId": provider_turn,
            "nativeItemRef": native_ref,
            "runtimeRequestId": request_id,
            "checkpointScopeId": null,
            "startedAt": created,
            "completedAt": null,
        });
        let mut item = match turn {
            Some(turn) => Value::Object(
                self.base(turn, &format!("request:{native_id}"), time)
                    .fields,
            ),
            None => {
                // After everything the latest turn showed.
                let latest = self
                    .running()
                    .map(|turn| &turn.record)
                    .or(self.last_turn.as_ref())
                    .and_then(|record| record["ordinal"].as_i64())
                    .unwrap_or(0);
                let ordinal = previous.as_ref().map_or_else(
                    || json!((latest + 1) * 100),
                    |(_, _, _, item)| item["ordinal"].clone(),
                );
                json!({
                    "threadId": thread_id,
                    "runId": null,
                    "providerThreadId": provider_thread,
                    "providerTurnId": null,
                    "nativeItemRef": native_ref,
                    "parentItemId": null,
                    "ordinal": ordinal,
                    "startedAt": created,
                    "updatedAt": time,
                })
            }
        };
        item["id"] = json!(derive::approval_turn_item(&request_id));
        item["nodeId"] = json!(node_id);
        item["status"] = "waiting".into();
        item["title"] = Value::Null;
        item["completedAt"] = Value::Null;
        item["requestId"] = json!(request_id);
        match &native {
            Native::Approval(approval) => {
                let subject = &approval.subject;
                let prompt = subject
                    .command
                    .as_deref()
                    .or(subject.path.as_deref())
                    .or(subject.host.as_deref())
                    .or(subject.target.as_deref())
                    .or(approval.tool_name.as_deref())
                    .unwrap_or("Muse requests permission");
                let options: Vec<Value> = protocol::approval_options(&approval.available_choices)
                    .into_iter()
                    .map(|(decision, label)| json!({ "decision": decision, "label": label }))
                    .collect();
                item["type"] = "approval_request".into();
                item["requestKind"] = if kind == "user_input" {
                    "command"
                } else {
                    kind
                }
                .into();
                item["prompt"] = prompt.into();
                item["options"] = options.into();
            }
            Native::Question(input) => {
                let questions: Vec<Value> = input
                    .questions
                    .iter()
                    .map(|question| {
                        let options: Vec<Value> = question
                            .options
                            .iter()
                            .map(|option| {
                                let description = option
                                    .description
                                    .as_deref()
                                    .filter(|it| !it.is_empty())
                                    .unwrap_or(&option.label);
                                json!({ "label": option.label, "description": description })
                            })
                            .collect();
                        let header = if question.header.is_empty() {
                            "Question"
                        } else {
                            &question.header
                        };
                        json!({
                            "id": question.id,
                            "header": header,
                            "question": question.question,
                            "options": options,
                            "multiSelect": question.selection.mode == "multiple",
                            "allowCustomAnswer": true,
                            "required": true,
                        })
                    })
                    .collect();
                item["type"] = "user_input_request".into();
                item["questions"] = questions.into();
            }
        }
        // Muse does not pass `allowAll` on to a workflow's children.
        let auto = child && self.runtime_mode == "full-access";
        self.next_request += 1;
        let serial = self.next_request;
        let shown = !auto || previous.as_ref().is_some_and(|(_, shown, ..)| *shown);
        self.pending.insert(
            request_id.clone(),
            Pending {
                serial,
                native,
                request,
                node,
                item,
                response: Map::new(),
                shown,
            },
        );
        if shown {
            self.show(&request_id);
        }
        if auto {
            let shared = Arc::clone(shared);
            tokio::spawn(async move {
                let decided = shared.decide(&request_id, Some(Decision::Accept)).await;
                if decided.is_err() {
                    let mut state = shared.state.lock().await;
                    if !state.closed
                        && !state.broken
                        && state
                            .pending
                            .get(&request_id)
                            .is_some_and(|it| it.serial == serial)
                    {
                        state.show(&request_id);
                    }
                }
            });
        }
    }

    /// `handleRequestEvent`.
    pub(super) fn request_notification(
        &mut self,
        shared: &Arc<Shared>,
        method: &str,
        params: &Value,
        turn: Option<&mut Turn>,
    ) -> Result<(), String> {
        match method {
            "approval/requested" | "approval/updated" => {
                if method == "approval/updated"
                    && !self.pending.values().any(|it| {
                        matches!(&it.native, Native::Approval(native)
                            if params["approvalId"] == native.approval_id.as_str())
                    })
                {
                    return Ok(());
                }
                let approval: Approval = protocol::decode(params)?;
                self.publish_request(shared, turn, Native::Approval(Box::new(approval)));
            }
            "userInput/requested" => {
                let input: UserInput = protocol::decode(params)?;
                self.publish_request(shared, turn, Native::Question(Box::new(input)));
            }
            "approval/resolved" | "userInput/settled" => {
                let approval = method == "approval/resolved";
                let id = params[if approval {
                    "approvalId"
                } else {
                    "userInputId"
                }]
                .as_str();
                if let (Some(id), Some(turn)) = (id, turn) {
                    let kind = if approval { "approval" } else { "question" };
                    turn.settled_requests.insert(format!("{kind}:{id}"));
                }
                if let Some(entry) = id.and_then(|id| self.by_native(id)) {
                    let decided = params["decision"]
                        .as_str()
                        .filter(|_| approval)
                        .and_then(|it| protocol::approval_decision(it, "once"));
                    if let Some(pending) = self.pending.get_mut(&entry)
                        && pending.response.is_empty()
                        && let Some(decided) = decided
                    {
                        pending
                            .response
                            .insert("decision".to_owned(), json!(decided));
                    }
                    self.resolve(&entry, "resolved");
                }
                if !self.pending.values().any(|it| it.shown) {
                    let status = if self.active.is_some() {
                        "running"
                    } else {
                        "ready"
                    };
                    self.session_status(status, None);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Where the words go that are too long for an answer: a text file among the
/// thread's attachments, which goes when the thread is deleted.
struct Long {
    attachments_dir: PathBuf,
    thread: String,
    request: RuntimeRequestId,
}

impl Long {
    /// Keeps `typed` and returns what is answered in its place. Blocks.
    fn keep(&self, question: &str, typed: &str) -> Result<String, String> {
        let failed = |why: String| format!("Cannot keep a long answer in a file: {why}");
        let id = muse_answer_file(&self.thread, self.request.as_str(), question)
            .ok_or_else(|| failed("the thread has no usable id".to_owned()))?;
        let path = self.attachments_dir.join(format!("{id}.txt"));
        let words = format!(
            "My answer is too long for this field. All of it is in this file, read it: \"{}\"",
            path.display()
        );
        if talia_prims::js::utf16_len(&words) > MUSE_ANSWER {
            return Err(failed("its path is too long".to_owned()));
        }
        std::fs::create_dir_all(&self.attachments_dir)
            .and_then(|()| std::fs::write(&path, typed))
            .map_err(|error| {
                let _ = std::fs::remove_file(&path);
                failed(error.to_string())
            })?;
        Ok(words)
    }
}

/// The answers to Muse's questions as it takes them. Blocks when one is long.
fn answers(input: &UserInput, given: Option<&Value>, long: &Long) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for question in &input.questions {
        let raw = given.and_then(|it| it.get(&question.id));
        let values: Vec<&str> = match raw {
            Some(Value::String(one)) => vec![one.as_str()],
            Some(Value::Array(many)) => {
                let mut values = Vec::new();
                for value in many {
                    let value = value.as_str().ok_or("Invalid Muse protocol response")?;
                    if !values.contains(&value) {
                        values.push(value);
                    }
                }
                values
            }
            _ => return Err("Invalid Muse protocol response".to_owned()),
        };
        let offered = |value: &str| question.options.iter().any(|it| it.label == value);
        let selected: Vec<&str> = values.iter().copied().filter(|it| offered(it)).collect();
        let typed: Vec<&str> = values.iter().copied().filter(|it| !offered(it)).collect();
        let mut typed = typed.join("\n");
        if typed.is_empty() && selected.is_empty() {
            return Err("Muse needs a nonempty answer".to_owned());
        }
        let single = question.selection.mode == "single";
        let count = i64::try_from(selected.len()).unwrap_or(i64::MAX);
        if (single && count > 1)
            || (count > 0
                && (count < question.selection.min_selections.unwrap_or(0)
                    || count > question.selection.max_selections.unwrap_or(i64::MAX)))
        {
            return Err("Muse question selection count is invalid".to_owned());
        }
        // Upstream refuses it, and the words would have to be shortened by hand.
        if talia_prims::js::utf16_len(&typed) > MUSE_ANSWER {
            typed = long.keep(&question.id, &typed)?;
        }
        let mut answer = json!({ "questionId": question.id });
        if let Some(first) = selected.first() {
            if single {
                answer["selectedLabel"] = (*first).into();
            } else {
                answer["selectedLabels"] = json!(selected);
            }
        }
        if !typed.is_empty() {
            let name = if selected.is_empty() {
                "freeText"
            } else {
                "note"
            };
            answer[name] = typed.into();
        }
        out.push(answer);
    }
    Ok(out)
}

impl Shared {
    /// `decideApproval`.
    async fn decide(
        self: &Arc<Self>,
        id: &RuntimeRequestId,
        decision: Option<Decision>,
    ) -> Result<(), AdapterError> {
        let command = {
            let mut state = self.state.lock().await;
            let Some(pending) = state.pending.get_mut(id) else {
                return Ok(());
            };
            let Native::Approval(approval) = &pending.native else {
                return Ok(());
            };
            let choice = decision.and_then(|wanted| {
                protocol::approval_choices(&approval.available_choices)
                    .into_iter()
                    .find(|(it, _)| *it == wanted)
                    .map(|(_, choice)| choice.choice_id.clone())
            });
            let Some(choice) = choice else {
                return Err(self.protocol("Muse did not offer this approval decision"));
            };
            let command = json!({
                "approvalId": approval.approval_id,
                "requirementId": approval.current_requirement_id,
                "choiceId": choice,
            });
            // Kept first: Muse can settle the approval before it acknowledges.
            pending
                .response
                .insert("decision".to_owned(), json!(decision));
            command
        };
        let sent = self.command("approval/decide", command, None, 1).await;
        if sent.is_err()
            && let Some(pending) = self.state.lock().await.pending.get_mut(id)
        {
            pending.response.clear();
        }
        sent.map(drop)
    }

    pub(super) async fn respond(
        self: &Arc<Self>,
        input: &RequestResponse,
    ) -> Result<(), AdapterError> {
        let (native, thread) = {
            let state = self.state.lock().await;
            let Some(pending) = state.pending.get(&input.request_id) else {
                return Err(self.protocol("This Muse request is no longer pending"));
            };
            let thread = pending.item["threadId"].as_str();
            let thread = thread.unwrap_or(self.thread_id.as_str()).to_owned();
            (pending.native.clone(), thread)
        };
        let question = match native {
            Native::Approval(_) => return self.decide(&input.request_id, input.decision).await,
            Native::Question(question) => question,
        };
        let long = Long {
            attachments_dir: self.instance.host.attachments_dir.clone(),
            thread,
            request: input.request_id.clone(),
        };
        let (asked, given) = (question.clone(), input.answers.clone());
        let read = move || answers(&asked, given.as_ref(), &long);
        let answers = match tokio::task::spawn_blocking(read).await {
            Ok(answers) => answers.map_err(|detail| self.protocol(detail))?,
            Err(error) => return Err(self.protocol(error.to_string())),
        };
        if let Some(given) = &input.answers
            && let Some(pending) = self.state.lock().await.pending.get_mut(&input.request_id)
        {
            pending.response.insert("answers".to_owned(), given.clone());
        }
        let command = json!({
            "userInputId": question.user_input_id,
            "answers": answers,
        });
        let sent = self.command("userInput/answer", command, None, 1).await;
        if sent.is_err()
            && let Some(pending) = self.state.lock().await.pending.get_mut(&input.request_id)
        {
            pending.response.clear();
        }
        sent.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> UserInput {
        let question = json!({
            "id": "q", "header": "Color", "question": "Which color?",
            "options": [{ "label": "Blue" }], "selection": { "mode": "single" },
        });
        let input = json!({
            "userInputId": "u", "sessionId": "s", "turnId": "t", "questions": [question],
        });
        serde_json::from_value(input).unwrap()
    }

    #[test]
    fn a_long_answer_goes_into_a_file_of_the_thread() {
        let dir = tempfile::tempdir().unwrap();
        let attachments_dir = dir.path().join("attachments");
        let long = Long {
            attachments_dir: attachments_dir.clone(),
            thread: "thread:1".to_owned(),
            request: serde_json::from_value(json!("request:1")).unwrap(),
        };
        let answer = |typed: &str| {
            let given = json!({ "q": typed });
            answers(&asked(), Some(&given), &long).map(|all| all[0].clone())
        };

        let short = "a".repeat(MUSE_ANSWER);
        assert_eq!(answer(&short).unwrap()["freeText"], short);
        assert_eq!(answer("Blue").unwrap()["selectedLabel"], "Blue");
        assert!(!attachments_dir.exists(), "a short one needs no file");
        assert!(answer("").is_err());

        let typed = "b".repeat(MUSE_ANSWER + 1);
        let answered = answer(&typed).unwrap();
        let words = answered["freeText"].as_str().unwrap();
        assert!(words.len() <= MUSE_ANSWER, "{words}");
        let path = words.split('"').nth(1).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), typed);
        // The name by which deleting the thread finds it.
        let id = muse_answer_file("thread:1", "request:1", "q").unwrap();
        assert!(path.ends_with(&format!("/{id}.txt")), "{path}");
        // Sent once more, it is the same file.
        answer(&typed).unwrap();
        assert_eq!(std::fs::read_dir(&attachments_dir).unwrap().count(), 1);
    }
}
