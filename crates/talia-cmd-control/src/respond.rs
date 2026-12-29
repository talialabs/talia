//! `runtime-request.respond`, `thread.user-input.dismiss` and
//! `runtime-request.delivery.fail` (`Orchestrator.ts:13506-14076`).
//!
//! A live request is answered by an effect that reaches the waiting agent. A
//! question whose agent no longer waits is answered with a message.

use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ConversationMessageRole as Role,
    OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2ExecutionNodeStatus as NodeStatus,
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2RuntimeRequestKind as RequestKind,
    OrchestrationV2RuntimeRequestKindVariant1 as OtherRequestKind,
    OrchestrationV2RuntimeRequestResponseCapability as Capability,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2TurnItemError as ErrorItem, OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2TurnItemUserMessage as UserMessage,
    OrchestrationV2UserInputQuestion as Question,
    OrchestrationV2UserMessageInputIntent as InputIntent, ProviderUserInputAnswers,
    TrimmedNonEmptyString, UserInputAttachmentAnswerPayload as AnswerPayload, UserInputAttachments,
};
use talia_kernel::{Decide, DispatchError, EffectRequest, RecordFilter};
use talia_model::*;
use talia_prims::answer_files;
use talia_rules::{TurnItemFields, resolve_project_provider_instance_enabled};

use crate::Services;
use crate::support::*;

/// A request for answers, not for an approval.
const QUESTION: RequestKind = RequestKind::Variant1(OtherRequestKind::UserInput);

/// What `runtime-request.respond` carries.
#[derive(Default)]
pub(crate) struct Answer<'a> {
    pub decision: Option<ProviderApprovalDecision>,
    pub feedback: Option<&'a str>,
    pub answers: Option<&'a ProviderUserInputAnswers>,
    pub model_selection: Option<&'a ModelSelection>,
    pub attachments: Option<&'a UserInputAttachments>,
    pub created_by: Option<Actor>,
    pub creation_source: Option<CreationSource>,
}

/// A request with the node, the card and the live session it belongs to
/// (`getRuntimeResponseContext`, `ProjectionStore.ts:8866-8920`).
struct Asked {
    request: RuntimeRequest,
    node: Option<Node>,
    item: Option<TurnItem>,
    /// The session of a live request, while its record exists.
    session: Option<ProviderSession>,
}

async fn asked(
    cx: &Decide<'_>,
    thread_id: &ThreadId,
    request_id: &RuntimeRequestId,
) -> Result<Option<Asked>, DispatchError> {
    let requests = cx.records(
        thread_id,
        &[RecordField::RuntimeRequests],
        RecordFilter::default(),
    );
    let requests = requests.await?.runtime_requests;
    let Some(request) = requests.into_iter().find(|found| found.id == *request_id) else {
        return Ok(None);
    };
    let filter = RecordFilter {
        node_ids: Some(vec![request.node_id.clone()]),
        ..RecordFilter::default()
    };
    let nodes = cx.records(thread_id, &[RecordField::Nodes], filter);
    let node = nodes.await?.nodes.into_iter().next();
    let filter = RecordFilter {
        turn_item_types: Some(vec!["approval_request", "user_input_request"]),
        turn_item_request_ids: Some(vec![request.id.clone()]),
        ..RecordFilter::default()
    };
    let items = cx.records(thread_id, &[RecordField::TurnItems], filter);
    let item = (items.await?.turn_items.into_iter())
        .filter(|item| item.node_id() == Some(&request.node_id))
        .min_by_key(TurnItemFields::ordinal);
    let session = match &request.response_capability {
        Capability::Live(live) => {
            let fields = [RecordField::ProviderSessions];
            let found = cx.records(thread_id, &fields, RecordFilter::default());
            let mut sessions = found.await?.provider_sessions.into_iter();
            sessions.find(|session| session.id == live.provider_session_id)
        }
        _ => None,
    };
    Ok(Some(Asked {
        request,
        node,
        item,
        session,
    }))
}

