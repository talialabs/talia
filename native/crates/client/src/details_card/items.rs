//! What the details card shows and in what order (`threadDetailsItems.ts`), kept as the web app
//! keeps it: `threadDetailsItems` holds only what differs from the default, `threadDetailsOrder`
//! is empty while the order is the default one.

use serde_json::{Map, Value};

/// The keys of the two settings.
pub const SHOWN: &str = "threadDetailsItems";
pub const ORDER: &str = "threadDetailsOrder";

/// Each part that can be hidden: its id, what the menu calls it, and whether it starts shown.
/// Ids are stored, so none is ever renamed.
pub const ITEMS: [(&str, &str, bool); 16] = [
    ("environment", "Environment", true),
    ("workspace", "Local checkout or worktree", true),
    ("openIn", "Open in editor", true),
    ("scripts", "Project scripts", true),
    ("branch", "Branch and pull request", true),
    ("gitActions", "Git actions", false),
    ("repositories", "Repositories", true),
    ("changes", "Changes", true),
    ("servers", "Servers", true),
    ("automations", "Automations", true),
    ("lineage", "Lineage", true),
    ("sideChats", "Side chats", true),
    ("tasks", "Agent tasks", false),
    ("usage", "Usage limits", true),
    ("context", "Context window", true),
    ("machineLoad", "Machine load", false),
];

/// Items split out of an older one start as that one was set, until changed themselves.
const SPLIT_FROM: [(&str, &str); 2] =
    [("repositories", "gitActions"), ("workspace", "environment")];

/// The card's movable blocks in their first order: each its id and what its grip calls it.
pub const BLOCKS: [(&str, &str); 14] = [
    ("environment", "Environment"),
    ("workspace", "Local checkout or worktree"),
    ("openIn", "Open in editor"),
    ("branch", "Branch and pull request"),
    ("git", "Git actions"),
    ("repositories", "Repositories"),
    ("scripts", "Project scripts"),
    ("usage", "Usage limits"),
    ("context", "Context window"),
    ("machineLoad", "Machine load"),
    ("servers", "Servers"),
    ("automations", "Automations"),
    ("relationships", "Lineage and side chats"),
    ("tasks", "Agent tasks"),
];

fn default_of(saved: &Value, id: &str) -> bool {
    if let Some((_, from)) = SPLIT_FROM.iter().find(|(split, _)| *split == id) {
        return saved[*from].as_bool().unwrap_or(true);
    }
    ITEMS.iter().any(|(item, _, shown)| *item == id && *shown)
}

/// Whether `saved`, the value of [`SHOWN`], has the item on the card.
#[must_use]
pub fn visible(saved: &Value, id: &str) -> bool {
    saved[id].as_bool().unwrap_or_else(|| default_of(saved, id))
}

/// `saved` with the item shown or not (`setThreadDetailsItem`).
#[must_use]
pub fn set(saved: &Value, id: &str, shown: bool) -> Value {
    let mut rest = saved.as_object().cloned().unwrap_or_else(Map::new);
    rest.remove(id);
    let split = SPLIT_FROM.iter().find(|(_, from)| *from == id);
    // Changing the older item would otherwise change the split one's default with it.
    let held = split.and_then(|(split, _)| {
        let held = saved[id].as_bool().unwrap_or(true);
        rest.get(*split)
            .is_none()
            .then(|| ((*split).to_owned(), held))
    });
    if shown != default_of(saved, id) {
        rest.insert(id.to_owned(), shown.into());
    }
    if let Some((split, held)) = held {
        rest.insert(split, held.into());
    }
    Value::Object(rest)
}

/// Every item is as it starts, whatever is stored.
#[must_use]
pub fn is_default(saved: &Value) -> bool {
    ITEMS
        .iter()
        .all(|(id, _, shown)| visible(saved, id) == *shown)
}

/// The order of the blocks: the saved one, and a block it never mentions beside its usual
/// neighbour (`resolveThreadDetailsOrder`).
#[must_use]
pub fn order(saved: &Value) -> Vec<&'static str> {
    let mut order: Vec<&'static str> = Vec::new();
    let named = saved.as_array().into_iter().flatten();
    for id in named.filter_map(Value::as_str) {
        let block = BLOCKS.iter().find(|(block, _)| *block == id);
        if let Some((block, _)) = block
            && !order.contains(block)
        {
            order.push(block);
        }
    }
    for (index, (id, _)) in BLOCKS.iter().enumerate() {
        if order.contains(id) {
            continue;
        }
        let previous = index.checked_sub(1).map(|at| BLOCKS[at].0);
        let at = previous.map_or(0, |previous| {
            let found = order.iter().position(|one| *one == previous);
            found.map_or(0, |found| found + 1)
        });
        order.insert(at, id);
    }
    order
}

/// Whether this is the first order.
#[must_use]
pub fn is_first_order(order: &[&str]) -> bool {
    order.len() == BLOCKS.len() && order.iter().zip(BLOCKS).all(|(one, (id, _))| *one == id)
}

/// The value of [`ORDER`] once `id` has been moved to where `target` is.
#[must_use]
pub fn moved(order: &[&'static str], id: &str, target: &str) -> Value {
    let mut next = order.to_vec();
    let at = |wanted: &str| order.iter().position(|one| *one == wanted);
    if let (Some(from), Some(to)) = (at(id), at(target)) {
        let block = next.remove(from);
        next.insert(to, block);
    }
    if is_first_order(&next) {
        Value::Array(Vec::new())
    } else {
        next.into()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_is_shown_and_where_is_as_upstream_has_it() {
        let expected: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/items.json"))
                .expect("recorded");
        let ids = || ITEMS.iter().map(|(id, _, _)| *id);
        for case in expected["visibility"].as_array().expect("cases") {
            let saved = &case["saved"];
            let shown: Map<String, Value> = ids()
                .map(|id| (id.to_owned(), visible(saved, id).into()))
                .collect();
            assert_eq!(Value::Object(shown), case["shown"], "{saved}");
            assert_eq!(is_default(saved), case["isDefault"] == true, "{saved}");
            for change in case["changes"].as_array().expect("changes") {
                let id = change["id"].as_str().expect("an id");
                let on = change["on"] == true;
                assert_eq!(set(saved, id, on), change["saved"], "{saved} {id} {on}");
            }
        }
        for case in expected["orders"].as_array().expect("cases") {
            let order = order(&case["saved"]);
            assert_eq!(json!(order), case["order"], "{}", case["saved"]);
        }
        for case in expected["moves"].as_array().expect("cases") {
            let before = order(&case["saved"]);
            let id = case["id"].as_str().expect("an id");
            let target = case["target"].as_str().expect("a target");
            assert_eq!(moved(&before, id, target), case["moved"], "{id} {target}");
        }
        let labels: Vec<Value> = ITEMS
            .iter()
            .map(|(id, label, shown)| json!([id, label, shown]))
            .collect();
        assert_eq!(Value::from(labels), expected["items"]);
        let blocks: Vec<Value> = BLOCKS
            .iter()
            .map(|(id, label)| json!([id, label]))
            .collect();
        assert_eq!(Value::from(blocks), expected["blocks"]);
    }
}
