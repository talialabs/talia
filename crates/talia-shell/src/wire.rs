//! The compact form a client asks for (`orchestrationV2ShellWire.ts`):
//! `compactShell` leaves out every field that has its default, `compactIds`
//! writes a repeated string once and refers to it by number.

use std::collections::HashMap;

use serde_json::{Map, Value};

/// What a client asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Form {
    pub compact_shell: bool,
    pub compact_ids: bool,
}

const NULL_DEFAULTS: [&str; 33] = [
    "branch",
    "worktreePath",
    "forkedFrom",
    "activeProviderThreadId",
    "latestRunId",
    "latestRunRequestedAt",
    "latestRunStartedAt",
    "latestRunCompletedAt",
    "activeRunId",
    "activityRunStartedAt",
    "activityRunStatus",
    "lastError",
    "lastErrorClass",
    "lastErrorCode",
    "usageLimitResetAt",
    "pendingRuntimeRequest",
    "latestVisibleMessage",
    "latestUserMessageAt",
    "latestUserAuthoredMessageAt",
    "goal",
    "archivedAt",
    "settledOverride",
    "settledAt",
    "unsettledAt",
    "snoozedUntil",
    "snoozedAt",
    "limitRecovery",
    "pinnedAt",
    "autoSettleDisabledAt",
    "pinOrderKey",
    "lastVisitedAt",
    "opens",
    "titleRegeneration",
];

const FALSE_DEFAULTS: [&str; 5] = [
    "latestRunStopRequested",
    "latestRunBackgroundWake",
    "latestRunQuiet",
    "blockedOnThreadWait",
    "hasActionableProposedPlan",
];

fn remove_if(row: &mut Map<String, Value>, key: &str, test: impl FnOnce(&Value) -> bool) {
    if row.get(key).is_some_and(test) {
        row.remove(key);
    }
}

fn compact_thread(value: &mut Value) {
    let Value::Object(row) = value else {
        return;
    };
    // The fields derived from others, while the others are still there.
    let same_instance = row.get("providerInstanceId")
        == row.get("modelSelection").and_then(|m| m.get("instanceId"));
    let same_count = row.get("visibleItemCount") == row.get("itemCount");
    let changed_at = match row.get("settledAt") {
        Some(Value::String(_)) => row.get("settledAt"),
        _ => row.get("createdAt"),
    };
    let unchanged = row.get("updatedAt") == changed_at;
    for (key, derived) in [
        ("providerInstanceId", same_instance),
        ("visibleItemCount", same_count),
        ("updatedAt", unchanged),
    ] {
        if derived {
            row.remove(key);
        }
    }
    let id = row.get("id").cloned();
    if let Some(Value::Object(lineage)) = row.get_mut("lineage") {
        remove_if(lineage, "parentThreadId", Value::is_null);
        remove_if(lineage, "relationshipToParent", Value::is_null);
        remove_if(lineage, "rootThreadId", |root| Some(root) == id.as_ref());
        if lineage.is_empty() {
            row.remove("lineage");
        }
    }
    for key in NULL_DEFAULTS
        .into_iter()
        .chain(["lastTitleRegeneration", "deletedAt"])
    {
        remove_if(row, key, Value::is_null);
    }
    for key in FALSE_DEFAULTS {
        remove_if(row, key, |v| v == &Value::Bool(false));
    }
    for (key, default) in [
        ("createdBy", "user"),
        ("creationSource", "web"),
        ("runtimeMode", "full-access"),
        ("interactionMode", "default"),
        ("status", "idle"),
    ] {
        remove_if(row, key, |v| v == default);
    }
    for key in ["pendingGuestMessageCount", "itemCount"] {
        remove_if(row, key, |v| v == 0);
    }
    for key in ["pendingBackgroundTasks", "providerInstanceHistory"] {
        remove_if(row, key, |v| v.as_array().is_some_and(Vec::is_empty));
    }
}

fn compact_project(value: &mut Value) {
    let Value::Object(row) = value else {
        return;
    };
    if row.get("updatedAt") == row.get("createdAt") {
        row.remove("updatedAt");
    }
    remove_if(row, "defaultModelSelection", Value::is_null);
    remove_if(row, "scripts", |v| v.as_array().is_some_and(Vec::is_empty));
}

/// The lists of a container, in the order its strings are numbered.
const THREAD_LISTS: [&str; 2] = ["threads", "archivedThreads"];

fn compact_container(container: &mut Map<String, Value>) {
    for row in rows(container, "projects") {
        compact_project(row);
    }
    for key in THREAD_LISTS {
        for row in rows(container, key) {
            compact_thread(row);
        }
    }
    for key in ["projects", "threads", "archivedThreads", "counts"] {
        remove_if(container, key, |v| v.as_array().is_some_and(Vec::is_empty));
    }
}

