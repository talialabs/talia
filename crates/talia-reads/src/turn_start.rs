//! What starting a run needs, in one read (`getTurnStartContext`,
//! `ProjectionStore.ts:7651-7963`).

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2ContextHandoffDeliveryStatus as DeliveryStatus,
    OrchestrationV2ContextHandoffStatus as HandoffStatus,
    OrchestrationV2ContextTransferResolution as Resolution,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2ConversationMessageRole as Role,
    OrchestrationV2ProviderTurnStatus as TurnStatus,
    OrchestrationV2RunAttemptReason as AttemptReason,
};
use talia_json::utf16::utf16_units;
use talia_kernel::{ReadError, RoutableSubagent, TurnStartContext};
use talia_model::*;
use talia_prims::datetime::{Zone, date_parse_in};
use talia_store::rusqlite::{self, Connection};
use talia_store::{FromRow, Json};

use crate::command_runs::command_prompts;
use crate::control::TRIM_WHITESPACE;
use crate::error::Failure;
use crate::query::Sql;
use crate::records;

/// Must match migration 168. Even a completed run can carry work owed to the
/// next prompt.
const EXCEPTIONS: &str = "(status <> 'completed' OR (json_valid(payload_json) AND (
      json_extract(payload_json, '$.freshContext') = 1
      OR json_extract(payload_json, '$.restartCancelledBackgroundWork') IS NOT NULL
      OR json_extract(payload_json, '$.delegatedCompletion.disposition') = 'stopped'
      OR json_extract(payload_json, '$.delegatedCompletion.reopenedAfterStop') = 1
    )))";

