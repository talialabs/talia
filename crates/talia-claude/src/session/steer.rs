//! Messages into a running turn: `steerTurn` and
//! `scheduleSteerBackgroundMoves` of `ClaudeAdapter.ts`.

use std::sync::Arc;
use std::time::Duration;

use talia_claude_cli::{Priority, Query, UserMessage};
use talia_claude_events::{ProcessId, Steer, TurnError};
use talia_kernel::{Cause, cause};
use talia_model::ProviderTurnId;
use talia_prims::js;
use talia_provider::SteerTurn;

use super::Shared;
use super::open::{blocking, prompt_error, turn_error};
use crate::adapter::protocol;
use crate::prompt::{Budget, Draft, compose, with_effort};
use crate::skills;

/// How long a call may run on while a steer waits (`STEER_TOOL_GRACE_MS`).
const GRACE_MS: i64 = 3_000;
/// How long Claude is asked to move a call (`STEER_MOVE_RETRY_WINDOW`).
const MOVE_WINDOW: Duration = Duration::from_secs(15);

/// `client_composed`: Claude holds a prompt that starts with a slash for a turn
/// of its own. One with a second slash in its first word names a path.
fn starts_with_a_path(text: &str) -> bool {
    text.strip_prefix('/')
        .and_then(|rest| rest.split(js::is_js_whitespace).next())
        .is_some_and(|word| word.contains('/'))
}

impl Shared {
    /// `false`: the message has to start a turn of its own.
    pub(super) async fn steer(self: &Arc<Self>, input: &SteerTurn) -> Result<bool, Cause> {
        // A turn that is still being started, or a selection that is being
        // applied, comes first.
        let _turns = self.turns.lock().await;
        self.offered.reload(self.adapter.loaded_catalog());
        let turn_id = &input.provider_turn_id;
        let (process, query, native, current, reusable, running, seen, used, cwd, routed_in) = {
            let state = self.lock();
            let Some(live) = &state.live else {
                return Err(cause(protocol(format!(
                    "Claude provider thread {} has no live query.",
                    input.provider_thread.id
                ))));
            };
            let turn = state.events.active_turn().filter(|(id, _)| *id == turn_id);
            let Some((_, turn)) = turn else {
                let error = TurnError::NotActive(turn_id.clone());
                return Err(cause(turn_error(error)));
            };
            let native = live.native.clone();
            let events = &state.events;
            let seen = events.app_context_of_turn();
            let seen = seen.or_else(|| events.app_context_delivered(&native));
            let began_with = state.turn_models.as_ref();
            let began_with = began_with.filter(|(id, _)| id == turn_id);
            let began_with = began_with.map_or_else(|| self.offered.loaded(), |(_, it)| it.clone());
            (
                live.process,
                live.query.clone(),
                native.clone(),
                live.selection.clone(),
                live.opened_mode == live.policy.permission_mode.as_str(),
                began_with
                    .compile(&turn.input.model_selection)
                    .prompt_effort,
                seen.cloned().unwrap_or_default(),
                events.attachments_used(&native),
                turn.input.runtime_policy.cwd.clone(),
                (live.cwd.clone(), live.launch_settings.clone()),
            )
        };
        if skills::has_mention(&input.message.text) {
            let installed = self.skills_in(cwd).await?;
            if skills::plan(&input.message.text, &installed, 0).is_some() {
                return Ok(false);
            }
        }
        let uuid = self.adapter.host.env.uuids.v4();
        let wanted = input.model_selection.as_ref();
        let (live_cwd, launch) = routed_in;
        let next = wanted
            .map(|selection| {
                let catalog = self.models_for(live_cwd.as_deref(), launch.as_ref());
                catalog.compile(selection)
            })
            .filter(|next| {
                current.query_identity != next.query_identity
                    && current.can_become(next)
                    && (current.api_model_id == next.api_model_id || reusable)
            });
        let effort = match &next {
            Some(next) => next.prompt_effort.as_deref(),
            None => running.as_deref(),
        };
        let text = with_effort(&input.message.text, effort);
        let is_path = starts_with_a_path(&text);
        let attachments = input.message.attachments.clone();
        let notes = input.app_context.clone();
        let directory = self.adapter.host.attachments_dir.clone();
        let composed = blocking(move || {
            compose(Draft {
                text: &text,
                attachments: &attachments,
                attachments_dir: &directory,
                app_context: &notes,
                seen: &seen,
                budget: Budget {
                    bytes: used.0,
                    pages: used.1,
                },
                skills: None,
            })
        })
        .await?;
        let applied = match (&composed, &next) {
            (Ok(_), Some(next)) => self.apply_selection(process, &query, &current, next).await,
            _ => Ok(()),
        };
        let prompt = match (composed.map_err(prompt_error), applied.map_err(cause)) {
            (Ok(prompt), Ok(())) => prompt,
            (Err(error), _) | (_, Err(error)) => {
                self.publish_used(&native);
                return Err(error);
            }
        };

        // "now" can interrupt an answer, or a tool that cannot move to the
        // background.
        let mut message = prompt.message.priority(Priority::Next).uuid(uuid.clone());
        if is_path {
            let mut line = message.as_value().clone();
            line["client_composed"] = true.into();
            message = UserMessage::from_value(line);
        }
        let steer = Steer {
            turn: turn_id.clone(),
            prompt_uuid: uuid.clone(),
            message_id: input.message.message_id.clone(),
            text: input.message.text.clone(),
            requeued_if_unread: input.requeued_if_unread,
            attachments: (prompt.budget.bytes - used.0, prompt.budget.pages - used.1),
            app_context: prompt.delivered,
        };
        // Registered, written and counted in one go: Claude can take it and end
        // the turn at any time after it was written.
        let sent = self.try_update(|state, now| {
            let same = state.live.as_ref().is_some_and(|it| it.process == process);
            if !same {
                return Err(TurnError::EndedBeforeSteer(turn_id.clone()));
            }
            let mut step = state.events.steer(steer, now)?;
            let sent = query.send(message);
            let after = match &sent {
                Ok(()) => state.events.steer_sent(&uuid, now),
                Err(_) => state.events.steer_failed(&uuid, now),
            };
            step.events.extend(after.events);
            step.actions.extend(after.actions);
            Ok((step, sent))
        });
        match sent {
            Ok(Ok(())) => self.move_calls_for_steer(process),
            Ok(Err(error)) => return Err(cause(error)),
            Err(error) => {
                self.publish_used(&native);
                return Err(cause(turn_error(error)));
            }
        }
        Ok(true)
    }

