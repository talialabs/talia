//! What a person is told when a command fails (`UserFacingErrors.ts`).

use crate::policy::CapabilityUnsupported;

/// Messages that only say that dispatching failed.
const GENERIC_ERROR_PREFIXES: [&str; 3] = [
    "Failed to dispatch orchestration V2 command",
    "Failed to dispatch orchestration command ",
    "Provider adapter failed while dispatching orchestration command ",
];

const DATABASE_ERROR: &str = "The T3 Code server could not complete this database request. Retry once; if it still fails, check the server logs for the database error.";

fn sqlite_recovery_message(primary_code: i32) -> Option<&'static str> {
    Some(match primary_code {
        5 => {
            "The T3 Code server database is busy (SQLITE_BUSY). Wait a moment, then retry. If this keeps happening, check for another T3 Code process using the same data directory on the server."
        }
        6 => {
            "The T3 Code server database is locked (SQLITE_LOCKED). Wait a moment, then retry. If this keeps happening, check the server logs for the process holding the database lock."
        }
        8 => {
            "The T3 Code server database is read-only (SQLITE_READONLY). On the machine running the server, check that its data directory is writable and its disk is mounted read-write, then retry."
        }
        10 => {
            "The T3 Code server could not read or write its database (SQLITE_IOERR). On the machine running the server, check free disk space and disk health, then retry. If it still fails, check the server logs."
        }
        11 => {
            "The T3 Code server database appears damaged (SQLITE_CORRUPT). Preserve the server data directory and check the server logs before restoring a database backup."
        }
        13 => {
            "The T3 Code server could not save this change because its database or disk is full (SQLITE_FULL). Free space on the machine running the server, then retry. If space is available, check the server logs for a database size limit."
        }
        14 => {
            "The T3 Code server could not open a database file (SQLITE_CANTOPEN). On the machine running the server, check free disk space and that its data and temporary directories exist and are writable, then retry. If it still fails, check the server logs."
        }
        26 => {
            "The T3 Code server could not read its database file (SQLITE_NOTADB). Preserve the server data directory and check the configured database path and server logs before restoring a database backup."
        }
        _ => return None,
    })
}

/// What to tell a person about a failed database request, given SQLite's
/// extended result code when there is one (`databaseErrorMessage`).
#[must_use]
pub fn database_error_message(extended_code: Option<i32>) -> &'static str {
    extended_code
        .filter(|code| *code > 0)
        .and_then(|code| sqlite_recovery_message(code & 0xff))
        .unwrap_or(DATABASE_ERROR)
}

/// `providerDisplayName`.
#[must_use]
pub fn provider_display_name(instance_id: &str) -> String {
    let known = match instance_id {
        "antigravity" => Some("Antigravity"),
        "codex" => Some("Codex"),
        "claudeAgent" => Some("Claude"),
        "cursor" => Some("Grok Build"),
        "grok" => Some("Grok Build (legacy ACP)"),
        "fx" => Some("fx"),
        "kiro" => Some("Kiro"),
        "muse" => Some("Muse Code"),
        "acpRegistry" => Some("ACP Registry"),
        "pi" => Some("Pi"),
        "opencode" => Some("OpenCode"),
        _ => None,
    };
    if let Some(known) = known {
        return known.to_owned();
    }
    let split = instance_id.len().checked_sub("Agent".len());
    let stem = split
        .and_then(|split| instance_id.split_at_checked(split))
        .filter(|(_, suffix)| suffix.eq_ignore_ascii_case("Agent"))
        .map_or(instance_id, |(stem, _)| stem);
    let mut letters = talia_prims::js::trim(stem).chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => instance_id.to_owned(),
    }
}

impl CapabilityUnsupported {
    /// The sentence a person is shown for this refusal
    /// (`policyRejectionMessage`).
    #[must_use]
    pub fn user_message(&self) -> String {
        capability_rejection_message(&self.provider_instance_id, self.capability.as_str())
            .unwrap_or_else(|| self.to_string())
    }
}

/// `CAPABILITY_REJECTION_MESSAGES`; `None` for a capability without one.
#[must_use]
pub fn capability_rejection_message(instance_id: &str, capability: &str) -> Option<String> {
    let rest = match capability {
        "queued_messages" => "cannot queue messages behind an active run.",
        "active_steering" | "interrupt_restart_steering" => {
            "cannot redirect an active run. Stop it first, then send the message."
        }
        "interrupt" => "cannot stop a run once it has started.",
        "native_fork" => "cannot fork this thread natively.",
        "fork_from_turn" => "cannot fork from an earlier point in this thread.",
        "rollback" => {
            "cannot rewind its conversation, so this checkpoint cannot be restored on this thread."
        }
        "rollback_snapshot" => {
            "did not report its rewound conversation state, so the checkpoint was not restored."
        }
        "context_handoff" => "cannot receive the context handoff needed for this switch.",
        "strong_terminal_status" => "cannot confirm when its runs finish reliably enough for this.",
        _ => return None,
    };
    Some(format!("{} {rest}", provider_display_name(instance_id)))
}

/// The message to show for a failed dispatch, out of the messages of the error
/// and its causes, outermost first (`userFacingDispatchErrorMessage`). The
/// caller puts [`database_error_message`] alone in place of a database error
/// and what caused it, and the refusal sentence in place of a refusal.
#[must_use]
pub fn dispatch_error_message<'a>(messages: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let mut seen: Vec<&str> = Vec::new();
    for message in messages {
        let message = talia_prims::js::trim(message);
        if !message.is_empty()
            && !GENERIC_ERROR_PREFIXES
                .iter()
                .any(|prefix| message.starts_with(prefix))
            && !seen.contains(&message)
        {
            seen.push(message);
        }
    }
    seen.pop()
}