pub(crate) fn turn_start(
    conn: &Connection,
    thread_id: &ThreadId,
    run_id: &RunId,
) -> Result<TurnStartContext, Failure> {
    let id = thread_id.as_str();
    let thread =
        records::thread(conn, thread_id)?.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;

    // The root node by key, not every node in the thread.
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_nodes
          INDEXED BY sqlite_autoindex_orchestration_v2_projection_nodes_1
        WHERE thread_id =",
    );
    sql.bind(id)
        .push(
            "AND node_id IN (SELECT json_extract(payload_json, '$.rootNodeId')
            FROM orchestration_v2_projection_runs WHERE thread_id =",
        )
        .bind(id)
        .push("AND run_id =")
        .bind(run_id.as_str())
        .push(") ORDER BY node_id ASC");
    let nodes: Vec<Node> = sql.payloads(conn)?;

    let routable_subagents = routable_subagents(conn, id)?;

    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_provider_threads WHERE thread_id =",
    );
    sql.bind(id)
        .push("ORDER BY COALESCE(first_run_ordinal, 0), provider_thread_id ASC");
    let provider_threads: Vec<ProviderThread> = sql.payloads(conn)?;

    let scope_ids = nodes
        .iter()
        .filter_map(|node| node.checkpoint_scope_id.as_ref())
        .collect::<Vec<_>>();
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_checkpoint_scopes WHERE thread_id =",
    );
    sql.bind(id)
        .push("AND scope_id IN")
        .each(&scope_ids)?
        .push("ORDER BY ordinal_within_parent ASC, scope_id ASC");
    let checkpoint_scopes: Vec<CheckpointScope> = sql.payloads(conn)?;

    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_context_handoffs WHERE thread_id =",
    );
    sql.bind(id).push("ORDER BY rowid ASC");
    let context_handoffs: Vec<ContextHandoff> = sql.payloads(conn)?;

    // The fork into this thread and the transfers its handoffs came from, not
    // the thousands of delegated results.
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_context_transfers
        WHERE (target_thread_id =",
    );
    sql.bind(id)
        .push(
            "AND type = 'fork') OR context_transfer_id IN (
            SELECT json_extract(payload_json, '$.transferId')
            FROM orchestration_v2_projection_context_handoffs WHERE thread_id =",
        )
        .bind(id)
        .push(") ORDER BY rowid ASC");
    let context_transfers: Vec<ContextTransfer> = sql.payloads(conn)?;

    // One run's items by key, not the thread's whole history in ordinal order.
    let mut sql = Sql::new(
        "SELECT ordinal, turn_item_id, payload_json FROM orchestration_v2_projection_turn_items
          INDEXED BY orchestration_v2_projection_turn_items_run_ordinal_idx
        WHERE thread_id =",
    );
    sql.bind(id)
        .push("AND run_id =")
        .bind(run_id.as_str())
        .push("ORDER BY ordinal ASC, turn_item_id ASC");
    let mut keyed: Vec<Keyed> = sql.rows(conn)?;

    let mut sql =
        Sql::new("SELECT provider_thread_id FROM orchestration_v2_projection_runs WHERE run_id =");
    sql.bind(run_id.as_str()).push("AND +thread_id =").bind(id);
    let current = sql
        .column::<Option<String>>(conn)?
        .into_iter()
        .next()
        .flatten();
    let provider_thread = provider_threads
        .iter()
        .find(|candidate| Some(candidate.id.as_str()) == current.as_deref());

    let recent = start_records(conn, id, run_id, provider_thread, &context_handoffs)?;
    let deferred = deferred_commands(conn, id)?;
    let needs_history = needs_history(&Recent {
        thread: &thread,
        run_id,
        provider_thread,
        records: &recent,
        handoffs: &context_handoffs,
        deferred: &deferred,
    });
    let history = if needs_history {
        start_records(conn, id, run_id, None, &context_handoffs)?
    } else {
        recent
    };
    let Records {
        runs,
        attempts,
        provider_turns,
        omitted,
    } = history;

    // The context boundary looks at the prompts of fresh runs, to ignore the
    // scheduled ones.
    let fresh_runs = runs
        .iter()
        .filter(|run| matches!(run.fresh_context, Some(Some(true))) && run.id != *run_id)
        .map(|run| run.id.as_str().to_owned())
        .collect::<Vec<_>>();
    let fresh_prompts = if fresh_runs.is_empty() {
        Vec::new()
    } else {
        command_prompts(conn, id, &fresh_runs)?
    };
    if !fresh_prompts.is_empty() {
        for item in fresh_prompts {
            if let TurnItem::UserMessage(message) = &item {
                keyed.push(Keyed {
                    ordinal: i64::try_from(message.ordinal).unwrap_or(i64::MAX),
                    id: message.id.as_str().to_owned(),
                    item,
                });
            }
        }
        keyed.sort_by(|left, right| {
            (left.ordinal, utf16_units(&left.id).collect::<Vec<_>>())
                .cmp(&(right.ordinal, utf16_units(&right.id).collect::<Vec<_>>()))
        });
    }
    let turn_items = keyed.into_iter().map(|keyed| keyed.item).collect();

    let mut sql = Sql::new(
        "SELECT sessions.payload_json FROM orchestration_v2_projection_provider_sessions AS sessions
        INNER JOIN orchestration_v2_projection_provider_session_bindings AS bindings
          ON bindings.provider_session_id = sessions.provider_session_id
        WHERE bindings.thread_id =",
    );
    sql.bind(id)
        .push("ORDER BY sessions.updated_at ASC, sessions.provider_session_id ASC");
    let provider_sessions: Vec<ProviderSession> = sql.payloads(conn)?;

    let run = runs.iter().find(|run| run.id == *run_id);
    let unsent = unsent_continuation_source(run, &runs, &attempts, &provider_turns);
    let message_ids = [run, unsent]
        .into_iter()
        .flatten()
        .map(|run| &run.user_message_id)
        .collect::<Vec<_>>();
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_messages WHERE +thread_id =",
    );
    sql.bind(id).push("AND message_id IN").each(&message_ids)?;
    let of_runs: Vec<Message> = sql.payloads(conn)?;
    let mut messages = deferred
        .into_iter()
        .filter(|message| !message_ids.contains(&&message.id))
        .chain(of_runs)
        .collect::<Vec<_>>();
    messages.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| utf16_units(a.id.as_str()).cmp(utf16_units(b.id.as_str())))
    });

    let mut sql = Sql::new(
        "SELECT EXISTS(
          SELECT 1 FROM orchestration_v2_projection_messages
          WHERE thread_id =",
    );
    sql.bind(id)
        .push("AND role = 'user' AND (lower(trim(json_extract(payload_json, '$.text'),")
        .bind(TRIM_WHITESPACE)
        .push(
            ")) <> '/compact' OR json_array_length(payload_json, '$.attachments') > 0)) AS present",
        );
    let present = sql.column::<i64>(conn)?.first() == Some(&1);
    let has_conversation =
        present || inherits_fork_conversation(&thread, &context_transfers, &context_handoffs);

    let mut records = ThreadRecords::of(thread);
    records.runs = runs;
    records.attempts = attempts;
    records.nodes = nodes;
    records.provider_sessions = provider_sessions;
    records.provider_threads = provider_threads;
    records.provider_turns = provider_turns;
    records.messages = messages;
    records.checkpoint_scopes = checkpoint_scopes;
    records.context_handoffs = context_handoffs;
    records.context_transfers = context_transfers;
    records.turn_items = turn_items;
    Ok(TurnStartContext {
        records,
        omitted_completed_runs: omitted,
        has_conversation,
        routable_subagents,
    })
}

