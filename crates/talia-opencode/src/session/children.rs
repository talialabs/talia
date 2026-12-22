//! The permission rules of subagents' sessions. OpenCode copies some of the
//! parent's rules into a child when it makes it and never again, so talia
//! writes them: when the child appears, when a `task` call names it, and before
//! each prompt (`applyPermissionRules`, `adapter.ts`).

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::Shared;
use crate::client::{Client, ClientError};
use crate::permissions;

/// A session below one of the threads'.
#[derive(Debug, Clone)]
pub(crate) struct Child {
    /// The thread's session it belongs to.
    pub root: String,
    /// The parent's rules talia last wrote into it.
    pub inherited: Vec<Value>,
}

/// Writes the parent's rules into the session OpenCode described as `child`,
/// unless it has them. `previous` are rules of the parent it may hold without
/// the marker.
async fn write(
    client: &Client,
    parent: &[Value],
    child: &Value,
    previous: &[Value],
) -> Result<(), ClientError> {
    let Some(id) = child["id"].as_str() else {
        return Ok(());
    };
    let current = child["permission"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let rules = permissions::child_rules(parent, current, previous);
    if !permissions::written(current, &rules) {
        let body = json!({"permission": rules});
        client.patch(&format!("/session/{id}"), &body).await?;
    }
    Ok(())
}

/// Writes them into every session below `root`, and says which those are. An
/// unmarked session talia has not seen can hold only the policy's denies of its
/// parent.
async fn write_below(
    client: &Client,
    root: &str,
    parent: &[Value],
    known: &HashMap<String, Child>,
) -> Result<Vec<String>, ClientError> {
    let mut found = Vec::new();
    let mut visited = HashSet::from([root.to_owned()]);
    let mut waiting = vec![root.to_owned()];
    while let Some(session) = waiting.pop() {
        let path = format!("/session/{session}/children");
        let children = match client.get(&path).await {
            Ok(children) => children,
            Err(error) if error.status == Some(404) => continue,
            Err(error) => return Err(error),
        };
        for child in children.as_array().into_iter().flatten() {
            let Some(id) = child["id"].as_str() else {
                continue;
            };
            if !visited.insert(id.to_owned()) {
                continue;
            }
            let previous = known
                .get(id)
                .map_or_else(permissions::policy_denies, |it| it.inherited.clone());
            write(client, parent, child, &previous).await?;
            found.push(id.to_owned());
            waiting.push(id.to_owned());
        }
    }
    Ok(found)
}

impl Shared {
    /// The thread's session that `native` is, or is below.
    fn root_of(&self, native: &str) -> Option<String> {
        let state = self.lock();
        if state.threads.contains_key(native) {
            return Some(native.to_owned());
        }
        state.children.get(native).map(|child| child.root.clone())
    }

    /// The rules of a thread's session, as last written.
    fn rules_of(&self, root: &str) -> Option<Vec<Value>> {
        let state = self.lock();
        state
            .threads
            .get(root)
            .map(|thread| thread.permission.clone())
    }

    fn keep_child(&self, id: &str, root: String, inherited: Vec<Value>) {
        let child = Child { root, inherited };
        self.lock().children.insert(id.to_owned(), child);
    }

    /// Before a prompt: a subagent goes on with what it was given.
    pub(super) async fn rule_children(&self, root: &str) -> Result<(), ClientError> {
        let Some(parent) = self.rules_of(root) else {
            return Ok(());
        };
        let known = self.lock().children.clone();
        for id in write_below(&self.client, root, &parent, &known).await? {
            self.keep_child(&id, root.to_owned(), parent.clone());
        }
        Ok(())
    }

    /// `session.created`
    pub(super) async fn child_created(&self, info: &Value) {
        let (Some(id), Some(parent)) = (info["id"].as_str(), info["parentID"].as_str()) else {
            return;
        };
        if self.lock().threads.contains_key(id) {
            return;
        }
        let Some(root) = self.root_of(parent) else {
            return;
        };
        let Some(rules) = self.rules_of(&root) else {
            return;
        };
        match write(&self.client, &rules, info, &[]).await {
            Ok(()) => self.keep_child(id, root, rules),
            Err(error) => warn(&error),
        }
    }

    /// A part of a `task` call names its subagent's session.
    pub(super) async fn child_named(&self, part: &Value) {
        let state = &part["state"];
        let metadata = &state["metadata"];
        let child = metadata["sessionId"]
            .as_str()
            .or_else(|| metadata["sessionID"].as_str())
            .filter(|it| !it.is_empty());
        let (Some(child), Some(call)) = (child, part["id"].as_str()) else {
            return;
        };
        if self.lock().named.contains(call) {
            return;
        }
        let Some(root) = part["sessionID"].as_str().and_then(|it| self.root_of(it)) else {
            return;
        };
        let Some(rules) = self.rules_of(&root) else {
            return;
        };
        let known = self
            .lock()
            .children
            .get(child)
            .map(|it| it.inherited.clone());
        let previous = known.unwrap_or_else(|| {
            // A call with `task_id` goes on with a subagent of before.
            if state["input"]["task_id"] == child {
                permissions::policy_denies()
            } else {
                Vec::new()
            }
        });
        let written = match self.client.get(&format!("/session/{child}")).await {
            Ok(session) => write(&self.client, &rules, &session, &previous).await,
            Err(error) => Err(error),
        };
        match written {
            Ok(()) => {
                self.lock().named.insert(call.to_owned());
                self.keep_child(child, root, rules);
            }
            Err(error) => warn(&error),
        }
    }
}

fn warn(error: &ClientError) {
    tracing::warn!(
        status = error.status,
        "could not give an OpenCode subagent its rules"
    );
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;
    use crate::client::Http;

    fn rule(permission: &str, action: &str) -> Value {
        json!({"permission": permission, "pattern": "*", "action": action})
    }

    /// Answers each request of one connection after another: the children of a
    /// session, and `true` to a change, which is kept.
    async fn server(tree: Value) -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let changes = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&changes);
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let (tree, kept) = (tree.clone(), Arc::clone(&kept));
                tokio::spawn(async move {
                    let mut read = Vec::new();
                    let mut buffer = [0; 4096];
                    loop {
                        let Some(head) = read.windows(4).position(|at| at == b"\r\n\r\n") else {
                            match socket.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(count) => read.extend_from_slice(&buffer[..count]),
                            }
                            continue;
                        };
                        let text = String::from_utf8_lossy(&read[..head]).into_owned();
                        let length = text
                            .lines()
                            .filter_map(|line| line.split_once(": "))
                            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .map_or(0, |(_, value)| value.parse::<usize>().unwrap());
                        let end = head + 4 + length;
                        while read.len() < end {
                            let count = socket.read(&mut buffer).await.unwrap();
                            read.extend_from_slice(&buffer[..count]);
                        }
                        let mut words = text.split_whitespace();
                        let method = words.next().unwrap();
                        let path = words.next().unwrap().split('?').next().unwrap();
                        let answer = if method == "PATCH" {
                            let body = serde_json::from_slice(&read[head + 4..end]).unwrap();
                            kept.lock().unwrap().push((path.to_owned(), body));
                            json!(true)
                        } else {
                            tree.get(path).cloned().unwrap_or_else(|| json!([]))
                        };
                        read.drain(..end);
                        let answer = answer.to_string();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}",
                            answer.len()
                        );
                        if socket.write_all(response.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (base, changes)
    }

    #[tokio::test]
    async fn every_session_below_a_thread_is_given_its_rules() {
        let full = vec![rule("*", "allow")];
        let asking = vec![rule("*", "deny"), rule("*", "ask")];
        let mut marked = permissions::child_rules(&full, &[], &[]);
        marked.push(rule("task", "deny"));
        let tree = json!({
            // Given full access before, and another as OpenCode makes it.
            "/session/root/children": [
                {"id": "old", "permission": marked},
                {"id": "new", "permission": [rule("*", "deny"), rule("task", "deny")]},
            ],
            "/session/old/children": [{"id": "below", "permission": []}],
        });
        let (base, changes) = server(tree).await;
        let client = Client::new(Http::default(), &base, "", "/work");

        let found = write_below(&client, "root", &asking, &HashMap::new())
            .await
            .unwrap();

        assert_eq!(found, ["old", "new", "below"]);
        let changes = changes.lock().unwrap();
        let of = |session: &str| {
            let path = format!("/session/{session}");
            let change = changes.iter().find(|(at, _)| *at == path).unwrap();
            change.1["permission"].clone()
        };
        let expected = |own: &[Value]| {
            let mut rules = permissions::child_rules(&asking, &[], &[]);
            rules.extend_from_slice(own);
            Value::Array(rules)
        };
        assert_eq!(of("old"), expected(&[rule("task", "deny")]));
        // The `* deny` it was made with is its parent's, and goes.
        assert_eq!(of("new"), expected(&[rule("task", "deny")]));
        assert_eq!(of("below"), expected(&[]));
    }
}
