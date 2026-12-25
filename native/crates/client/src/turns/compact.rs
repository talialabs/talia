//! Compacting the context: when it can be asked for, and how the server's item reads.

use crate::thread::{Item, Kind, Older, RunStatus, Status, ThreadView};

/// The message that asks for it, sent by itself.
pub const COMMAND: &str = "/compact";

/// Whether a message is that request and nothing else.
#[must_use]
pub fn is_command(text: &str, attachments: bool) -> bool {
    !attachments && text.trim().eq_ignore_ascii_case(COMMAND)
}

/// Whether a turn item is still under way (`isOrchestrationV2WorkActive`).
#[must_use]
pub fn is_active(status: &str) -> bool {
    matches!(status, "pending" | "running" | "waiting")
}

/// `61234` as `61.2K`, as the web app's `formatTokens` writes it.
#[must_use]
pub fn tokens(value: u64) -> String {
    if value < 1_000 {
        return value.to_string();
    }
    let (mut unit, mut size) = (0, 1_000_u64);
    // The unit is chosen after rounding, so 999,999 reads 1M rather than 1000K.
    while unit < 3 && u128::from(value) * 2 >= u128::from(size) * 1_999 {
        (unit, size) = (unit + 1, size * 1_000);
    }
    let digits: u32 = match value / size {
        100.. => 0,
        10.. => 1,
        _ => 2,
    };
    let scale = 10_u64.pow(digits);
    let rounded = (u128::from(value) * u128::from(scale) + u128::from(size) / 2) / u128::from(size);
    let whole = rounded / u128::from(scale);
    let part = format!(
        "{:0width$}",
        rounded % u128::from(scale),
        width = digits as usize
    );
    let part = part.trim_end_matches('0');
    let point = if part.is_empty() { "" } else { "." };
    format!("{whole}{point}{part}{}", ["K", "M", "B", "T"][unit])
}

/// What stands on the line of a compaction that is over (`contextCompactionLabel`).
#[must_use]
pub fn words(status: &str, before: Option<u64>, after: Option<u64>) -> String {
    match status {
        "failed" => "Context compaction failed".to_owned(),
        "cancelled" | "interrupted" => "Context compaction stopped".to_owned(),
        status if is_active(status) => "Compacting context".to_owned(),
        _ => match (before, after) {
            (Some(before), Some(after)) => format!(
                "Context compacted {} \u{2192} {} tokens",
                tokens(before),
                tokens(after)
            ),
            _ => "Context compacted".to_owned(),
        },
    }
}

/// What the line of a turn says that was asked to compact and has no item of its own for that.
/// `compacting`: while it does.
#[must_use]
pub fn asked_words(run: RunStatus, compacting: &'static str) -> &'static str {
    match run {
        RunStatus::Running | RunStatus::Held => compacting,
        RunStatus::Interrupted => "Context compaction stopped",
        RunStatus::Failed => "Context compaction failed",
        RunStatus::Completed | RunStatus::RolledBack => "Context compaction",
    }
}

#[must_use]
pub fn asked_status(run: RunStatus) -> Status {
    match run {
        RunStatus::Running | RunStatus::Held => Status::Running,
        RunStatus::Interrupted => Status::Cancelled,
        RunStatus::Failed => Status::Failed,
        RunStatus::Completed | RunStatus::RolledBack => Status::Done,
    }
}

/// What decides whether the button works, in the web app's terms.
#[derive(Clone, Copy, Debug, Default)]
pub struct Asking {
    /// A turn runs.
    pub working: bool,
    /// An approval or a question waits.
    pub pending: bool,
    /// The provider has a `/compact` command.
    pub supported: bool,
    /// The conversation has something to compact. See [`has_conversation`].
    pub compactable: bool,
    /// Anything else: not connected, not loaded, a request on its way.
    pub other: bool,
}

/// Why compacting cannot start now, in the web app's words. `None` when it can.
#[must_use]
pub fn unavailable(asking: Asking) -> Option<&'static str> {
    if asking.working {
        Some("Compact when the agent finishes")
    } else if asking.pending {
        Some("Answer the pending request first")
    } else if !asking.supported {
        Some("This provider cannot compact on request")
    } else if !asking.compactable {
        Some("Nothing to compact yet")
    } else if asking.other {
        Some("Compacting is unavailable right now")
    } else {
        None
    }
}

/// Something was said that is not the request itself (`hasCompactableConversation`).
#[must_use]
pub fn has_conversation(thread: &ThreadView) -> bool {
    let said = |item: &std::sync::Arc<Item>| match &item.kind {
        Kind::User {
            text, attachments, ..
        } => !is_command(text, !attachments.is_empty()),
        _ => false,
    };
    thread.older != Older::None || thread.items.iter().any(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_read_as_the_web_app_writes_them() {
        let cases = [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (1_500, "1.5K"),
            (4_835, "4.84K"),
            (37_296, "37.3K"),
            (99_950, "100K"),
            (999_499, "999K"),
            (999_500, "1M"),
            (999_999, "1M"),
            (1_250_000, "1.25M"),
        ];
        for (value, text) in cases {
            assert_eq!(tokens(value), text, "{value}");
        }
    }

    #[test]
    fn a_compaction_says_how_it_ended() {
        assert_eq!(
            words("completed", Some(37_296), Some(4_835)),
            "Context compacted 37.3K \u{2192} 4.84K tokens"
        );
        assert_eq!(words("completed", Some(5), None), "Context compacted");
        assert_eq!(words("failed", None, None), "Context compaction failed");
        assert_eq!(words("cancelled", None, None), "Context compaction stopped");
    }

    #[test]
    fn the_first_reason_that_applies_is_said() {
        let fine = Asking {
            supported: true,
            compactable: true,
            ..Asking::default()
        };
        assert_eq!(unavailable(fine), None);
        let busy = Asking {
            working: true,
            pending: true,
            ..Asking::default()
        };
        assert_eq!(unavailable(busy), Some("Compact when the agent finishes"));
        let asked = Asking {
            pending: true,
            ..Asking::default()
        };
        assert_eq!(unavailable(asked), Some("Answer the pending request first"));
        assert_eq!(
            unavailable(Asking::default()),
            Some("This provider cannot compact on request")
        );
    }
}
