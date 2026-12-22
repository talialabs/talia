//! A row of the two listings (`toPullRequestRows`, `toListItem`).

use serde_json::{Map, Value, json};

pub(crate) use super::summary::review_decision;
use super::summary::{actor, checks_state, trimmed, upper};

/// One pull request as a listing names it.
#[derive(Clone, Debug)]
pub(crate) struct ListRow {
    /// `owner/name`, which a search names per row.
    pub repository: Option<String>,
    pub number: u64,
    pub node_id: Option<String>,
    pub updated_at: String,
    pub is_draft: bool,
    pub review_decision: Option<&'static str>,
    pub checks_state: Option<&'static str>,
    /// The logins asked to review it.
    pub requested: Vec<String>,
    pub team_requested: bool,
    pub stack: Option<Value>,
    /// What goes into the entry as it is.
    pub fields: Map<String, Value>,
}

impl ListRow {
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        let labels = self.fields.get("labels").and_then(Value::as_array);
        labels
            .into_iter()
            .flatten()
            .filter_map(|label| label["name"].as_str())
    }

    pub fn author_login(&self) -> Option<&str> {
        self.fields.get("author")?["login"].as_str()
    }
}

/// One answer of a listing.
pub(crate) struct Slice {
    pub rows: Vec<ListRow>,
    /// Rows GitHub sent, also those that could not be read.
    pub raw: usize,
    /// Where the next page starts, when there is one.
    pub end: Option<String>,
}

pub(crate) fn slice(connection: &Value, host: &str) -> Slice {
    let nodes = connection["nodes"].as_array();
    let end = (connection["pageInfo"]["hasNextPage"] == true)
        .then(|| trimmed(connection["pageInfo"].get("endCursor")))
        .flatten();
    Slice {
        rows: nodes
            .into_iter()
            .flatten()
            .filter_map(|node| row(node, host))
            .collect(),
        raw: nodes.map_or(0, Vec::len),
        end: end.map(str::to_owned),
    }
}

pub(crate) fn stack(node: &Value) -> Option<Value> {
    let (stack, entry) = (node.get("stack")?, node.get("stackEntry")?);
    Some(json!({
        "number": stack.get("number")?,
        "size": stack.get("size")?,
        "base": stack.get("baseRefName")?,
        "position": entry.get("position")?,
    }))
}

/// `None` for a node that lacks what every pull request has.
fn row(node: &Value, host: &str) -> Option<ListRow> {
    let number = node.get("number")?.as_u64()?;
    let updated_at = node.get("updatedAt")?.as_str()?;
    let state = upper(node.get("state"));
    let state = if trimmed(node.get("mergedAt")).is_some() || state == "MERGED" {
        "merged"
    } else if state == "CLOSED" {
        "closed"
    } else {
        "open"
    };
    let mergeability = match upper(node.get("mergeable")).as_str() {
        "MERGEABLE" => "mergeable",
        "CONFLICTING" => "conflicting",
        _ => "unknown",
    };
    let is_draft = node["isDraft"].as_bool().unwrap_or(false);
    let labels: Vec<Value> = node["labels"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|label| {
            Some(json!({
                "name": trimmed(label.get("name"))?,
                "color": trimmed(label.get("color")),
                "description": trimmed(label.get("description")),
            }))
        })
        .collect();
    let mut requested = Vec::new();
    let mut team_requested = false;
    for request in node["reviewRequests"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let reviewer = &request["requestedReviewer"];
        match trimmed(reviewer.get("login")) {
            Some(login) => requested.push(login.to_owned()),
            None => team_requested |= trimmed(reviewer.get("slug")).is_some(),
        }
    }
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| fields.insert(key.to_owned(), value);
    put("title", node.get("title")?.clone());
    put("url", node.get("url")?.clone());
    put("author", actor(node.get("author"), host));
    put("headBranch", node.get("headRefName")?.clone());
    put("baseBranch", node.get("baseRefName")?.clone());
    put("state", json!(state));
    put("isDraft", json!(is_draft));
    put("mergeability", json!(mergeability));
    put("additions", json!(node["additions"].as_u64().unwrap_or(0)));
    put("deletions", json!(node["deletions"].as_u64().unwrap_or(0)));
    put("createdAt", node.get("createdAt")?.clone());
    put("labels", Value::Array(labels));
    Some(ListRow {
        repository: trimmed(node["repository"].get("nameWithOwner")).map(str::to_owned),
        number,
        node_id: node["id"].as_str().map(str::to_owned),
        updated_at: updated_at.to_owned(),
        is_draft,
        review_decision: review_decision(node),
        checks_state: checks_state(node),
        requested,
        team_requested,
        stack: stack(node),
        fields,
    })
}