/// Answers a pending request.
pub(crate) async fn respond(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    request_id: &RuntimeRequestId,
    answer: Answer<'_>,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let Some(asked) = asked(cx, &thread_id, request_id).await? else {
        let why = format!("Runtime request {request_id} was not found.");
        return Err(failed(cx, command, why));
    };
    let request = &asked.request;
    if request.status != RequestStatus::Pending {
        let status = request.status.as_str();
        let why = format!("Runtime request {request_id} is {status}.");
        return Err(failed(cx, command, why));
    }
    let live = match &request.response_capability {
        Capability::NotResumable(gone) => return Err(failed(cx, command, gone.reason.clone())),
        Capability::Live(live) => Some(live),
        Capability::Message(_) => None,
    };
    if let Some(feedback) = answer.feedback {
        let supported = live.is_some_and(|live| value(&live.supports_feedback) == Some(&true));
        if !supported
            || request.kind == QUESTION
            || answer.decision != Some(ProviderApprovalDecision::Decline)
            || feedback.trim().is_empty()
        {
            let why = "Feedback requires a live approval that supports it and a decline decision.";
            return Err(failed(cx, command, why));
        }
    }
    if live.is_some()
        && let Some(limit) = cx.mode_limit
    {
        refuse_above(cx, command, &asked, limit).await?;
    }
    if let Some(live) = live
        && asked.session.is_none()
    {
        let why = format!(
            "Provider session {} was not found.",
            live.provider_session_id
        );
        return Err(failed(cx, command, why));
    }
    let answers = match answer.answers {
        Some(answers) if request.kind == QUESTION => {
            Some(flatten(answers).map_err(|why| failed(cx, command, why))?)
        }
        answers => answers.cloned(),
    };
    if answer.decision == Some(ProviderApprovalDecision::AcceptAlways)
        && !cx.can_remember_project_approval
        && let Some(TurnItem::ApprovalRequest(card)) = &asked.item
        && value(&card.options).is_some_and(|options| {
            options.iter().any(|option| {
                option.decision == ProviderApprovalDecision::AcceptAlways && option.scope.is_some()
            })
        })
    {
        let why = "Changing project tool approvals requires permission to change settings.";
        return Err(failed(cx, command, why));
    }
    let questions = match &asked.item {
        Some(TurnItem::UserInputRequest(card)) => Some(card.questions.as_slice()),
        _ => None,
    };
    // Adapters forward answer keys verbatim, so a key that names no question is
    // lost silently.
    if live.is_some()
        && let (Some(questions), Some(answers)) = (questions, &answers)
        && let Some(unknown) =
            (answers.keys()).find(|key| !questions.iter().any(|q| q.id.as_str() == key.as_str()))
    {
        let why =
            format!("No question has the id \"{unknown}\". Key each answer by a question id.");
        return Err(failed(cx, command, why));
    }
    let cancelled = matches!(
        answer.decision,
        Some(ProviderApprovalDecision::Decline | ProviderApprovalDecision::Cancel)
    );
    let by_message = live.is_none();
    let mut answer_model = None;
    let mut replies: Vec<String> = Vec::new();
    if by_message && !cancelled {
        let Some(questions) = questions else {
            let why = "The question for this request was not found.";
            return Err(failed(cx, command, why));
        };
        answer_model = check_thread(services, cx, command, answer.model_selection).await?;
        replies = message_replies(questions, answers.as_ref(), answer.attachments)
            .map_err(|why| failed(cx, command, why))?;
    }
    if !by_message
        && !cancelled
        && let Some(questions) = questions
    {
        for question in questions {
            let answer = answers.as_ref().and_then(|a| a.get(question.id.as_str()));
            if let Some(answer) = answer.filter(|answer| is_answer(answer)) {
                replies.push(format!(
                    "{}\n{}",
                    question.question.as_str(),
                    reply_text(question, answer)
                ));
            }
        }
    }

    let now = cx.now();
    record_reply(cx, command, &asked, &answer, &replies, now).await?;
    let node = asked.node.as_ref();
    let run_id = node.and_then(|node| node.run_id.as_ref());
    let session = asked.session.as_ref();
    let mut resolved = request.clone();
    resolved.status = RequestStatus::Resolved;
    resolved.resolved_at = Some(now);
    if let Some(decision) = answer.decision {
        resolved.decision = Some(Some(decision));
    }
    if let Some(feedback) = answer.feedback {
        resolved.feedback = Some(Some(feedback.to_owned()));
    }
    if let Some(answers) = &answers {
        resolved.answers = Some(Some(answers.clone()));
    }
    let by_session = |scope: Scope| {
        scope
            .driver(session.map(|session| &session.driver))
            .instance(session.map(|session| &session.provider_instance_id))
    };
    let scope = by_session(
        Scope::new(thread_id.clone(), now)
            .run(run_id)
            .node(Some(&request.node_id)),
    );
    scope.emit(cx, EventBody::RuntimeRequestUpdated(Box::new(resolved)));
    if let Some(node) = node {
        let mut ended = node.clone();
        ended.status = if cancelled {
            NodeStatus::Cancelled
        } else {
            NodeStatus::Completed
        };
        ended.completed_at = Some(now);
        let scope = by_session(
            Scope::new(thread_id.clone(), now)
                .run(node.run_id.as_ref())
                .node(Some(&node.id)),
        );
        scope.emit(cx, EventBody::NodeUpdated(Box::new(ended)));
    }
    if let Some(item) = &asked.item {
        let status = if cancelled {
            ItemStatus::Cancelled
        } else {
            ItemStatus::Completed
        };
        let mut card = close(item, status, now);
        if let TurnItem::UserInputRequest(card) = &mut card
            && let Some(answers) = &answers
        {
            let texts = (card.questions.iter())
                .map(|q| (q.id.as_str().to_owned(), q.question.as_str().to_owned()));
            card.question_answer = Some(Some(AnswerPayload {
                request_id: TrimmedNonEmptyString::new(request_id.as_str())
                    .map_err(|error| failed(cx, command, error.to_string()))?,
                question_text_by_id: Some(Some(texts.collect())),
                answers: answers.clone(),
                attachments_by_question_id: answer.attachments.cloned().unwrap_or_default(),
            }));
        }
        let scope = by_session(
            Scope::new(thread_id.clone(), now)
                .run(item.run_id())
                .node(item.node_id()),
        );
        scope.item(cx, card);
    }

    if by_message {
        if cancelled {
            return Ok(());
        }
        return send_answer(
            services,
            cx,
            command,
            request_id,
            &answer,
            replies.join("\n\n"),
            answer_model,
        )
        .await;
    }
    let Some(live) = live else { return Ok(()) };
    if request.kind == QUESTION && !cancelled {
        let thread = cx.reads.find_thread(&thread_id).await;
        let thread = thread.map_err(|error| projection(&thread_id, error))?;
        if let Some(thread) = thread
            && value(&thread.snoozed_until).is_some()
        {
            let mut awake = thread.clone();
            awake.snoozed_until = Some(None);
            awake.snoozed_at = Some(None);
            awake.updated_at = now;
            let scope =
                Scope::new(thread_id.clone(), now).instance(Some(&thread.provider_instance_id));
            scope.emit(cx, EventBody::ThreadUnsnoozed(Box::new(awake)));
        }
    }
    cx.effect(
        command,
        &format!("runtime-request.respond:{request_id}"),
        EffectRequest::RequestRespond {
            provider_session_id: live.provider_session_id.clone(),
            request_id: request_id.clone(),
            decision: answer.decision,
            feedback: answer.feedback.map(str::to_owned),
            answers: answers.map(|answers| json!(answers)),
        },
    );
    Ok(())
}

