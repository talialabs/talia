//! What still runs after a thread's turn ended
//! (`packages/shared/src/orchestrationV2PendingBackgroundWork.ts`), over the
//! stored JSON of its provider threads and pending items.

use serde_json::{Map, Value, json};

use crate::reply::is_tool;

/// A turn item the store found pending, or one that still owes a delivery.
pub(crate) struct Item {
    pub value: Value,
    /// The provider instance of the item's provider thread.
    pub provider_instance: Option<String>,
    pub owed_delivery: bool,
}

pub(crate) struct Work<'a> {
    pub provider_threads: &'a [Value],
    pub items: &'a [Item],
    /// Id and status of the run the shell presents.
    pub latest_run: Option<(&'a str, &'a str)>,
    pub active_provider_thread: Option<&'a str>,
    pub has_active_run: bool,
    pub pull_requests: Option<&'a Value>,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `String.prototype.trim`.
fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// `deriveBlockedOnThreadWait`: the running run does nothing but wait for
/// other threads.
pub(crate) fn blocked_on_thread_wait(active_run: &str, items: &[Item]) -> bool {
    let mut waits = false;
    for Item { value: item, .. } in items {
        let kind = text(item, "type").unwrap_or_default();
        let executes = matches!(
            kind,
            "command_execution"
                | "dynamic_tool"
                | "subagent"
                | "file_change"
                | "file_search"
                | "web_search"
                | "compaction"
        );
        if text(item, "runId") != Some(active_run)
            || !executes
            || !matches!(text(item, "status"), Some("running" | "waiting"))
            || (kind == "subagent" && text(item, "origin") == Some("app_owned"))
        {
            continue;
        }
        let name = text(item, "toolName").unwrap_or_default();
        let waiting = is_tool(name, "t3_thread_wait")
            || (is_tool(name, "delegate_task")
                && item.get("input").and_then(|input| text(input, "mode")) == Some("wait"));
        if kind != "dynamic_tool" || !waiting {
            return false;
        }
        waits = true;
    }
    waits
}

