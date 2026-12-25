//! What the pipeline needs to know about single commands.

use talia_contracts::{
    ChatAttachment, OrchestrationV2CommandMessageDispatch as MessageDispatch,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandThreadMetadataUpdateContinuation as Continuation,
};
use talia_kernel::DispatchError;
use talia_model::*;
use talia_rules as rules;

/// A field that is there and not `undefined`.
pub fn set<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref()?.as_ref()
}

pub fn client(command: &Command) -> Option<&ClientCommand> {
    match command {
        Command::Client(command) => Some(command),
        _ => None,
    }
}

/// The threads whose transcript a command needs (`existingThreadIdsForCommand`,
/// `ThreadManagementService.ts:134-168`). Read state is kept without it, and
/// upstream's settlement sweep sends `thread.auto-settle` to the orchestrator,
/// past that step. It matters: a transcript converted after a thread settled
/// moves its `updatedAt` back to the old time, one converted before does not.
pub fn spoken_in(command: &Command) -> Vec<&ThreadId> {
    let thread = command.thread_id();
    let other = match client(command) {
        Some(ClientCommand::ThreadCreate(_))
        | Some(ClientCommand::ThreadVisit(_))
        | Some(ClientCommand::ThreadMarkUnread(_))
        | Some(ClientCommand::ThreadAutoSettle(_)) => return Vec::new(),
        Some(ClientCommand::ThreadFork(fork)) => return vec![&fork.source_thread_id],
        Some(ClientCommand::ThreadMergeBack(merge)) => Some(&merge.source_thread_id),
        Some(ClientCommand::ThreadCreatedRecord(record)) => Some(&record.target_thread_id),
        _ => None,
    };
    let other = other.filter(|other| *other != thread);
    std::iter::once(thread).chain(other).collect()
}

/// Commands that may change nothing and still succeed (`Orchestrator.ts:19463-19487`).
pub fn may_change_nothing(command: &Command) -> bool {
    match command {
        Command::InterruptEvenIfSettled(_) => true,
        Command::Internal(command) => matches!(
            command.as_ref(),
            InternalCommand::ThreadBackgroundWorkSettle { .. }
                | InternalCommand::ThreadInterruptUnresponsive { .. }
                | InternalCommand::ThreadPullRequestWatchChecksReopen { .. }
        ),
        Command::Client(command) => match command.as_ref() {
            ClientCommand::ThreadVisit(_)
            | ClientCommand::ThreadPullRequestWatch(_)
            | ClientCommand::ThreadStop(_)
            | ClientCommand::SubagentStop(_)
            | ClientCommand::ThreadGuestShareClose(_)
            | ClientCommand::QueuedRunReorder(_)
            | ClientCommand::ThreadGroupSet(_) => true,
            ClientCommand::ThreadDelete(delete) => set(&delete.only_if_unused) == Some(&true),
            _ => is_unobserved_acknowledgement(command),
        },
    }
}

pub fn is_unobserved_acknowledgement(command: &ClientCommand) -> bool {
    matches!(
        command,
        ClientCommand::DelegatedTaskCompletionDeliveryAcknowledge(done)
            if done.observed_by_run_id.is_none()
    )
}

/// `mayHaveClaimedFiles`: the caller releases claimed files on a sure refusal.
pub fn may_have_claimed_files(command: &Command) -> bool {
    match client(command) {
        Some(ClientCommand::QueuedRunEdit(_)) => true,
        Some(ClientCommand::MessageDispatch(message)) => !message.attachments.is_empty(),
        Some(ClientCommand::RuntimeRequestRespond(answer)) => {
            set(&answer.attachments_by_question_id)
                .is_some_and(|files| files.values().any(|files| !files.is_empty()))
        }
        _ => false,
    }
}

/// Refusals that depend on something the user can change. Recording one would
/// refuse the retry too.
pub fn is_recorded(command: &Command, error: &DispatchError) -> bool {
    let passing = matches!(
        error,
        DispatchError::AboveModeLimit { .. }
            | DispatchError::AboveCeiling { .. }
            | DispatchError::SteerBlockedByQuestion { .. }
    );
    // The steer was accepted before; its pending message is sent again.
    let follow_up = message(command).is_some_and(|m| set(&m.steer_follow_up_of_run_id).is_some());
    !passing && !follow_up
}

