//! Guest links: what a command does to the share of a thread
//! (`orchestration-v2/GuestShareDecider.ts`).

use talia_contracts::{
    ChatAttachment, GuestMessageAttribution, GuestMessageId, GuestShareId,
    OrchestrationV2AppThreadSettledOverride as SettledOverride, ThreadGuestMessage,
    ThreadGuestMessageStatus as Status, ThreadGuestShare, TrimmedNonEmptyString,
};
use talia_model::{Thread, Timestamp};

pub const GUEST_PENDING_MESSAGE_LIMIT: usize = 3;
/// Resolved messages kept so the guest can see what happened to what they sent.
pub const GUEST_RESOLVED_MESSAGE_LIMIT: usize = 20;
/// Total size of the files in a share's waiting messages, so a guest cannot
/// fill the disk.
pub const GUEST_PENDING_ATTACHMENT_BYTES_LIMIT: u64 = 20 * 1024 * 1024;

/// Failures a guest may be told about (`GUEST_FAILURE`). Any other refusal
/// reaches them as "rejected".
pub mod guest_failure {
    pub const INACTIVE: &str = "This guest link is no longer active.";
    pub const USED: &str = "This guest link was already used.";
    pub const BUSY: &str = "Wait for the owner to answer your earlier messages.";
    pub const FILES_BUSY: &str =
        "Wait for the owner to answer your earlier messages before you attach more files.";
}

/// What is asked of a share.
#[derive(Clone, Debug)]
pub enum GuestShareChange<'a> {
    Open {
        share_id: &'a GuestShareId,
        host: &'a TrimmedNonEmptyString,
        expires_at: &'a str,
    },
    Redeem {
        share_id: &'a GuestShareId,
        guest_name: &'a TrimmedNonEmptyString,
    },
    Close,
    Submit {
        share_id: &'a GuestShareId,
        guest_message_id: &'a GuestMessageId,
        text: &'a str,
        attachments: &'a [ChatAttachment],
    },
    Dismiss {
        guest_message_id: &'a GuestMessageId,
    },
}

/// The share a thread has now.
pub fn guest_share(thread: &Thread) -> Option<&ThreadGuestShare> {
    thread.guest_share.as_ref()?.as_ref()
}

pub fn is_guest_share_expired(share: &ThreadGuestShare, now: Timestamp) -> bool {
    // An unreadable time is `NaN` upstream, which nothing reaches.
    talia_prims::DateTimeUtc::parse(&share.expires_at)
        .is_some_and(|expires| now.epoch_millis() >= expires.millis())
}

/// The files of one guest message.
pub fn guest_message_files(message: &ThreadGuestMessage) -> &[ChatAttachment] {
    let files = message.attachments.as_ref().and_then(Option::as_ref);
    files.map_or(&[], Vec::as_slice)
}

pub fn chat_attachment_id(file: &ChatAttachment) -> &str {
    match file {
        ChatAttachment::ChatImageAttachment(file) => file.id.as_str(),
        ChatAttachment::ChatFileAttachment(file) => file.id.as_str(),
        ChatAttachment::ChatUnknownAttachment(file) => file.id.as_str(),
    }
}

fn size_of(file: &ChatAttachment) -> u64 {
    match file {
        ChatAttachment::ChatImageAttachment(file) => file.size_bytes,
        ChatAttachment::ChatFileAttachment(file) => file.size_bytes,
        ChatAttachment::ChatUnknownAttachment(file) => file.size_bytes,
    }
}

fn pending_files(share: Option<&ThreadGuestShare>) -> impl Iterator<Item = &ChatAttachment> {
    share
        .into_iter()
        .flat_map(|share| &share.messages)
        .filter(|message| message.status == Status::Pending)
        .flat_map(guest_message_files)
}

/// Whether the share takes one more message, with so many bytes of files if it
/// has any. The decision asks it, and who takes an upload does so before that.
///
/// # Errors
///
/// What the guest is told instead ([`guest_failure`]).
pub fn guest_message_fits(
    share: &ThreadGuestShare,
    files: Option<u64>,
) -> Result<(), &'static str> {
    let waiting = share.messages.iter();
    let waiting = waiting.filter(|message| message.status == Status::Pending);
    if waiting.count() >= GUEST_PENDING_MESSAGE_LIMIT {
        return Err(guest_failure::BUSY);
    }
    let kept = pending_files(Some(share)).map(size_of);
    let all = files.map(|bytes| kept.fold(bytes, u64::saturating_add));
    if all.is_some_and(|all| all > GUEST_PENDING_ATTACHMENT_BYTES_LIMIT) {
        return Err(guest_failure::FILES_BUSY);
    }
    Ok(())
}

/// Stored files a change of the share leaves behind: those of waiting messages
/// that were dismissed or dropped with the share. A sent message keeps its
/// files, which its thread message now holds.
pub fn released_guest_attachment_ids(
    before: Option<&ThreadGuestShare>,
    after: Option<&ThreadGuestShare>,
) -> Vec<String> {
    let kept: Vec<&str> = after
        .filter(|after| before.is_some_and(|before| before.id == after.id))
        .into_iter()
        .flat_map(|share| &share.messages)
        .filter(|message| message.status != Status::Dismissed)
        .flat_map(guest_message_files)
        .map(chat_attachment_id)
        .collect();
    pending_files(before)
        .map(chat_attachment_id)
        .filter(|id| !kept.contains(id))
        .map(str::to_owned)
        .collect()
}

/// Keeps every pending message and only the newest resolved ones.
fn trim_resolved(messages: &mut Vec<ThreadGuestMessage>) {
    let resolved = messages
        .iter()
        .filter(|message| message.status != Status::Pending)
        .count();
    let mut too_many = resolved.saturating_sub(GUEST_RESOLVED_MESSAGE_LIMIT);
    messages.retain(|message| {
        let drop = message.status != Status::Pending && too_many > 0;
        too_many -= usize::from(drop);
        !drop
    });
}

