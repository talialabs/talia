use talia_contracts::datetime::DateTimeParseError;
use talia_model::CommandId;
use talia_store::rusqlite;

use crate::fold::FoldError;

/// Why a transaction or a read of the log failed. Callers of the kernel's
/// traits see it as the cause of a [`talia_kernel::SinkError`].
#[derive(Debug, thiserror::Error)]
pub(crate) enum Failure {
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("a value could not be written as JSON, or a stored one not read")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Text(#[from] talia_json::Error),
    #[error(transparent)]
    Date(#[from] DateTimeParseError),
    #[error("the read tables could not be updated")]
    Fold(#[source] FoldError),
    #[error("Command {0} was already used by a project command.")]
    ProjectCommand(CommandId),
    #[error("Command receipt {0} disappeared during its transaction.")]
    ReceiptGone(CommandId),
    #[error("Command {0} produced no orchestration events.")]
    NoEvents(CommandId),
    #[error("Unknown orchestration event type {kind} at sequence {sequence}.")]
    UnknownEvent { kind: String, sequence: i64 },
    #[error("The live event buffer is full. Resume from the last received sequence.")]
    BufferFull,
    #[error("The stored {what} has an unexpected value: {value}")]
    Stored { what: &'static str, value: String },
}