/// `DispatchModeLimit`: the answer goes into the turn that asked, which keeps
/// the modes it started with.
async fn refuse_above(
    cx: &Decide<'_>,
    command: &Command,
    asked: &Asked,
    limit: (RuntimeMode, ProviderInteractionMode),
) -> Result<(), DispatchError> {
    let fields = [RecordField::Runs, RecordField::Attempts];
    let records = cx.records(command.thread_id(), &fields, RecordFilter::default());
    let records = records.await?;
    let run_id = asked.node.as_ref().and_then(|node| node.run_id.as_ref());
    let run = records.runs.iter().find(|run| Some(&run.id) == run_id);
    let attempt = run.and_then(|run| {
        let attempts = records.attempts.iter();
        { attempts }.find(|a| Some(&a.id) == run.active_attempt_id.as_ref())
    });
    let started = attempt.and_then(|attempt| value(&attempt.started_modes));
    let (runtime_mode, interaction_mode) = started.map_or(
        (RuntimeMode::FullAccess, ProviderInteractionMode::Default),
        |modes| (modes.runtime_mode, modes.interaction_mode),
    );
    let rank = |mode: RuntimeMode| match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    };
    let above = if rank(runtime_mode) > rank(limit.0) {
        "runtime"
    } else if interaction_mode == ProviderInteractionMode::Default
        && limit.1 == ProviderInteractionMode::Plan
    {
        "interaction"
    } else {
        return Ok(());
    };
    Err(DispatchError::AboveModeLimit {
        command_id: command.command_id().clone(),
        thread_id: command.thread_id().clone(),
        mode: above,
        runtime_mode,
        interaction_mode,
    })
}