/// A turn item with the two columns it is ordered by.
struct Keyed {
    ordinal: i64,
    id: String,
    item: TurnItem,
}

impl FromRow for Keyed {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            ordinal: row.get(0)?,
            id: row.get(1)?,
            item: row.get::<_, Json<TurnItem>>(2)?.0,
        })
    }
}

struct Routable {
    child: Option<String>,
    provider: Option<String>,
}

impl FromRow for Routable {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            child: row.get(0)?,
            provider: row.get(1)?,
        })
    }
}

/// Only the completed provider-native ones are routed, and routing only needs
/// their ids.
fn routable_subagents(
    conn: &Connection,
    thread_id: &str,
) -> Result<Vec<RoutableSubagent>, Failure> {
    let mut sql = Sql::new(
        r#"SELECT child_thread_id AS "childThreadId", provider_thread_id AS "providerThreadId"
        FROM orchestration_v2_projection_subagents
          INDEXED BY orchestration_v2_projection_subagents_routable_idx
        WHERE thread_id ="#,
    );
    sql.bind(thread_id)
        .push("AND origin = 'provider_native' AND status = 'completed' ORDER BY subagent_id ASC");
    sql.rows::<Routable>(conn)?
        .into_iter()
        .map(|row| {
            Ok(RoutableSubagent {
                child_thread_id: row.child.map(ThreadId::new).transpose().map_err(invalid)?,
                provider_thread_id: row
                    .provider
                    .map(ProviderThreadId::new)
                    .transpose()
                    .map_err(invalid)?,
            })
        })
        .collect()
}

fn invalid(error: talia_contracts::BlankStringError) -> Failure {
    ReadError::Failed {
        cause: talia_kernel::cause(error),
    }
    .into()
}

/// The runs a turn start reads, with their attempts and turns.
struct Records {
    runs: Vec<Run>,
    attempts: Vec<RunAttempt>,
    provider_turns: Vec<ProviderTurn>,
    /// Older completed runs are left out.
    omitted: bool,
}

