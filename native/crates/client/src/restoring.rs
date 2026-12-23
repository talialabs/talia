//! The server bringing over the threads of the version before (`legacyThreadMigration` of the
//! lifecycle stream), and the words for it (`LegacyThreadMigrationToast`).

use serde_json::Value;

use crate::pull_branch::grouped;

/// What an event of the lifecycle stream says of it: how many threads while it runs, none once
/// it is over. Nothing for the other events.
#[must_use]
pub fn read(event: &Value) -> Option<Option<u64>> {
    if event["type"] != "legacyThreadMigration" {
        return None;
    }
    let payload = &event["payload"];
    let count = payload["totalThreadCount"].as_u64().unwrap_or(0);
    Some((payload["status"] == "running").then_some(count))
}

pub const TITLE: &str = "Restoring your threads…";

#[must_use]
pub fn words(count: u64) -> String {
    let threads = if count == 1 { "thread" } else { "threads" };
    format!(
        "Migrating {} {threads} from the previous version. You can keep working while this finishes.",
        grouped(count)
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_count_runs_and_ends() {
        let event = |status: &str| {
            json!({"type": "legacyThreadMigration",
                "payload": {"status": status, "totalThreadCount": 1204}})
        };
        assert_eq!(read(&event("running")), Some(Some(1204)));
        assert_eq!(read(&event("complete")), Some(None));
        assert_eq!(read(&json!({"type": "ready", "payload": {}})), None);
        assert_eq!(
            words(1204),
            "Migrating 1,204 threads from the previous version. You can keep working while this \
             finishes."
        );
        assert!(words(1).starts_with("Migrating 1 thread from"));
    }
}