fn resolve(
    share: &ThreadGuestShare,
    id: &GuestMessageId,
    status: Status,
) -> Result<ThreadGuestShare, String> {
    let mut share = share.clone();
    let message = share
        .messages
        .iter_mut()
        .find(|message| message.id == *id)
        .filter(|message| message.status == Status::Pending)
        .ok_or_else(|| format!("Guest message {id} is not pending."))?;
    message.status = status;
    trim_resolved(&mut share.messages);
    Ok(share)
}

fn with_share(thread: &Thread, share: Option<ThreadGuestShare>, now: Timestamp) -> Thread {
    let mut thread = thread.clone();
    thread.guest_share = Some(share);
    thread.updated_at = now;
    thread
}

/// Applies a guest share command to the thread; `None` when it changes nothing.
/// Commands on a thread run one at a time, so checking state here is what makes
/// a link work once and a message send once.
pub fn decide_guest_share(
    thread: &Thread,
    change: &GuestShareChange<'_>,
    now: Timestamp,
) -> Result<Option<Thread>, String> {
    let share = guest_share(thread);
    let gone = thread.archived_at.is_some() || thread.deleted_at.is_some();
    // The share the guest holds a link of, while it works.
    let live = |id: &GuestShareId| {
        share
            .filter(|share| !gone && share.id == *id && !is_guest_share_expired(share, now))
            .ok_or_else(|| guest_failure::INACTIVE.to_owned())
    };
    match change {
        GuestShareChange::Open {
            share_id,
            host,
            expires_at,
        } => {
            if thread.archived_at.is_some() {
                return Err("Archived threads cannot be shared.".to_owned());
            }
            let waits = |message: &ThreadGuestMessage| message.status == Status::Pending;
            if share.is_some_and(|share| share.messages.iter().any(waits)) {
                return Err(
                    "Answer or dismiss waiting guest messages before replacing this link."
                        .to_owned(),
                );
            }
            let share = ThreadGuestShare {
                id: (*share_id).clone(),
                host: (*host).clone(),
                created_at: now.to_string(),
                expires_at: (*expires_at).to_owned(),
                guest_name: None,
                messages: Vec::new(),
            };
            Ok(Some(with_share(thread, Some(share), now)))
        }
        GuestShareChange::Close => Ok(share.map(|_| with_share(thread, None, now))),
        GuestShareChange::Redeem {
            share_id,
            guest_name,
        } => {
            let mut share = live(share_id)?.clone();
            if share.guest_name.is_some() {
                return Err(guest_failure::USED.to_owned());
            }
            share.guest_name = Some((*guest_name).clone());
            Ok(Some(with_share(thread, Some(share), now)))
        }
        GuestShareChange::Submit {
            share_id,
            guest_message_id,
            text,
            attachments,
        } => {
            let share = live(share_id)?;
            if share.guest_name.is_none() {
                return Err(guest_failure::INACTIVE.to_owned());
            }
            let bytes = { attachments.iter() }
                .map(size_of)
                .fold(0, u64::saturating_add);
            guest_message_fits(share, (!attachments.is_empty()).then_some(bytes))?;
            let mut share = share.clone();
            share.messages.push(ThreadGuestMessage {
                id: (*guest_message_id).clone(),
                text: (*text).to_owned(),
                status: Status::Pending,
                submitted_at: now.to_string(),
                attachments: (!attachments.is_empty()).then(|| Some(attachments.to_vec())),
            });
            trim_resolved(&mut share.messages);
            let mut updated = with_share(thread, Some(share), now);
            // A request needs the owner, so a settled thread comes back as a new
            // message brings it.
            if thread.settled_override == Some(SettledOverride::Settled) {
                updated.settled_override = None;
                updated.settled_at = None;
                updated.unsettled_at = Some(Some(now));
            }
            Ok(Some(updated))
        }
        GuestShareChange::Dismiss { guest_message_id } => {
            let share = share.ok_or_else(|| "This thread has no guest link.".to_owned())?;
            let share = resolve(share, guest_message_id, Status::Dismissed)?;
            Ok(Some(with_share(thread, Some(share), now)))
        }
    }
}

/// A guest's message the owner sends on.
pub struct GuestSend {
    pub thread: Thread,
    /// What the agent receives. It names the guest, so the agent does not take
    /// it for the owner's words and a guest cannot start a slash command.
    pub text: String,
    /// Lets clients show the guest's own text with their name beside it.
    pub guest: GuestMessageAttribution,
}

/// Marks a guest message sent (`decideGuestMessageSend`).
pub fn decide_guest_message_send(
    thread: &Thread,
    id: &GuestMessageId,
    now: Timestamp,
) -> Result<GuestSend, String> {
    let share = guest_share(thread).ok_or_else(|| "This thread has no guest link.".to_owned())?;
    let next = resolve(share, id, Status::Sent)?;
    let message = share.messages.iter().find(|message| message.id == *id);
    let text = message.map_or("", |message| message.text.as_str());
    let name = match &share.guest_name {
        Some(name) => name.clone(),
        None => TrimmedNonEmptyString::new("Guest").map_err(|error| error.to_string())?,
    };
    Ok(GuestSend {
        thread: with_share(thread, Some(next), now),
        text: format!("Message from guest {name}, sent by the owner:\n\n{text}"),
        guest: GuestMessageAttribution {
            guest_message_id: id.clone(),
            name,
            text: text.to_owned(),
            share_id: Some(Some(share.id.clone())),
        },
    })
}