/// Every run, or, when the run continues a native conversation the provider
/// holds, only those that can still matter to it (`turnStartRecords`).
fn start_records(
    conn: &Connection,
    thread_id: &str,
    run_id: &RunId,
    provider_thread: Option<&ProviderThread>,
    handoffs: &[ContextHandoff],
) -> Result<Records, Failure> {
    let bounded = provider_thread.and_then(|thread| {
        let native = thread.native_thread_ref.as_ref()?.native_id.as_ref()?;
        Some((thread, native.as_str()))
    });
    let column = |bounded: bool| {
        if bounded {
            "+thread_id ="
        } else {
            "thread_id ="
        }
    };

    let mut sql = Sql::new("SELECT payload_json FROM orchestration_v2_projection_runs WHERE");
    sql.push(column(bounded.is_some())).bind(thread_id);
    if let Some((thread, native)) = bounded {
        let provider = thread.id.as_str();
        let targets = handoffs
            .iter()
            .map(|handoff| &handoff.target_run_id)
            .collect::<Vec<_>>();
        let first = thread.first_run_ordinal.unwrap_or(0);
        sql.push(
            "AND run_id IN (
            SELECT run_id FROM orchestration_v2_projection_runs
              INDEXED BY orchestration_v2_projection_runs_turn_start_idx
            WHERE thread_id =",
        )
        .bind(thread_id)
        .push("AND")
        .push(EXCEPTIONS)
        .push("UNION ALL SELECT")
        .bind(run_id.as_str())
        .push("UNION ALL SELECT value FROM json_each(")
        .bind_list(&targets)?
        .push(
            ") UNION ALL
            SELECT run_id FROM orchestration_v2_projection_runs WHERE thread_id =",
        )
        .bind(thread_id)
        .push("AND ordinal =")
        // `ordinal - 1` of the first run is -1 for a thread that has none.
        .push(&format!("{}", i64::try_from(first).unwrap_or(i64::MAX) - 1))
        .push(
            "UNION ALL
            SELECT run_id FROM (
              SELECT run_id FROM orchestration_v2_projection_runs
                INDEXED BY orchestration_v2_projection_runs_thread_ordinal_idx
              WHERE thread_id =",
        )
        .bind(thread_id)
        .push(
            "AND status = 'completed' ORDER BY ordinal DESC LIMIT 1
            )
            UNION ALL
            SELECT run_id FROM (
              SELECT run_id FROM orchestration_v2_projection_runs
                INDEXED BY orchestration_v2_projection_runs_last_executed_idx
              WHERE thread_id =",
        )
        .bind(thread_id)
        .push(
            "AND status <> 'queued'
                AND NOT (status = 'cancelled' AND json_extract(payload_json, '$.startedAt') IS NULL)
                AND status = 'completed'
              ORDER BY completed_at IS NULL DESC, completed_at DESC, ordinal DESC, run_id DESC
              LIMIT 1
            )
            UNION ALL
            SELECT run_id FROM (
              SELECT attempt.run_id FROM orchestration_v2_projection_provider_turns AS turn
                INDEXED BY orchestration_v2_projection_provider_turns_usage_idx
              CROSS JOIN orchestration_v2_projection_run_attempts AS attempt
                ON attempt.attempt_id = turn.run_attempt_id
              CROSS JOIN orchestration_v2_projection_runs AS source
                ON source.run_id = attempt.run_id
              WHERE EXISTS (
                  SELECT 1 FROM orchestration_v2_projection_run_attempts AS latest_attempt
                  WHERE latest_attempt.attempt_id = (
                    SELECT json_extract(payload_json, '$.activeAttemptId')
                    FROM orchestration_v2_projection_runs
                      INDEXED BY orchestration_v2_projection_runs_thread_ordinal_idx
                    WHERE thread_id =",
        )
        .bind(thread_id)
        .push(
            "AND status = 'completed' ORDER BY ordinal DESC LIMIT 1
                  )
                    AND latest_attempt.provider_thread_id =",
        )
        .bind(provider)
        .push("AND json_extract(latest_attempt.payload_json, '$.nativeThreadId') =")
        .bind(native)
        .push(") AND turn.provider_thread_id =")
        .bind(provider)
        .push(
            "AND json_extract(turn.payload_json, '$.tokenUsage') IS NOT NULL
                AND attempt.provider_thread_id =",
        )
        .bind(provider)
        .push(
            "AND attempt.root_node_id = turn.node_id
                AND json_extract(attempt.payload_json, '$.nativeThreadId') =",
        )
        .bind(native)
        .push(
            "AND source.status <> 'rolled_back'
              ORDER BY (CASE
                WHEN lower(json_extract(turn.payload_json, '$.tokenUsage.updatedAt')) = 'now' THEN NULL
                ELSE julianday(json_extract(turn.payload_json, '$.tokenUsage.updatedAt'))
              END) DESC, turn.ordinal ASC LIMIT 1
            )
          )",
        );
    }
    sql.push("ORDER BY ordinal ASC");
    let runs: Vec<Run> = sql.payloads(conn)?;

    let mut sql =
        Sql::new("SELECT payload_json FROM orchestration_v2_projection_run_attempts WHERE");
    sql.push(column(bounded.is_some())).bind(thread_id);
    if bounded.is_some() {
        let ids = runs.iter().map(|run| &run.id).collect::<Vec<_>>();
        sql.push("AND run_id IN").each(&ids)?;
    }
    sql.push("ORDER BY run_id ASC, attempt_ordinal ASC");
    let attempts: Vec<RunAttempt> = sql.payloads(conn)?;

    let mut sql =
        Sql::new("SELECT payload_json FROM orchestration_v2_projection_provider_turns WHERE");
    sql.push(column(bounded.is_some())).bind(thread_id);
    if let Some((thread, _)) = bounded {
        let ids = attempts
            .iter()
            .map(|attempt| &attempt.id)
            .collect::<Vec<_>>();
        sql.push(
            "AND rowid IN (
            SELECT rowid FROM orchestration_v2_projection_provider_turns
              INDEXED BY orchestration_v2_projection_provider_turns_attempt_idx
            WHERE run_attempt_id IN",
        )
        .each(&ids)?
        .push(
            "UNION ALL SELECT rowid FROM (
              SELECT rowid FROM orchestration_v2_projection_provider_turns
              WHERE provider_thread_id =",
        )
        .bind(thread.id.as_str())
        .push("ORDER BY ordinal DESC LIMIT 1))");
    }
    sql.push("ORDER BY provider_thread_id ASC, ordinal ASC");
    let provider_turns: Vec<ProviderTurn> = sql.payloads(conn)?;

    Ok(Records {
        runs,
        attempts,
        provider_turns,
        omitted: bounded.is_some(),
    })
}

