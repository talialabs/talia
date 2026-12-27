//! The offer to give back the space a database still holds after history cleanup
//! (`DatabaseStorageNotice.tsx`, `shouldRecommendDatabaseCompaction` and `databaseReclaimMinutes`).

use serde_json::Value;

/// A stream: how big the database is, then again after each change.
pub const STATUS: &str = "server.getDatabaseStorage";
/// Rewrites the database. It needs the right to maintain the machine.
pub const RECLAIM: &str = "server.reclaimDatabaseSpace";

const GIB: u64 = 1 << 30;
/// Less than this is not worth asking about.
const WORTH_IT: u64 = GIB;

/// The capability and the setting of the same name: the server deletes old tool calls.
pub const DELETES_OLD: &str = "deleteOldToolCalls";

/// How big the whole database is, as said: "8.0 GiB".
#[must_use]
pub fn size(status: &Value) -> Option<String> {
    let all = status["databaseBytes"].as_u64()?;
    Some(if all < GIB {
        format!("{} MiB", all.div_ceil(1 << 20))
    } else {
        format!("{:.1} GiB", all as f64 / GIB as f64)
    })
}

/// A database that is worth rewriting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Storage {
    reclaimable: u64,
    live: u64,
    /// What a person can run instead.
    pub command: String,
    /// The server can do it itself.
    pub can_reclaim: bool,
    /// Why the last attempt failed.
    pub failure: Option<String>,
}

impl Storage {
    /// The status, when it is one to offer a rewrite for.
    #[must_use]
    pub fn worth_it(status: &Value) -> Option<Self> {
        let reclaimable = status["reclaimableBytes"].as_u64()?;
        if status["incrementalVacuumEnabled"] != false || reclaimable < WORTH_IT {
            return None;
        }
        let all = status["databaseBytes"].as_u64()?;
        Some(Self {
            reclaimable,
            live: all.saturating_sub(reclaimable),
            command: status["compactCommand"].as_str()?.to_owned(),
            can_reclaim: status["canReclaim"] == true,
            failure: status["reclaimFailure"].as_str().map(str::to_owned),
        })
    }

    /// The space, as said: "1.5 GiB".
    #[must_use]
    pub fn amount(&self) -> String {
        format!("{:.1} GiB", self.reclaimable as f64 / GIB as f64)
    }

    /// The minutes the rewrite takes, at 30 s for each GiB that stays.
    #[must_use]
    pub fn minutes(&self) -> u64 {
        self.live.div_ceil(2 * GIB).max(1)
    }
}

/// What a refused [`RECLAIM`] says: the server's reason, which is not where the words of other
/// refusals are.
#[must_use]
pub fn refused(text: &str) -> String {
    let error = serde_json::from_str::<Value>(text).ok();
    let reason = error.as_ref().and_then(|error| error["reason"].as_str());
    reason.unwrap_or(text).to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn status(all: u64, free: u64) -> Value {
        json!({
            "databaseBytes": all,
            "reclaimableBytes": free,
            "incrementalVacuumEnabled": false,
            "compactCommand": "sqlite3 'x' 'VACUUM'",
            "canReclaim": true,
        })
    }

    #[test]
    fn a_database_is_offered_from_a_gibibyte_that_only_a_rewrite_gives_back() {
        assert_eq!(Storage::worth_it(&status(4 * GIB, GIB - 1)), None);
        let mut shrinks = status(4 * GIB, 2 * GIB);
        shrinks["incrementalVacuumEnabled"] = json!(true);
        assert_eq!(Storage::worth_it(&shrinks), None);
        assert_eq!(Storage::worth_it(&Value::Null), None);
        let one = Storage::worth_it(&status(4 * GIB, GIB)).expect("worth it");
        assert_eq!((one.amount(), one.minutes()), ("1.0 GiB".to_owned(), 2));
        let one = Storage::worth_it(&status(2 * GIB, GIB + GIB / 2)).expect("worth it");
        assert_eq!((one.amount(), one.minutes()), ("1.5 GiB".to_owned(), 1));
    }

    #[test]
    fn its_size_is_said_in_words() {
        let said = |all| size(&status(all, 0)).expect("a size");
        assert_eq!(said(8 * GIB), "8.0 GiB");
        assert_eq!(said(GIB - 1), "1024 MiB");
        assert_eq!(said(3 << 20), "3 MiB");
        assert_eq!(size(&Value::Null), None);
    }

    #[test]
    fn a_refusal_says_the_servers_reason() {
        let text = r#"{"_tag":"DatabaseReclaimError","reason":"Wait until no agent works."}"#;
        assert_eq!(refused(text), "Wait until no agent works.");
        assert_eq!(refused("Not connected."), "Not connected.");
    }
}