/// `string | string[] | { answers: string[] }` with the last form unwrapped.
fn flatten(answers: &ProviderUserInputAnswers) -> Result<ProviderUserInputAnswers, String> {
    let strings = |value: &Value| {
        let entries = value.as_array();
        entries.is_some_and(|entries| entries.iter().all(Value::is_string))
    };
    let mut flat = answers.clone();
    for (key, value) in &mut flat {
        if value.is_string() || strings(value) {
            continue;
        }
        match value.get("answers").filter(|inner| strings(inner)) {
            Some(inner) => *value = inner.clone(),
            None => {
                let key = json!(key);
                return Err(format!("Expected string | array | object\n  at [{key}]"));
            }
        }
    }
    Ok(flat)
}

/// `isMessageQuestionAnswer`: text, or a list of texts, none of them blank.
fn is_answer(value: &Value) -> bool {
    let text = |value: &Value| value.as_str().is_some_and(|text| !text.trim().is_empty());
    match value {
        Value::Array(entries) => !entries.is_empty() && entries.iter().all(text),
        other => text(other),
    }
}

/// The chosen options' labels, or the text as typed (`formatQuestionReplyText`).
/// Upstream does not find the label of a choice with files under it.
fn reply_text(question: &Question, answer: &Value) -> String {
    let label = |entry: &Value| {
        let entry = entry.as_str().unwrap_or_default();
        let (given, files) = answer_files::split(entry);
        let chosen = question.options.iter();
        let chosen = { chosen }.find(|o| value(&o.value).map(String::as_str) == Some(given));
        chosen.map_or_else(
            || entry.to_owned(),
            |option| format!("{}{files}", option.label.as_str()),
        )
    };
    let text = match answer {
        Value::Array(entries) => entries.iter().map(label).collect::<Vec<_>>().join(", "),
        other => label(other),
    };
    text.trim().to_owned()
}

/// Whether the thread can take the answer as a message. Returns the model the
/// message is sent with, which only an idle thread may change.
async fn check_thread(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    selection: Option<&ModelSelection>,
) -> Result<Option<ModelSelection>, DispatchError> {
    let statuses = match selection {
        Some(_) => vec![
            RunStatus::Preparing,
            RunStatus::Starting,
            RunStatus::Running,
            RunStatus::Waiting,
            RunStatus::Queued,
        ],
        None => Vec::new(),
    };
    let filter = RecordFilter {
        run_statuses: Some(statuses),
        ..RecordFilter::default()
    };
    let records = cx.records(command.thread_id(), &[RecordField::Runs], filter);
    let records = records.await?;
    let thread = &records.thread;
    if let Some(handoff) = value(&thread.handoff) {
        let handoff = json!(handoff);
        let departed = handoff["state"] == "departed";
        if departed || handoff["state"] == "departing" {
            return Err(DispatchError::ThreadMoved {
                command_id: command.command_id().clone(),
                thread_id: command.thread_id().clone(),
                label: handoff["label"].as_str().unwrap_or_default().to_owned(),
                departed,
            });
        }
    }
    let selection = selection.filter(|_| records.runs.is_empty()).cloned();
    if let Some(settings) = services.settings.get() {
        let instance = selection
            .as_ref()
            .map_or(&thread.provider_instance_id, |s| &s.instance_id);
        if !resolve_project_provider_instance_enabled(
            &settings.current(),
            Some(thread.project_id.as_str()),
            instance.as_str(),
        ) {
            let why = "The provider for this project is disabled.";
            return Err(failed(cx, command, why));
        }
    }
    Ok(selection)
}

