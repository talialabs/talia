//! `orchestration_command_receipts` (`persistence/OrchestrationCommandReceipts.ts`).

use talia_kernel::{CommandReceipt, ReceiptStatus};
use talia_model::{CommandId, Timestamp};
use talia_store::rusqlite::{Connection, OptionalExtension};
use talia_store::{Query, WriteTx};

use crate::error::Failure;
use crate::events::id;

const INSERT: &str = "INSERT INTO orchestration_command_receipts \
    (command_id, aggregate_kind, aggregate_id, command_type, accepted_at, result_sequence, \
     status, error) VALUES (?1, 'thread', ?2, ?3, ?4, ?5, ?6, ?7)";

fn execute(tx: &WriteTx<'_>, conflict: &str, receipt: &CommandReceipt) -> Result<usize, Failure> {
    let status = match receipt.status {
        ReceiptStatus::Accepted => "accepted",
        ReceiptStatus::Rejected => "rejected",
    };
    Ok(tx.run(
        &format!("{INSERT} {conflict}"),
        (
            receipt.command_id.as_str(),
            receipt.thread_id.as_str(),
            &receipt.command_type,
            receipt.accepted_at.to_string(),
            receipt.result_sequence,
            status,
            &receipt.error,
        ),
    )?)
}

/// False when the command id already has a receipt.
pub(crate) fn insert_if_absent(
    tx: &WriteTx<'_>,
    receipt: &CommandReceipt,
) -> Result<bool, Failure> {
    Ok(execute(tx, "ON CONFLICT(command_id) DO NOTHING", receipt)? == 1)
}

pub(crate) fn upsert(tx: &WriteTx<'_>, receipt: &CommandReceipt) -> Result<(), Failure> {
    let update = "ON CONFLICT (command_id) DO UPDATE SET \
        aggregate_kind = excluded.aggregate_kind, aggregate_id = excluded.aggregate_id, \
        command_type = excluded.command_type, accepted_at = excluded.accepted_at, \
        result_sequence = excluded.result_sequence, status = excluded.status, \
        error = excluded.error";
    execute(tx, update, receipt)?;
    Ok(())
}

/// What a command id stands for.
pub(crate) enum Found {
    None,
    /// The id was used by a project command.
    Project,
    Thread(CommandReceipt),
}

pub(crate) fn find(conn: &Connection, command_id: &CommandId) -> Result<Found, Failure> {
    let row = conn
        .prepare_cached(
            "SELECT aggregate_kind, aggregate_id, command_type, accepted_at, result_sequence, \
             status, error FROM orchestration_command_receipts WHERE command_id = ?1",
        )?
        .query_row([command_id.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })
        .optional()?;
    let Some((kind, aggregate_id, command_type, accepted_at, result_sequence, status, error)) = row
    else {
        return Ok(Found::None);
    };
    if kind != "thread" {
        return Ok(Found::Project);
    }
    let status = match status.as_str() {
        "accepted" => ReceiptStatus::Accepted,
        "rejected" => ReceiptStatus::Rejected,
        _ => {
            return Err(Failure::Stored {
                what: "receipt status",
                value: status,
            });
        }
    };
    Ok(Found::Thread(CommandReceipt {
        command_id: command_id.clone(),
        thread_id: id(aggregate_id)?,
        command_type,
        accepted_at: Timestamp::parse(&accepted_at)?,
        result_sequence,
        status,
        error,
    }))
}
