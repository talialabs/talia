//! What each thread command does to the thread itself (the `updatedThread`
//! switch of `dispatchThreadMutation`, `Orchestrator.ts:6052-6750`).

use talia_contracts::{
    NonBlankString, OrchestrationV2AppThreadLastTitleRegeneration as LastRegeneration,
    OrchestrationV2AppThreadSettledOverride as SettledOverride,
    OrchestrationV2AppThreadTitleRegeneration as Regeneration,
    OrchestrationV2CommandThreadMetadataUpdate as MetadataUpdate,
    OrchestrationV2LimitRecovery as LimitRecovery, ThreadPullRequestLink as PullRequestLink,
};
use talia_fold::relinked;
use talia_model::{ClientCommand, Thread, Timestamp};

use crate::helpers::{parse_time, value};

/// Values the checks worked out before the update.
#[derive(Default)]
pub(crate) struct Computed {
    /// `thread.snooze`'s parsed wake time.
    pub snoozed_until: Option<Timestamp>,
    /// `thread.unsettle`'s anchor to restore; `Some(None)` restores `null`.
    pub restore_unsettled_at: Option<Option<Timestamp>>,
    /// `thread.mark-unread`'s new read position.
    pub unread_visited_at: Option<Timestamp>,
    /// The wake time a thread takes over from the group it joins.
    pub group_snoozed_until: Option<Timestamp>,
}

