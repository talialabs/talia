//! Guest links: opening, using up and closing one, and the messages a guest
//! proposes (`dispatchGuestShare`, `Orchestrator.ts:5207-5248`).

use talia_contracts::ThreadGuestShare;
use talia_kernel::{Decide, DispatchError, EffectRequest};
use talia_model::{ClientCommand, Command, EventBody, EventDraft, InternalCommand};
use talia_rules::{self as rules, GuestShareChange as Change};

use crate::helpers::{load_thread, refuse, unbuilt};

/// What the command asks of the share.
fn change_of(command: &Command) -> Option<Change<'_>> {
    match command {
        Command::Client(client) => match client.as_ref() {
            ClientCommand::ThreadGuestShareClose(_) => Some(Change::Close),
            ClientCommand::ThreadGuestMessageDismiss(dismiss) => Some(Change::Dismiss {
                guest_message_id: &dismiss.guest_message_id,
            }),
            _ => None,
        },
        Command::Internal(internal) => match internal.as_ref() {
            InternalCommand::ThreadGuestShareOpen {
                share_id,
                host,
                expires_at,
                ..
            } => Some(Change::Open {
                share_id,
                host,
                expires_at,
            }),
            InternalCommand::ThreadGuestShareRedeem {
                share_id,
                guest_name,
                ..
            } => Some(Change::Redeem {
                share_id,
                guest_name,
            }),
            InternalCommand::ThreadGuestMessageSubmit {
                share_id,
                guest_message_id,
                text,
                attachments,
                ..
            } => Some(Change::Submit {
                share_id,
                guest_message_id,
                text,
                attachments,
            }),
            _ => None,
        },
        Command::InterruptEvenIfSettled(_) => None,
    }
}

pub(crate) fn is_guest_command(command: &Command) -> bool {
    change_of(command).is_some()
}

pub(crate) async fn decide(cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
    let Some(change) = change_of(command) else {
        return Err(unbuilt(cx, command));
    };
    let id = command.thread_id();
    let thread = load_thread(cx, id).await?;
    if thread.deleted_at.is_some() {
        return Err(refuse(cx, command, format!("Thread {id} is deleted.")));
    }
    let now = cx.now();
    let decided = rules::decide_guest_share(&thread, &change, now);
    let Some(updated) = decided.map_err(|why| refuse(cx, command, why))? else {
        return Ok(());
    };
    let after = rules::guest_share(&updated).cloned();
    cx.emit(
        EventDraft::new(
            id.clone(),
            now,
            EventBody::ThreadGuestShareUpdated(Box::new(updated)),
        )
        .instance(thread.provider_instance_id.clone()),
    );
    release_files(cx, command, rules::guest_share(&thread), after.as_ref());
    Ok(())
}

/// The files of waiting messages that the change dismissed or dropped are
/// deleted once it is committed (`releaseGuestAttachments`).
pub(crate) fn release_files(
    cx: &mut Decide<'_>,
    command: &Command,
    before: Option<&ThreadGuestShare>,
    after: Option<&ThreadGuestShare>,
) {
    let attachment_ids = rules::released_guest_attachment_ids(before, after);
    if attachment_ids.is_empty() {
        return;
    }
    let request = EffectRequest::AttachmentCleanup {
        attachment_ids,
        skip_referenced: None,
    };
    cx.effect(command, "guest-attachment.cleanup", request);
}