pub fn message(command: &Command) -> Option<&MessageDispatch> {
    match client(command)? {
        ClientCommand::MessageDispatch(message) => Some(message),
        _ => None,
    }
}

/// A send that must wait behind the queue (`Orchestrator.ts:19440-19455`).
pub fn starts_the_queue_first(command: &Command) -> bool {
    message(command).is_some_and(|message| {
        set(&message.restart_continuation_of_run_id).is_none()
            && set(&message.steer_follow_up_of_run_id).is_none()
            && matches!(
                message.dispatch_mode,
                DispatchMode::StartImmediately(_)
                    | DispatchMode::QueueAfterActive(_)
                    | DispatchMode::DeferStart(_)
            )
    })
}

/// The command sends a message to its thread, and the message may start a new
/// turn of a task the thread's parent delegated. `None`: it sends none.
pub fn sends_followup(command: &Command) -> Option<bool> {
    match client(command)? {
        ClientCommand::MessageDispatch(message) => {
            Some(rules::may_start_subagent_followup(message))
        }
        // `metadataUpdateContinuation`: the message an agent leaves for itself.
        ClientCommand::ThreadMetadataUpdate(update) => match set(&update.continuation)? {
            Continuation::Variant0(message) => {
                Some(!rules::is_compaction_command(&message.text, &[]))
            }
            Continuation::Variant1(_) => Some(true),
        },
        _ => None,
    }
}

/// The command keeps its place among those of its client: a message, and the
/// person's Stop, which holds the messages before it and none after it. An older
/// client says it as an interrupt that holds the queue.
pub fn keeps_its_place(command: &Command) -> bool {
    let stops = match client(command) {
        Some(ClientCommand::ThreadStop(_)) => true,
        Some(ClientCommand::RunInterrupt(interrupt)) => set(&interrupt.hold_queue) == Some(&true),
        _ => false,
    };
    stops || sends_followup(command).is_some()
}

/// `exceededDispatchModeLimit`: which of the thread's modes is above the limit.
pub fn exceeded_mode(
    limit: (RuntimeMode, ProviderInteractionMode),
    thread: &Thread,
) -> Option<&'static str> {
    let runtime = |mode| match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    };
    let interaction = |mode| match mode {
        ProviderInteractionMode::Plan => 0,
        ProviderInteractionMode::Default => 1,
    };
    if runtime(thread.runtime_mode) > runtime(limit.0) {
        Some("runtime")
    } else if interaction(thread.interaction_mode) > interaction(limit.1) {
        Some("interaction")
    } else {
        None
    }
}

/// Files that were uploaded but do not belong to a thread yet
/// (`attachmentIsPendingUpload`): only [`talia_kernel::CommandIntake`] can claim them.
pub fn has_pending_upload(command: &Command) -> bool {
    let pending = |id: &str| {
        let id = id.to_ascii_lowercase();
        let Some(rest) = id.strip_prefix("pending-") else {
            return false;
        };
        // A thread's own name may begin with `pending-` too; then no UUID follows.
        let uuid = rest.get(..36).is_some_and(|uuid| {
            uuid.bytes().enumerate().all(|(at, byte)| match at {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            })
        });
        uuid && matches!(rest.as_bytes().get(36), None | Some(b'-'))
    };
    let of_message = |files: &[ChatAttachment]| {
        files.iter().any(|file| match file {
            ChatAttachment::ChatImageAttachment(file) => pending(&file.id),
            ChatAttachment::ChatFileAttachment(file) => pending(&file.id),
            ChatAttachment::ChatUnknownAttachment(file) => pending(&file.id),
        })
    };
    match client(command) {
        Some(ClientCommand::MessageDispatch(message)) => of_message(&message.attachments),
        Some(ClientCommand::QueuedRunEdit(edit)) => {
            set(&edit.attachments).is_some_and(|files| of_message(files))
        }
        // Even claimed files need their paths put into the answers.
        Some(ClientCommand::RuntimeRequestRespond(_)) => may_have_claimed_files(command),
        _ => false,
    }
}