/// One block of the reply per question, or why the answers cannot be sent.
fn message_replies(
    questions: &[Question],
    answers: Option<&ProviderUserInputAnswers>,
    attachments: Option<&UserInputAttachments>,
) -> Result<Vec<String>, &'static str> {
    const UNANSWERED: &str = "Answer each question before sending.";
    let asked = |key: &str| questions.iter().any(|q| q.id.as_str() == key);
    let entries = answers.into_iter().flatten();
    if !{ entries }.all(|(key, answer)| asked(key) || is_answer(answer)) {
        return Err(UNANSWERED);
    }
    let mut replies = Vec::new();
    for question in questions {
        let text = question.question.as_str();
        let answer = answers.and_then(|answers| answers.get(question.id.as_str()));
        if value(&question.multi_select) == Some(&true)
            && value(&question.required) != Some(&true)
            && answer.and_then(Value::as_array).is_some_and(Vec::is_empty)
        {
            replies.push(format!("{text}\nNone selected"));
            continue;
        }
        match answer.filter(|answer| is_answer(answer)) {
            Some(answer) => replies.push(format!("{text}\n{}", reply_text(question, answer))),
            // Clients send "" for a skipped optional question or an answer that
            // is only attachments.
            None => {
                let attached = attachments.and_then(|a| a.get(question.id.as_str()));
                if attached.is_some_and(|attached| !attached.is_empty()) {
                    replies.push(text.to_owned());
                } else if value(&question.required) != Some(&false) {
                    return Err(UNANSWERED);
                }
            }
        }
    }
    if replies.is_empty() {
        return Err("Enter an answer before sending.");
    }
    Ok(replies)
}

/// Records the reply in the conversation for every client, without sending a
/// prompt: a live answer already reaches the agent. Without a stamped responder
/// the answer stays only on the question, as nobody's message.
async fn record_reply(
    cx: &mut Decide<'_>,
    command: &Command,
    asked: &Asked,
    answer: &Answer<'_>,
    replies: &[String],
    now: Timestamp,
) -> Result<(), DispatchError> {
    let request = &asked.request;
    let live = matches!(request.response_capability, Capability::Live(_));
    let (prefix, text, created_by, creation_source) = match (answer.feedback, answer.created_by) {
        (Some(feedback), _) => (
            "approval-feedback",
            feedback.to_owned(),
            Actor::User,
            CreationSource::Server,
        ),
        (None, Some(created_by)) if live && !replies.is_empty() => (
            "async-answer",
            replies.join("\n\n"),
            created_by,
            answer.creation_source.unwrap_or(CreationSource::Server),
        ),
        _ => return Ok(()),
    };
    let message_id = MessageId::new(format!("{prefix}:{}", request.id))
        .map_err(|error| failed(cx, command, error.to_string()))?;
    let thread_id = command.thread_id().clone();
    let node = asked.node.as_ref();
    let run_id = node.and_then(|node| node.run_id.clone());
    let scope = Scope::new(thread_id.clone(), now)
        .run(run_id.as_ref())
        .node(Some(&request.node_id));
    let message = Message {
        notification: None,
        created_by,
        creation_source,
        scheduled_task_id: None,
        follows_thread_selection: None,
        sender_thread_id: None,
        linked_sender: None,
        idle_compaction: None,
        workflow_script: None,
        retry_of_run_id: None,
        id: message_id.clone(),
        thread_id: thread_id.clone(),
        run_id: run_id.clone(),
        node_id: Some(request.node_id.clone()),
        role: Role::User,
        text: text.clone(),
        context: None,
        attachments: Vec::new(),
        media_sizes: None,
        streaming: false,
        created_at: now,
        updated_at: now,
        delegated_completion: None,
    };
    scope.emit(cx, EventBody::MessageUpdated(Box::new(message)));
    let ordinal = next_ordinal(cx, &thread_id, []).await?;
    let provider_thread_id = (asked.item.as_ref())
        .and_then(|item| item.provider_thread_id().cloned())
        .or_else(|| node.and_then(|node| node.provider_thread_id.clone()));
    let item = TurnItem::UserMessage(Box::new(UserMessage {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::user_turn_item(&message_id),
        thread_id,
        run_id,
        node_id: Some(request.node_id.clone()),
        provider_thread_id,
        provider_turn_id: request.provider_turn_id.clone(),
        native_item_ref: None,
        parent_item_id: None,
        ordinal,
        status: ItemStatus::Completed,
        title: None,
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        created_by,
        creation_source,
        r#type: Default::default(),
        message_id,
        scheduled_task_id: None,
        sender_thread_id: None,
        linked_sender: None,
        idle_compaction: None,
        workflow_script: None,
        retry_of_run_id: None,
        fresh_context: None,
        input_intent: InputIntent::Steer,
        text,
        text_omitted: None,
        context: None,
        attachments: Vec::new(),
        model_switch: None,
    }));
    scope.item(cx, item);
    Ok(())
}