/// The thread after the command. A command that does not change the thread
/// returns it as it was.
pub(crate) fn apply(
    before: &Thread,
    client: &ClientCommand,
    now: Timestamp,
    computed: &Computed,
) -> Thread {
    let mut thread = before.clone();
    match client {
        ClientCommand::ThreadArchive(_) => {
            thread.archived_at = Some(now);
            thread.title_regeneration = Some(None);
            thread.guest_share = Some(None);
            remove_watches(&mut thread);
            thread.updated_at = now;
        }
        ClientCommand::ThreadUnarchive(_) => {
            thread.archived_at = None;
            thread.updated_at = now;
        }
        ClientCommand::ThreadSettle(command) => {
            let was_pinned = value(&before.pinned_at).is_some();
            let already = before.settled_override == Some(SettledOverride::Settled)
                && before.settled_at.is_some()
                && !was_pinned;
            thread.settled_override = Some(SettledOverride::Settled);
            if !already {
                thread.settled_at = Some(value(&command.settled_at).copied().unwrap_or(now));
            }
            if let Some(Some(recovery)) = &mut thread.limit_recovery {
                recovery.auto_resume = false;
                recovery.snooze = Some(Some(false));
            }
            remove_watches(&mut thread);
            thread.unsettled_at = Some(if value(&before.active_order_key).is_none() {
                value(&before.unsettled_at).copied()
            } else {
                None
            });
            thread.pinned_at = Some(None);
            thread.pin_order_key = Some(None);
            thread.active_order_key = Some(None);
            thread.active_order_at = Some(None);
            thread.snoozed_until = Some(None);
            thread.snoozed_at = Some(None);
            let untouched = already
                && value(&before.snoozed_until).is_none()
                && value(&before.snoozed_at).is_none();
            if !untouched {
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadUnsettle(_) => {
            let already = before.settled_override == Some(SettledOverride::Active);
            thread.settled_override = Some(SettledOverride::Active);
            thread.settled_at = None;
            thread.unsettled_at = Some(if already {
                value(&before.unsettled_at).copied()
            } else {
                computed.restore_unsettled_at.unwrap_or(Some(now))
            });
            if !already {
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadSnooze(_) => {
            thread.snoozed_until = Some(computed.snoozed_until);
            if let Some(Some(recovery)) = &mut thread.limit_recovery {
                recovery.snooze = Some(Some(false));
            } else {
                thread.limit_recovery = Some(None);
            }
            thread.snoozed_at = Some(Some(now));
            thread.updated_at = now;
        }
        ClientCommand::ThreadUnsnooze(_) => {
            let awake = value(&before.snoozed_until).is_none();
            thread.snoozed_until = Some(None);
            thread.snoozed_at = Some(None);
            if !awake {
                thread.last_snooze_wake_at = Some(Some(now));
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadAutoSettleSet(command) => {
            let disabled_at = value(&before.auto_settle_disabled_at).copied();
            let unchanged = command.enabled == disabled_at.is_none();
            thread.auto_settle_disabled_at = Some(if command.enabled {
                None
            } else {
                Some(disabled_at.unwrap_or(now))
            });
            if !unchanged {
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadPin(command) => pin(&mut thread, before, command, now),
        ClientCommand::ThreadUnpin(_) => {
            let unpinned = value(&before.pinned_at).is_none();
            thread.pinned_at = Some(None);
            thread.pin_order_key = Some(None);
            if !unpinned {
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadPinReorder(command) => {
            let key = Some(Some(command.order_key.clone()));
            if before.pin_order_key != key {
                thread.pin_order_key = key;
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadActiveReorder(command) => {
            thread.active_order_key = Some(Some(command.order_key.clone()));
            thread.active_order_at = Some(Some(now));
        }
        ClientCommand::ThreadTagSet(command) => {
            let mut tags = value(&before.tags).cloned().unwrap_or_default();
            let tag = command.tag.as_str();
            if !command.tagged {
                tags.retain(|current| current != tag);
            } else if !tags.iter().any(|current| current == tag) {
                tags.push(tag.to_owned());
            }
            thread.tags = Some(Some(tags));
        }
        ClientCommand::ThreadToolOverridesSet(command) => {
            thread.tool_overrides = Some(Some(command.tool_overrides.clone()));
        }
        ClientCommand::ThreadGroupSet(command) => {
            thread.group = Some(command.group.clone());
            if let Some(until) = computed.group_snoozed_until {
                thread.snoozed_until = Some(Some(until));
                let mut recovery = thread.limit_recovery.take().flatten();
                if let Some(recovery) = &mut recovery {
                    recovery.snooze = Some(Some(false));
                }
                thread.limit_recovery = Some(recovery);
                thread.snoozed_at = Some(Some(now));
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadMarkUnread(_) => {
            thread.last_visited_at = computed.unread_visited_at;
            if let Some(until) = value(&before.snoozed_until).copied()
                && until <= now
            {
                thread.snoozed_until = Some(None);
                thread.snoozed_at = Some(None);
                thread.last_snooze_wake_at = Some(Some(until));
            }
        }
        ClientCommand::ThreadMetadataUpdate(command) => metadata(&mut thread, before, command, now),
        ClientCommand::ThreadTitleRegenerationComplete(command) => {
            let requested = value(&before.title_regeneration)
                .is_some_and(|pending| pending.request_id == command.request_id);
            if requested {
                match value(&command.title) {
                    Some(title) => {
                        thread.title = title.clone();
                        thread.title_renamed = Some(Some(false));
                    }
                    // A thread the user renamed keeps saying so.
                    None if value(&before.title_renamed) == Some(&true) => {}
                    None => thread.title_renamed = Some(Some(false)),
                }
                if let Some(outcome) = value(&command.outcome) {
                    thread.last_title_regeneration = Some(Some(LastRegeneration {
                        status: outcome.status,
                        message: outcome.message.clone(),
                        request_id: command.request_id.clone(),
                        completed_at: now,
                    }));
                }
                thread.title_regeneration = Some(None);
                thread.updated_at = now;
            }
        }
        ClientCommand::ThreadRuntimeModeSet(command) => {
            thread.runtime_mode = command.runtime_mode;
            thread.updated_at = now;
        }
        ClientCommand::ThreadInteractionModeSet(command) => {
            thread.interaction_mode = command.interaction_mode;
            thread.updated_at = now;
        }
        ClientCommand::ThreadModelSelectionSet(command) => {
            thread.provider_instance_id = command.model_selection.instance_id.clone();
            thread.model_selection = command.model_selection.clone();
            thread.updated_at = now;
        }
        ClientCommand::ProviderSwitch(command) => {
            thread.provider_instance_id = command.model_selection.instance_id.clone();
            thread.model_selection = command.model_selection.clone();
            thread.updated_at = now;
        }
        _ => {}
    }
    thread
}

/// Archiving and settling end a pull request watch but remember it.
fn remove_watches(thread: &mut Thread) {
    let Some(Some(links)) = &mut thread.pull_requests else {
        // Upstream writes `undefined` for `null` too.
        thread.pull_requests = None;
        return;
    };
    for link in links {
        remove_watch(link);
    }
}

fn remove_watch(link: &mut PullRequestLink) {
    let watch = link.watch.take().flatten();
    if watch.is_some() {
        link.ended_watch = Some(watch);
    }
}

fn pin(
    thread: &mut Thread,
    before: &Thread,
    command: &talia_contracts::OrchestrationV2CommandThreadPin,
    now: Timestamp,
) {
    let pinned = value(&before.pinned_at).is_some();
    let settled = before.settled_override == Some(SettledOverride::Settled);
    let snoozed = value(&before.snoozed_until).is_some();
    if !pinned {
        thread.pinned_at = Some(Some(now));
        if let Some(key) = value(&command.order_key) {
            thread.pin_order_key = Some(Some(key.clone()));
        }
    }
    if settled {
        thread.settled_override = Some(SettledOverride::Active);
        thread.settled_at = None;
        thread.unsettled_at = Some(Some(now));
    }
    thread.snoozed_until = Some(None);
    thread.snoozed_at = Some(None);
    if snoozed {
        thread.last_snooze_wake_at = Some(Some(now));
    }
    if !pinned || settled || snoozed {
        thread.updated_at = now;
    }
}

fn metadata(thread: &mut Thread, before: &Thread, command: &MetadataUpdate, now: Timestamp) {
    let title = value(&command.title);
    if let Some(title) = title {
        thread.title = title.clone();
        thread.title_renamed = Some(Some(true));
    }
    if let Some(recovery) = &command.limit_recovery {
        limit_recovery(thread, before, command, recovery.as_ref(), now);
    }
    if let Some(branch) = &command.branch {
        thread.branch = branch.clone();
    }
    if let Some(path) = &command.worktree_path {
        thread.worktree_path = path
            .as_ref()
            .and_then(|path| NonBlankString::new(path.as_str()).ok());
    }
    let regenerate = value(&command.regenerate_title);
    if regenerate == Some(&true) {
        thread.title_regeneration = Some(Some(Regeneration {
            request_id: command.command_id.clone(),
            started_at: now,
        }));
    } else if regenerate == Some(&false) || title.is_some() {
        thread.title_regeneration = Some(None);
    }
    if let Some(linked) = &command.linked_pull_request {
        let links = relinked(before, linked.as_ref(), now);
        thread.linked_pull_request = Some(linked.clone());
        thread.pull_requests = Some(Some(links));
    }
    thread.updated_at = now;
}

fn limit_recovery(
    thread: &mut Thread,
    before: &Thread,
    command: &MetadataUpdate,
    update: Option<&talia_contracts::OrchestrationV2LimitRecoveryUpdate>,
    now: Timestamp,
) {
    let previous = value(&before.limit_recovery);
    let next = update.map(|update| {
        let same = previous.filter(|previous| {
            previous.run_id == update.run_id && previous.reset_at == update.reset_at
        });
        LimitRecovery {
            request_id: Some(Some(command.command_id.clone())),
            run_id: update.run_id.clone(),
            reset_at: update.reset_at.clone(),
            auto_resume: value(&update.auto_resume)
                .copied()
                .or_else(|| same.map(|previous| previous.auto_resume))
                .unwrap_or(false),
            snooze: Some(Some(
                value(&update.snooze)
                    .or_else(|| same.and_then(|previous| value(&previous.snooze)))
                    .copied()
                    .unwrap_or(false),
            )),
        }
    });
    let snoozes = next.as_ref().and_then(|next| {
        (value(&next.snooze) == Some(&true))
            .then(|| parse_time(&next.reset_at))
            .flatten()
            .filter(|reset| *reset > now)
    });
    // Turning the reset snooze off wakes a thread it put to sleep.
    let slept_until = previous
        .filter(|previous| value(&previous.snooze) == Some(&true))
        .and_then(|previous| parse_time(&previous.reset_at));
    thread.limit_recovery = Some(next);
    if let Some(until) = snoozes {
        thread.snoozed_until = Some(Some(until));
        thread.snoozed_at = Some(Some(now));
    } else if slept_until.is_some() && value(&before.snoozed_until).copied() == slept_until {
        thread.snoozed_until = Some(None);
        thread.snoozed_at = Some(None);
        thread.last_snooze_wake_at = Some(Some(now));
    }
}