/// The user messages that may be slash commands, whose turns defer context to
/// the next one (`DEFERRED_COMMAND_MESSAGE_CONDITION`). The partial index is
/// only used when the condition spells out the same characters.
fn deferred_commands(conn: &Connection, thread_id: &str) -> Result<Vec<Message>, Failure> {
    let mut sql = Sql::new(
        "SELECT payload_json FROM orchestration_v2_projection_messages
          INDEXED BY orchestration_v2_projection_messages_deferred_command_idx
        WHERE thread_id =",
    );
    sql.bind(thread_id)
        .push("AND role = 'user' AND json_valid(payload_json) AND trim(json_extract(payload_json, '$.text'),")
        .push(&format!("'{TRIM_WHITESPACE}'"))
        .push(") GLOB '/*' ORDER BY created_at ASC, message_id ASC");
    sql.payloads(conn)
}

struct Recent<'a> {
    thread: &'a Thread,
    run_id: &'a RunId,
    provider_thread: Option<&'a ProviderThread>,
    records: &'a Records,
    handoffs: &'a [ContextHandoff],
    deferred: &'a [Message],
}

/// Whether the runs left out matter after all. A delivered ordinary prompt on
/// this native session stands for the completed prompts before it; a rewind or
/// an unsent command can expose the earlier history again.
fn needs_history(recent: &Recent<'_>) -> bool {
    let Recent {
        thread,
        run_id,
        provider_thread,
        records,
        handoffs,
        deferred,
    } = *recent;
    let Some(last) = records
        .runs
        .iter()
        .rfind(|run| run.status == RunStatus::Completed)
    else {
        return false;
    };
    if !records.omitted {
        return false;
    }
    let Some(starting) = records.runs.iter().find(|run| run.id == *run_id) else {
        return true;
    };
    if starting.ordinal <= last.ordinal
        || present(&starting.manual_continuation_of_run_id)
        || last.provider_thread_id != starting.provider_thread_id
        || last.started_at.is_none()
        || present(&last.restart_continuation_of_run_id)
    {
        return true;
    }
    let Some(accepted) = records
        .attempts
        .iter()
        .find(|attempt| Some(&attempt.id) == last.active_attempt_id.as_ref())
    else {
        return true;
    };
    let native = provider_thread
        .and_then(|thread| thread.native_thread_ref.as_ref())
        .and_then(|reference| reference.native_id.as_ref());
    let accepted_native = accepted.native_thread_id.as_ref().and_then(Option::as_ref);
    if accepted.started_at.is_none()
        || Some(&accepted.provider_thread_id) != starting.provider_thread_id.as_ref()
        || accepted_native.map(String::as_str) != native.map(|id| id.as_str())
    {
        return true;
    }
    let last_turn = records.provider_turns.iter().rfind(|turn| {
        turn.run_attempt_id.as_ref() == Some(&accepted.id)
            && Some(&turn.provider_thread_id) == starting.provider_thread_id.as_ref()
    });
    last_turn.is_none_or(|turn| {
        turn.status != TurnStatus::Completed || matches!(turn.prompt_dropped, Some(Some(_)))
    }) || deferred
        .iter()
        .any(|message| message.id == last.user_message_id && is_slash_command_message(message))
        || records.runs.iter().any(|source| {
            (source.status == RunStatus::RolledBack && source.ordinal > last.ordinal)
                || (source.status == RunStatus::Completed
                    && talia_rules::run_ran_after(source, last))
        })
        || handoffs.iter().any(|handoff| {
            let delivery = handoff.delivery.as_ref().and_then(Option::as_ref);
            handoff.status == HandoffStatus::Ready
                && (handoff.target_run_id == *run_id
                    || delivery.is_some_and(|delivery| delivery.status == DeliveryStatus::Pending)
                    || (Some(&handoff.to_provider_thread_id)
                        == starting.provider_thread_id.as_ref()
                        && delivery.is_none()))
        })
        || watch_stopped_since(thread, last)
}