/// Sends the answer as a message: into the running turn when its agent takes
/// steering, else after it.
async fn send_answer(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    request_id: &RuntimeRequestId,
    answer: &Answer<'_>,
    text: String,
    model: Option<ModelSelection>,
) -> Result<(), DispatchError> {
    let mode = match steerable_run(services, cx, command.thread_id()).await? {
        Some(run_id) => json!({ "type": "steer_active", "targetRunId": run_id }),
        None => json!({ "type": "queue_after_active" }),
    };
    let attachments: Vec<_> = (answer.attachments.into_iter().flatten())
        .flat_map(|(_, attachments)| attachments)
        .collect();
    // A person's answer keeps their client so it counts like a typed reply.
    let source = match answer.created_by {
        Some(Actor::User) => answer.creation_source.unwrap_or(CreationSource::Server),
        _ => CreationSource::Server,
    };
    let mut message = json!({
        "type": "message.dispatch",
        "commandId": command.command_id(),
        "threadId": command.thread_id(),
        "messageId": format!("async-answer:{request_id}"),
        "text": text,
        "attachments": attachments,
        "createdBy": "user",
        "creationSource": source,
        "dispatchMode": mode,
    });
    if let Some(model) = model {
        message["modelSelection"] = json!(model);
    }
    let message: ClientCommand =
        serde_json::from_value(message).map_err(|error| failed(cx, command, error.to_string()))?;
    cx.preserve_queue_hold = true;
    let sent = cx.nested(&Command::from(message)).await;
    cx.preserve_queue_hold = false;
    sent
}

/// The running run whose turn can be steered now (`getRunningTurnContext`).
async fn steerable_run(
    services: &Services,
    cx: &Decide<'_>,
    thread_id: &ThreadId,
) -> Result<Option<RunId>, DispatchError> {
    let filter = RecordFilter {
        run_statuses: Some(vec![RunStatus::Running]),
        ..RecordFilter::default()
    };
    let runs = cx.records(thread_id, &[RecordField::Runs], filter);
    let Some(run) = runs.await?.runs.into_iter().min_by_key(|run| run.ordinal) else {
        return Ok(None);
    };
    let Some(provider_thread_id) = run.provider_thread_id.clone() else {
        return Ok(None);
    };
    let filter = RecordFilter {
        provider_thread_ids: Some(vec![provider_thread_id.clone()]),
        provider_turn_attempt_ids: Some(run.active_attempt_id.iter().cloned().collect()),
        ..RecordFilter::default()
    };
    let fields = [RecordField::ProviderThreads, RecordField::ProviderTurns];
    let records = cx.records(thread_id, &fields, filter).await?;
    let turn = records.provider_turns.iter().any(|turn| {
        turn.provider_thread_id == provider_thread_id
            && Some(&turn.node_id) == run.root_node_id.as_ref()
            && turn.status == talia_contracts::OrchestrationV2ProviderTurnStatus::Running
    });
    let threads = records.provider_threads.iter();
    let owner = { threads }.find(|thread| thread.id == provider_thread_id);
    let session_id = owner.and_then(|thread| thread.provider_session_id.as_ref());
    if !turn {
        return Ok(None);
    }
    let session = live_session(services, session_id).await;
    let steers = session.is_some_and(|session| {
        let capabilities = &session.provider_session().capabilities;
        capabilities.turns.supports_active_steering
    });
    Ok(steers.then_some(run.id))
}