impl Work<'_> {
    fn provider_threads(&self) -> impl Iterator<Item = &Value> {
        self.provider_threads.iter().filter(|thread| {
            self.active_provider_thread
                .is_none_or(|active| text(thread, "id") == Some(active))
        })
    }

    fn pending_items(&self, owed: bool) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(move |item| {
            let value = &item.value;
            (owed || !item.owed_delivery)
                && matches!(
                    text(value, "type"),
                    Some("command_execution" | "dynamic_tool" | "subagent")
                )
                && matches!(
                    text(value, "status"),
                    Some("pending" | "running" | "waiting")
                )
                && !(text(value, "type") == Some("dynamic_tool")
                    && value.get("input").and_then(|input| input.get("persistent"))
                        == Some(&Value::Bool(true)))
        })
    }

    /// `derivePendingBackgroundWork`.
    pub(crate) fn pending_tasks(&self) -> Vec<Value> {
        if self.has_active_run {
            return Vec::new();
        }
        let status = self.latest_run.map(|(_, status)| status);
        match status {
            None | Some("rolled_back") => {
                return pull_request_watches(self.pull_requests)
                    .into_iter()
                    .map(|(_, task)| task)
                    .collect();
            }
            Some("cancelled" | "completed" | "failed" | "interrupted" | "waiting") => {}
            Some(_) => return Vec::new(),
        }
        let mut tasks = Tasks::default();
        for thread in self.provider_threads() {
            let pending = thread
                .get("pendingBackgroundTasks")
                .and_then(Value::as_array);
            for task in pending.into_iter().flatten().filter_map(Value::as_object) {
                add_provider_task(&mut tasks, task, thread.get("providerInstanceId"));
            }
        }
        // The other environment's child of a task that has no child here.
        let mut remote_children: Vec<(String, String)> = Vec::new();
        for item in self.pending_items(true) {
            let id = native_task_id(&item.value);
            let subagent = text(&item.value, "type") == Some("subagent");
            let child = text(&item.value, "childThreadId");
            if let Some(existing) = tasks.get_mut(&id) {
                if subagent
                    && existing.get("kind") == Some(&json!("subagent"))
                    && !existing.contains_key("childThreadId")
                    && !remote_children.iter().any(|(task, _)| *task == id)
                {
                    if let Some(child) = child {
                        existing.insert("childThreadId".to_owned(), child.into());
                    } else if let Some(key) = child_key(&item.value) {
                        remote_children.push((id, key));
                    }
                }
                continue;
            }
            if subagent
                && child.is_none()
                && let Some(key) = child_key(&item.value)
            {
                remote_children.push((id.clone(), key));
            }
            let task = task_from_item(&id, item);
            tasks.set(id, task);
        }
        for (id, task) in pull_request_watches(self.pull_requests) {
            if let Value::Object(task) = task {
                tasks.set(id, task);
            }
        }
        let mut children: Vec<String> = Vec::new();
        tasks
            .0
            .into_iter()
            .filter(|(id, task)| {
                if task.get("kind") != Some(&json!("subagent")) {
                    return true;
                }
                let key = task
                    .get("childThreadId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| {
                        let remote = remote_children.iter().find(|(task, _)| task == id);
                        remote.map(|(_, key)| key.clone())
                    });
                key.is_none_or(|key| {
                    let new = !children.contains(&key);
                    if new {
                        children.push(key);
                    }
                    new
                })
            })
            .map(|(_, task)| Value::Object(task))
            .collect()
    }

    /// `deriveRunningSubagentCount`.
    pub(crate) fn running_subagents(&self) -> u64 {
        if self.latest_run.is_some_and(|(_, s)| s == "rolled_back") {
            return 0;
        }
        let mut tasks: Vec<(String, Option<String>)> = Vec::new();
        let mut add = |id: String, child: Option<String>| match tasks
            .iter_mut()
            .find(|(task, _)| *task == id)
        {
            Some((_, existing)) => {
                if existing.is_none() {
                    *existing = child;
                }
            }
            None => tasks.push((id, child)),
        };
        for thread in self.provider_threads() {
            let pending = thread
                .get("pendingBackgroundTasks")
                .and_then(Value::as_array);
            for task in pending.into_iter().flatten() {
                let id = text(task, "taskId").unwrap_or_default();
                if text(task, "kind") == Some("subagent") && !id.is_empty() {
                    add(
                        id.to_owned(),
                        text(task, "childThreadId").map(str::to_owned),
                    );
                }
            }
        }
        for item in self.pending_items(false) {
            if text(&item.value, "type") == Some("subagent") {
                add(native_task_id(&item.value), child_key(&item.value));
            }
        }
        let mut children: Vec<&str> = Vec::new();
        let mut count = 0;
        for (_, child) in &tasks {
            if let Some(child) = child.as_deref() {
                if children.contains(&child) {
                    continue;
                }
                children.push(child);
            }
            count += 1;
        }
        count
    }
}

/// A `Map` of JavaScript: setting a key again keeps its place.
#[derive(Default)]
struct Tasks(Vec<(String, Map<String, Value>)>);

impl Tasks {
    fn get_mut(&mut self, id: &str) -> Option<&mut Map<String, Value>> {
        let found = self.0.iter_mut().find(|(task, _)| task == id);
        found.map(|(_, task)| task)
    }

    fn set(&mut self, id: String, task: Map<String, Value>) {
        match self.get_mut(&id) {
            Some(existing) => *existing = task,
            None => self.0.push((id, task)),
        }
    }
}

fn add_provider_task(tasks: &mut Tasks, task: &Map<String, Value>, instance: Option<&Value>) {
    let field = |key| task.get(key).and_then(Value::as_str);
    let Some(id) = field("taskId").filter(|id| !id.is_empty()) else {
        return;
    };
    let subagent = field("kind") == Some("subagent");
    if let Some(existing) = tasks.get_mut(id) {
        if subagent
            && existing.get("kind") == Some(&json!("subagent"))
            && !existing.contains_key("childThreadId")
            && let Some(child) = field("childThreadId")
        {
            existing.insert("childThreadId".to_owned(), child.into());
        }
        return;
    }
    let mut named = task.clone();
    named.remove("description");
    if subagent && let Some(instance) = instance {
        named.insert("providerInstanceId".to_owned(), instance.clone());
    }
    if let Some(description) = field("description").map(js_trim).filter(|d| !d.is_empty()) {
        named.insert("description".to_owned(), description.into());
    }
    tasks.set(id.to_owned(), named);
}