fn present<T>(field: &Option<Option<T>>) -> bool {
    matches!(field, Some(Some(_)))
}

/// Whether a pull request watch was stopped since the run was requested.
fn watch_stopped_since(thread: &Thread, run: &Run) -> bool {
    let requested = run.requested_at.epoch_millis();
    thread
        .pull_requests
        .iter()
        .flatten()
        .flatten()
        .filter_map(|link| {
            link.ended_watch
                .as_ref()?
                .as_ref()?
                .stopped_at
                .as_ref()?
                .as_ref()
        })
        // Stored times name their zone.
        .any(|stopped| {
            date_parse_in(stopped, &Zone::utc()).is_some_and(|millis| millis >= requested)
        })
}

/// `isSlashCommandMessage` (`ContextHandoffDelivery.ts:18-27`); `\s` is
/// JavaScript's.
fn is_slash_command_message(message: &Message) -> bool {
    static SLASH_COMMAND: LazyLock<Regex> = LazyLock::new(|| {
        let space = r"\t\n\x{B}\x{C}\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
        crate::control::pattern(&format!("^[{space}]*/[^{space}/]+(?:[{space}]|$)"))
    });
    message.role == Role::User && SLASH_COMMAND.is_match(&message.text)
}

/// `unsentManualContinuationSource` (`orchestrationV2ManualContinuation.ts`):
/// the earlier run whose prompt never reached the provider.
fn unsent_continuation_source<'a>(
    run: Option<&Run>,
    runs: &'a [Run],
    attempts: &[RunAttempt],
    turns: &[ProviderTurn],
) -> Option<&'a Run> {
    let accepted = turns
        .iter()
        .filter(|turn| talia_rules::is_delivered_provider_turn(turn))
        .filter_map(|turn| turn.run_attempt_id.as_ref())
        .collect::<Vec<_>>();
    let latest = |run_id: &RunId, matches: &dyn Fn(&RunAttempt) -> bool| {
        attempts
            .iter()
            .filter(|attempt| attempt.run_id == *run_id && matches(attempt))
            .map(|attempt| attempt.attempt_ordinal)
            .max()
            .unwrap_or(0)
    };
    let mut source_id = run?.manual_continuation_of_run_id.clone().flatten();
    let mut visited = HashSet::new();
    while let Some(id) = source_id {
        if !visited.insert(id.clone()) {
            break;
        }
        let source = runs.iter().rfind(|source| source.id == id)?;
        let sent = latest(&id, &|attempt| accepted.contains(&&attempt.id));
        // An accepted attempt delivered everything before it; only a later
        // steering restart's message is unsent.
        let restarted = latest(&id, &|attempt| {
            attempt.reason == AttemptReason::SteeringRestart
        });
        if restarted > sent {
            return Some(source);
        }
        if sent > 0 {
            return None;
        }
        let Some(before) = &source.manual_continuation_of_run_id else {
            return Some(source);
        };
        source_id = before.clone();
    }
    None
}

/// Whether a forked thread begins with the conversation it was forked from
/// (`inheritsForkConversation`).
fn inherits_fork_conversation(
    thread: &Thread,
    transfers: &[ContextTransfer],
    handoffs: &[ContextHandoff],
) -> bool {
    if !matches!(thread.forked_from, Some(ForkedFrom::Run(_))) {
        return false;
    }
    let resolution = transfers
        .iter()
        .find(|transfer| {
            transfer.r#type == TransferType::Fork && transfer.target_thread_id == thread.id
        })
        .and_then(|transfer| transfer.resolution.as_ref());
    let Some(Resolution::Variant1(portable)) = resolution else {
        return true;
    };
    handoffs.iter().any(|handoff| {
        handoff.id == portable.context_handoff_id
            && handoff
                .history
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(|history| !history.messages.is_empty())
    })
}