/// `thread.user-input.dismiss`: only a question answered with a message can be
/// dropped; a live one holds its turn.
pub(crate) async fn dismiss(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    request_id: &RuntimeRequestId,
) -> Result<(), DispatchError> {
    let found = asked(cx, command.thread_id(), request_id).await?;
    let request = found.map(|asked| asked.request);
    let Some(request) = request.filter(|r| r.status == RequestStatus::Pending) else {
        return Err(failed(
            cx,
            command,
            "This question has already been answered.",
        ));
    };
    let by_message = matches!(request.response_capability, Capability::Message(_));
    if request.kind != QUESTION || !by_message {
        let why = "This question needs an answer. Answer it or stop the turn.";
        return Err(failed(cx, command, why));
    }
    let answer = Answer {
        decision: Some(ProviderApprovalDecision::Cancel),
        ..Answer::default()
    };
    respond(services, cx, command, request_id, answer).await
}

/// Delivering an answer failed for the last time. The answer stays recorded and
/// the timeline shows the failure, not a run that spins with no question.
pub(crate) async fn delivery_failed(
    cx: &mut Decide<'_>,
    command: &Command,
    request_id: &RuntimeRequestId,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let thread = cx.reads.find_thread(&thread_id).await;
    let thread = thread.map_err(|error| projection(&thread_id, error))?;
    let Some(thread) = thread.filter(|thread| thread.deleted_at.is_none()) else {
        return Ok(());
    };
    let found = asked(cx, &thread_id, request_id).await?;
    let Some(node) = found.and_then(|asked| asked.node) else {
        return Ok(());
    };
    let now = cx.now();
    let ordinal = next_ordinal(cx, &thread_id, []).await?;
    let id = TurnItemId::new(format!(
        "turn-item:runtime-request-delivery-failure:{request_id}"
    ));
    let message = TrimmedNonEmptyString::new(
        "T3 Code could not confirm that your answer reached the agent. If the run stays stuck, \
         stop it and try again.",
    );
    let (Ok(id), Ok(message)) = (id, message) else {
        return Ok(());
    };
    let item = TurnItem::Error(Box::new(ErrorItem {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id,
        thread_id: thread_id.clone(),
        run_id: node.run_id.clone(),
        node_id: Some(node.id.clone()),
        provider_thread_id: node.provider_thread_id.clone(),
        provider_turn_id: node.provider_turn_id.clone(),
        native_item_ref: None,
        parent_item_id: None,
        ordinal,
        status: ItemStatus::Failed,
        title: Some("Answer delivery not confirmed".to_owned()),
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        r#type: Default::default(),
        failure: ProviderFailure {
            class: FailureClass::TransportError,
            message,
            code: None,
            retryable: None,
            reset_at: None,
            verification_url: None,
        },
        retry: None,
    }));
    let scope = Scope::new(thread_id, now)
        .run(node.run_id.as_ref())
        .node(Some(&node.id))
        .instance(Some(&thread.provider_instance_id));
    scope.item(cx, item);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_recorded_by_its_label_with_its_files_under_it() {
        let question: Question = serde_json::from_value(json!({
            "id": "color", "header": "Color", "question": "Which one?", "multiSelect": false,
            "options": [
                {"label": "Red", "description": "Red", "value": "option_1"},
                {"label": "Blue", "description": "Blue"},
            ],
        }))
        .unwrap();
        let file = answer_files::line("image", "a.png", "/files/a.png", None).unwrap();
        let said = |answer: Value| reply_text(&question, &answer);
        for (given, label) in [
            ("option_1", "Red"),
            ("Blue", "Blue"),
            ("My\n\nown", "My\n\nown"),
            ("option_1\n\nor not", "option_1\n\nor not"),
        ] {
            assert_eq!(said(json!(given)), label);
            let with_file = json!(format!("{given}\n\n{file}"));
            assert_eq!(said(with_file), format!("{label}\n\n{file}"));
        }
        assert_eq!(said(json!(["option_1", file])), format!("Red, {file}"));
    }
}