    /// Every message publishes the thread once more, also one that was not sent.
    fn publish_used(self: &Arc<Self>, native: &str) {
        self.update(|state, now| {
            let (bytes, pages) = state.events.attachments_used(native);
            state.events.set_attachments_used(native, bytes, pages, now)
        });
    }

    /// Claude reads a steer between two calls. One that takes long is moved to
    /// the background, so that the steer does not wait for its end.
    pub(super) fn move_calls_for_steer(self: &Arc<Self>, process: ProcessId) {
        let (turn, query, calls) = {
            let mut state = self.lock();
            let Some(query) = state.query_of(process) else {
                return;
            };
            let Some((turn, _)) = state.events.active_turn() else {
                return;
            };
            let turn = turn.clone();
            let mut calls = state.events.calls_before_steer();
            calls.retain(|(call, _)| state.moving.insert(call.clone()));
            (turn, query, calls)
        };
        for (call, started) in calls {
            let (shared, query, turn) = (Arc::clone(self), query.clone(), turn.clone());
            tokio::spawn(async move {
                let clock = Arc::clone(&shared.adapter.host.env.clock);
                let moved = async {
                    let due = started.epoch_millis() + GRACE_MS - clock.now_millis();
                    let due = u64::try_from(due).unwrap_or(0);
                    clock.sleep(Duration::from_millis(due)).await;
                    let moving = shared.move_call(process, &query, &turn, &call);
                    talia_prims::clock::timeout(&*clock, MOVE_WINDOW, moving).await;
                };
                tokio::select! {
                    () = shared.ended.cancelled() => {}
                    () = moved => {}
                }
                shared.lock().moving.remove(&call);
            });
        }
    }

    async fn move_call(
        &self,
        process: ProcessId,
        query: &Query,
        turn: &ProviderTurnId,
        call: &str,
    ) {
        let wanted = || {
            let state = self.lock();
            let live = state.live.as_ref();
            live.is_some_and(|live| live.process == process && !live.stopping)
                && state.events.may_move(turn, call)
        };
        while wanted() {
            match query.background_tasks(Some(call)).await {
                Ok(true) => return self.lock().events.call_moved(call),
                // Claude can show a call before it can move it.
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, call, "Claude did not move a call to the background");
                    return;
                }
            }
            let clock = &self.adapter.host.env.clock;
            clock.sleep(Duration::from_secs(1)).await;
        }
    }
}