fn rows<'a>(container: &'a mut Map<String, Value>, key: &str) -> &'a mut [Value] {
    match container.get_mut(key) {
        Some(Value::Array(rows)) => rows,
        _ => &mut [],
    }
}

/// Every string of the container that may be written by number, in the order
/// numbers are given out.
fn each_string(container: &mut Map<String, Value>, visit: &mut impl FnMut(&mut Value)) {
    fn keys(row: &mut Value, names: &[&str], visit: &mut impl FnMut(&mut Value)) {
        for name in names {
            if let Some(value) = row.get_mut(*name) {
                visit(value);
            }
        }
    }
    for project in rows(container, "projects") {
        keys(project, &["id", "workspaceRoot"], visit);
        if let Some(selection) = project.get_mut("defaultModelSelection") {
            keys(selection, &["instanceId", "model"], visit);
        }
    }
    for list in THREAD_LISTS {
        for thread in rows(container, list) {
            let names = [
                "id",
                "projectId",
                "providerInstanceId",
                "branch",
                "worktreePath",
                "activeProviderThreadId",
                "latestRunId",
                "activeRunId",
            ];
            keys(thread, &names, visit);
            if let Some(selection) = thread.get_mut("modelSelection") {
                keys(selection, &["instanceId", "model"], visit);
            }
            if let Some(lineage) = thread.get_mut("lineage") {
                keys(lineage, &["parentThreadId", "rootThreadId"], visit);
            }
            if let Some(Value::Array(history)) = thread.get_mut("providerInstanceHistory") {
                history.iter_mut().for_each(&mut *visit);
            }
        }
    }
    if let Some(Value::Object(older)) = container.get_mut("olderSettled") {
        for count in rows(older, "counts") {
            keys(count, &["projectId"], visit);
        }
    }
    for count in rows(container, "counts") {
        keys(count, &["projectId"], visit);
    }
}

fn intern(container: &mut Map<String, Value>) -> Vec<Value> {
    let mut seen: HashMap<String, u32> = HashMap::new();
    // A string is copied when it is first met, not each time.
    each_string(container, &mut |value| {
        if let Value::String(text) = value
            && text.encode_utf16().nth(1).is_some()
        {
            match seen.get_mut(text.as_str()) {
                Some(count) => *count += 1,
                None => {
                    seen.insert(text.clone(), 1);
                }
            }
        }
    });
    let mut ids: Vec<Value> = Vec::new();
    let mut numbers: HashMap<String, usize> = HashMap::new();
    each_string(container, &mut |value| {
        let Value::String(text) = value else {
            return;
        };
        if seen.get(text.as_str()).is_none_or(|count| *count < 2) {
            return;
        }
        let number = match numbers.get(text.as_str()) {
            Some(number) => *number,
            None => {
                numbers.insert(text.clone(), ids.len());
                ids.push(Value::String(text.clone()));
                ids.len() - 1
            }
        };
        *value = number.into();
    });
    ids
}

impl Form {
    /// A whole container: a snapshot, a page or a thread family.
    pub(crate) fn snapshot(self, mut snapshot: Map<String, Value>) -> Value {
        if self.compact_shell {
            compact_container(&mut snapshot);
            snapshot.insert("compactShell".to_owned(), true.into());
        }
        if self.compact_ids {
            let ids = intern(&mut snapshot);
            if !ids.is_empty() {
                snapshot.insert("ids".to_owned(), ids.into());
            }
        }
        Value::Object(snapshot)
    }

    /// A stream item. `item` is `{kind, ...}`.
    pub(crate) fn item(self, mut item: Map<String, Value>) -> Value {
        let kind = item.get("kind").and_then(Value::as_str).unwrap_or_default();
        match kind {
            "snapshot" => {
                let Some(Value::Object(mut snapshot)) = item.remove("snapshot") else {
                    return Value::Object(item);
                };
                if self.compact_shell {
                    compact_container(&mut snapshot);
                    item.insert("compactShell".to_owned(), true.into());
                }
                if self.compact_ids {
                    let ids = intern(&mut snapshot);
                    if !ids.is_empty() {
                        item.insert("ids".to_owned(), ids.into());
                    }
                }
                item.insert("snapshot".to_owned(), snapshot.into());
            }
            "thread.updated" | "project.updated" if self.compact_shell => {
                if let Some(row) = item.get_mut("thread") {
                    compact_thread(row);
                }
                if let Some(row) = item.get_mut("project") {
                    compact_project(row);
                }
                item.insert("compactShell".to_owned(), true.into());
            }
            _ => {}
        }
        Value::Object(item)
    }
}