fn child_key(item: &Value) -> Option<String> {
    if let Some(child) = text(item, "childThreadId") {
        return Some(child.to_owned());
    }
    let remote = item.get("remoteChild")?;
    Some(format!(
        "{}:{}",
        text(remote, "environmentId")?,
        text(remote, "threadId")?
    ))
}

fn native_id(item: &Value) -> Option<&str> {
    let id = item.get("nativeItemRef").and_then(|r| text(r, "nativeId"));
    id.filter(|id| !id.is_empty())
}

fn native_task_id(item: &Value) -> String {
    if text(item, "type") == Some("subagent")
        && text(item, "origin") == Some("app_owned")
        && let Some(id) = text(item, "subagentId").filter(|id| !id.is_empty())
    {
        return id.to_owned();
    }
    native_id(item)
        .or_else(|| text(item, "id"))
        .unwrap_or_default()
        .to_owned()
}

fn description(item: &Value) -> Option<&str> {
    let trimmed = |key| text(item, key).map(js_trim).filter(|t| !t.is_empty());
    trimmed("title").or_else(|| match text(item, "type") {
        Some("command_execution") => trimmed("input"),
        Some("dynamic_tool") => trimmed("toolName"),
        Some("subagent") => trimmed("prompt"),
        _ => None,
    })
}

fn task_from_item(task_id: &str, item: &Item) -> Map<String, Value> {
    let value = &item.value;
    let mut task = Map::new();
    let mut set = |key: &str, field: Value| task.insert(key.to_owned(), field);
    set("taskId", task_id.into());
    if let Some(run) = text(value, "runId") {
        set("runId", run.into());
    }
    if let Some(description) = description(value) {
        set("description", description.into());
    }
    let item_id = text(value, "id").unwrap_or_default();
    if task_id != native_id(value).unwrap_or(item_id) {
        set("nativeItemId", item_id.into());
    }
    match text(value, "type") {
        Some("subagent") => {
            set("kind", "subagent".into());
            if let Some(instance) = &item.provider_instance {
                set("providerInstanceId", instance.as_str().into());
            }
            if let Some(child) = text(value, "childThreadId") {
                set("childThreadId", child.into());
            }
        }
        Some("command_execution") => {
            let monitor = value.get("monitor") == Some(&Value::Bool(true));
            set("kind", if monitor { "monitor" } else { "command" }.into());
        }
        _ => {
            set("kind", "background_task".into());
        }
    }
    task
}

/// `pullRequestWatchTasks`, each under its task id.
fn pull_request_watches(links: Option<&Value>) -> Vec<(String, Value)> {
    let links = links.and_then(Value::as_array).into_iter().flatten();
    links
        .filter_map(|link| {
            let watch = link.get("watch").filter(|w| !w.is_null())?;
            if text(link, "source") == Some("stack-dismissed") {
                return None;
            }
            let number = link.get("number")?.as_u64()?;
            let id = format!(
                "pull-request-watch:{}/{}#{number}",
                text(link, "host")?.to_lowercase(),
                text(link, "repository")?.to_lowercase()
            );
            let mut task = json!({
                "taskId": id,
                "description": format!("Watching pull request #{number}"),
                "kind": "monitor",
            });
            let done = watch.get("checksPending") == Some(&Value::Bool(false))
                && text(watch, "until") != Some("merged")
                && link.get("snapshot").and_then(|s| text(s, "state")) != Some("merged");
            if !done {
                task["awaited"] = Value::Bool(true);
            }
            Some((id, task))
        })
        .collect()
}
