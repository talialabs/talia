//! The conversation a session file holds. The file is a tree: a rollback or a
//! retry leaves its old branch behind. `Hd` picks the newest leaf and walks up
//! from it; `xke` puts back what such a walk loses, `Mke` the queued commands
//! after the leaf.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::Value;

use super::Entry;
use super::load::{queued_field, text};
use super::view::truthy;

/// An entry with the parent a compaction may have given it.
#[derive(Clone, Copy)]
struct Node<'a> {
    entry: &'a Entry,
    /// The value of `parentUuid`; `None` when absent. Compared strictly, as
    /// JavaScript's `===` does.
    parent: Option<&'a Value>,
}

impl<'a> Node<'a> {
    fn uuid(&self) -> &'a str {
        text(self.entry, "uuid").unwrap_or_default()
    }

    /// The parent to look up, when `parentUuid` is truthy.
    fn up(&self) -> Option<&'a str> {
        self.parent
            .and_then(Value::as_str)
            .filter(|parent| !parent.is_empty())
    }
}

/// The nodes by uuid, in the order each was first seen, holding its last line.
type Nodes<'a> = IndexMap<&'a str, Node<'a>>;

pub(super) struct Chain<'a> {
    /// Root first.
    pub entries: Vec<&'a Entry>,
    /// The uuid the walk up started at.
    pub leaf: Option<&'a str>,
    /// The childless entry whose walk found the leaf, when the first search
    /// did.
    pub terminal: Option<&'a str>,
}

fn kind(entry: &Entry) -> Option<&str> {
    text(entry, "type")
}

fn is_message(entry: &Entry) -> bool {
    matches!(kind(entry), Some("user" | "assistant"))
}

/// Whether the entry may end the conversation.
fn may_lead(entry: &Entry) -> bool {
    let briefing = kind(entry) == Some("attachment")
        && entry
            .get("attachment")
            .and_then(|attachment| attachment.get("type"))
            .and_then(Value::as_str)
            == Some("fork_briefing");
    !truthy(entry.get("isSidechain"))
        && !truthy(entry.get("teamName"))
        && kind(entry) != Some("progress")
        && !briefing
}

/// Hooks the messages a compaction kept into the chain after it.
fn reparent(nodes: &mut Nodes<'_>) {
    for at in 0..nodes.len() {
        let entry = nodes[at].entry;
        if kind(entry) != Some("system") || text(entry, "subtype") != Some("compact_boundary") {
            continue;
        }
        let Some(metadata) = entry.get("compactMetadata") else {
            continue;
        };
        let messages = metadata.get("preservedMessages");
        let segment = metadata.get("preservedSegment");
        if truthy(messages) {
            keep_messages(nodes, messages.unwrap_or(&Value::Null));
        } else if truthy(segment) {
            keep_segment(nodes, segment.unwrap_or(&Value::Null));
        }
    }
}

fn keep_messages<'a>(nodes: &mut Nodes<'a>, preserved: &'a Value) {
    let Some(uuids) = preserved.get("uuids").and_then(Value::as_array) else {
        return;
    };
    let known = |uuid: &Value| uuid.as_str().is_some_and(|uuid| nodes.contains_key(uuid));
    let (Some(first), Some(last)) = (uuids.first(), uuids.last()) else {
        return;
    };
    if !uuids.iter().all(known) {
        return;
    }
    let anchor = preserved.get("anchorUuid");
    let mut above = anchor;
    for uuid in uuids {
        if let Some(node) = uuid.as_str().and_then(|uuid| nodes.get_mut(uuid)) {
            node.parent = above;
        }
        above = Some(uuid);
    }
    for (uuid, node) in nodes.iter_mut() {
        if node.parent == anchor && first.as_str() != Some(uuid) {
            node.parent = Some(last);
        }
    }
}

fn keep_segment<'a>(nodes: &mut Nodes<'a>, segment: &'a Value) {
    let head = segment.get("headUuid").and_then(Value::as_str);
    let anchor = segment.get("anchorUuid");
    if let Some(node) = head.and_then(|head| nodes.get_mut(head)) {
        node.parent = anchor;
    }
    let tail = segment.get("tailUuid");
    for (uuid, node) in nodes.iter_mut() {
        if node.parent == anchor && head != Some(*uuid) {
            node.parent = tail;
        }
    }
}

/// From `start` up, `start` first, stopping at a cycle.
fn ancestors<'n, 'a>(
    nodes: &'n Nodes<'a>,
    start: Node<'a>,
) -> impl Iterator<Item = Node<'a>> + use<'n, 'a> {
    let mut seen = HashSet::new();
    std::iter::successors(Some(start), |node| {
        node.up().and_then(|up| nodes.get(up).copied())
    })
    .take_while(move |node| seen.insert(node.uuid()))
}

/// The leaf, and the childless entry the first search started from (`Hd`).
fn find_leaf<'a>(entries: &[&'a Entry], nodes: &Nodes<'a>) -> Option<(Node<'a>, Option<&'a str>)> {
    let position: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| Some((text(entry, "uuid")?, at)))
        .collect();
    let at = |node: &Node<'_>| position.get(node.uuid()).copied();

    let parents: HashSet<&str> = nodes
        .values()
        .filter(|node| may_lead(node.entry))
        .filter_map(Node::up)
        .collect();
    let mut ends: Vec<Node<'a>> = nodes
        .values()
        .filter(|node| may_lead(node.entry) && !parents.contains(node.uuid()))
        .copied()
        .collect();
    ends.sort_by_key(|node| std::cmp::Reverse(at(node)));

    // The entries of walks that reached no message.
    let mut dead = HashSet::new();
    for end in &ends {
        let mut walked = Vec::new();
        for node in ancestors(nodes, *end) {
            if dead.contains(node.uuid()) {
                break;
            }
            if is_message(node.entry) {
                return Some((node, Some(end.uuid())));
            }
            walked.push(node.uuid());
        }
        dead.extend(walked);
    }

    // No entry that may lead reaches a message: take any childless one.
    let parents: HashSet<&str> = nodes.values().filter_map(Node::up).collect();
    let reached: Vec<Node<'a>> = nodes
        .values()
        .filter(|node| !parents.contains(node.uuid()))
        .filter_map(|end| ancestors(nodes, *end).find(|node| is_message(node.entry)))
        .collect();
    let plain = |node: &&Node<'a>| {
        !["isSidechain", "teamName", "isMeta"]
            .iter()
            .any(|key| truthy(node.entry.get(*key)))
    };
    // The first of equals, as the SDK's `reduce` keeps it.
    let newest = |nodes: &mut dyn Iterator<Item = &Node<'a>>| {
        nodes
            .fold(None::<&Node<'a>>, |best, node| match best {
                Some(best) if at(node) <= at(best) => Some(best),
                _ => Some(node),
            })
            .copied()
    };
    newest(&mut reached.iter().filter(plain))
        .or_else(|| newest(&mut reached.iter()))
        .map(|node| (node, None))
}

/// `Hd`: the chain of the newest leaf.
pub(super) fn chain<'a>(entries: &[&'a Entry]) -> Chain<'a> {
    let mut nodes = Nodes::new();
    for entry in entries {
        let node = Node {
            entry,
            parent: entry.get("parentUuid"),
        };
        nodes.insert(node.uuid(), node);
    }
    reparent(&mut nodes);
    let Some((leaf, terminal)) = find_leaf(entries, &nodes) else {
        return Chain {
            entries: Vec::new(),
            leaf: None,
            terminal: None,
        };
    };
    let start = nodes.get(leaf.uuid()).copied().unwrap_or(leaf);
    let mut line: Vec<Node<'a>> = ancestors(&nodes, start).collect();
    line.reverse();
    Chain {
        entries: with_fragments(&nodes, &line),
        leaf: Some(leaf.uuid()),
        terminal,
    }
}

fn blocks(entry: &Entry) -> impl Iterator<Item = &Value> {
    entry
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// `Fd`: a string field of every block of a type.
fn block_fields<'a>(
    entry: &'a Entry,
    kind: &'static str,
    field: &'static str,
) -> impl Iterator<Item = &'a str> {
    blocks(entry)
        .filter(move |block| block.get("type").and_then(Value::as_str) == Some(kind))
        .filter_map(move |block| block.get(field)?.as_str())
}

/// The API message id of an assistant line (`Tg`).
fn message_id(entry: &Entry) -> Option<&str> {
    if kind(entry) != Some("assistant") {
        return None;
    }
    entry.get("message")?.get("id")?.as_str()
}

fn is_tool_result(node: &Node<'_>) -> bool {
    kind(node.entry) == Some("user")
        && truthy(node.parent)
        && blocks(node.entry)
            .any(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
}

fn same_thread(a: &Entry, b: &Entry) -> bool {
    let sidechain = |entry: &Entry| {
        entry
            .get("isSidechain")
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or(Value::Bool(false))
    };
    sidechain(a) == sidechain(b) && a.get("agentId") == b.get("agentId")
}

fn timestamp(entry: &Entry) -> &str {
    text(entry, "timestamp").unwrap_or("")
}

/// `xke`: a walk up one line misses the other blocks of an assistant message
/// and the results of its parallel tool calls.
fn with_fragments<'a>(nodes: &Nodes<'a>, line: &[Node<'a>]) -> Vec<&'a Entry> {
    let plain = || line.iter().map(|node| node.entry).collect();
    let replies: Vec<&Node<'a>> = line
        .iter()
        .filter(|node| kind(node.entry) == Some("assistant"))
        .collect();
    if replies.is_empty() {
        return plain();
    }
    let mut on_line: HashSet<&str> = line.iter().map(Node::uuid).collect();
    let last_of: HashMap<&str, &str> = replies
        .iter()
        .filter_map(|node| Some((message_id(node.entry)?, node.uuid())))
        .collect();

    let mut fragments: HashMap<&str, Vec<Node<'a>>> = HashMap::new();
    // The one message that made a tool call; `None` when two claim it.
    let mut callers: HashMap<&str, Option<Node<'a>>> = HashMap::new();
    let mut results = Vec::new();
    for node in nodes.values() {
        if let Some(id) = message_id(node.entry) {
            fragments.entry(id).or_default().push(*node);
            for call in block_fields(node.entry, "tool_use", "id") {
                let keep = match callers.get(call) {
                    None => true,
                    Some(Some(other)) => message_id(other.entry) == Some(id),
                    Some(None) => false,
                };
                callers.insert(call, keep.then_some(*node));
            }
        } else if is_tool_result(node) {
            results.push(*node);
        }
    }

    // The results under each assistant line.
    let mut under: HashMap<&str, Vec<Node<'a>>> = HashMap::new();
    let mut listed: HashSet<(&str, &str)> = HashSet::new();
    for result in &results {
        let mut list = |key: &'a str| {
            if listed.insert((key, result.uuid())) {
                under.entry(key).or_default().push(*result);
            }
        };
        if let Some(parent) = result.parent.and_then(Value::as_str) {
            list(parent);
        }
        let source = result.entry.get("sourceToolAssistantUUID");
        if source != result.parent
            && let Some(source) = source
                .and_then(Value::as_str)
                .and_then(|uuid| nodes.get(uuid))
            && same_thread(result.entry, source.entry)
        {
            list(source.uuid());
        }
        for call in block_fields(result.entry, "tool_result", "tool_use_id") {
            if let Some(Some(caller)) = callers.get(call)
                && same_thread(result.entry, caller.entry)
            {
                list(caller.uuid());
            }
        }
    }

    let answered: HashSet<&str> = line
        .iter()
        .flat_map(|node| block_fields(node.entry, "tool_result", "tool_use_id"))
        .collect();
    let position = |node: &Node<'a>| nodes.get_index_of(node.uuid());
    let mut handled = HashSet::new();
    let mut extra: HashMap<&str, Vec<Node<'a>>> = HashMap::new();
    for reply in &replies {
        let Some(id) = message_id(reply.entry) else {
            continue;
        };
        if !handled.insert(id) {
            continue;
        }
        let all = fragments.get(id).map_or(&[] as &[_], Vec::as_slice);
        let own: HashSet<&str> = all.iter().map(Node::uuid).collect();
        let mut missing: Vec<Node<'a>> = all
            .iter()
            .filter(|node| !on_line.contains(node.uuid()))
            .copied()
            .collect();
        let mut below = Vec::new();
        let mut elsewhere = Vec::new();
        let mut taken = HashSet::new();
        for fragment in all {
            for result in under.get(fragment.uuid()).into_iter().flatten() {
                if on_line.contains(result.uuid()) || !taken.insert(result.uuid()) {
                    continue;
                }
                let parent = result.parent.and_then(Value::as_str);
                if parent.is_some_and(|parent| own.contains(parent)) {
                    below.push(*result);
                } else {
                    elsewhere.push(*result);
                }
            }
        }
        if !elsewhere.is_empty() {
            let calls_of = |node: &Node<'a>| block_fields(node.entry, "tool_result", "tool_use_id");
            let mut done = answered.clone();
            done.extend(below.iter().flat_map(calls_of));
            elsewhere.sort_by_key(position);
            for result in elsewhere {
                let wanted = calls_of(&result).any(|call| {
                    !done.contains(call)
                        && matches!(
                            callers.get(call),
                            Some(Some(caller)) if own.contains(caller.uuid())
                        )
                });
                if wanted {
                    done.extend(calls_of(&result));
                    below.push(result);
                }
            }
        }
        if missing.is_empty() && below.is_empty() {
            continue;
        }
        let by_time = |a: &Node<'a>, b: &Node<'a>| timestamp(a.entry).cmp(timestamp(b.entry));
        missing.sort_by(by_time);
        below.sort_by(by_time);
        missing.append(&mut below);
        on_line.extend(missing.iter().map(Node::uuid));
        if let Some(after) = last_of.get(id) {
            extra.insert(after, missing);
        }
    }
    if extra.is_empty() {
        return plain();
    }
    let mut whole = Vec::new();
    for node in line {
        whole.push(node.entry);
        if let Some(extra) = extra.get(node.uuid()) {
            whole.extend(extra.iter().map(|node| node.entry));
        }
    }
    whole
}

/// `Mke`: the queued commands that hang off the leaf, which no walk up from it
/// passes.
pub(super) fn queued_after<'a>(entries: &[&'a Entry], chain: &Chain<'a>) -> Vec<&'a Entry> {
    let Some(leaf) = chain.leaf else {
        return Vec::new();
    };
    let uuid = |entry: &'a Entry| text(entry, "uuid").unwrap_or_default();
    let up = |entry: &'a Entry| text(entry, "parentUuid").filter(|parent| !parent.is_empty());
    let mut children: HashMap<&str, Vec<&'a Entry>> = HashMap::new();
    let mut by_uuid: HashMap<&str, &'a Entry> = HashMap::new();
    for entry in entries {
        by_uuid.insert(uuid(entry), entry);
        if let Some(parent) = up(entry)
            && !is_message(entry)
        {
            children.entry(parent).or_default().push(entry);
        }
    }
    let mut seen: HashSet<&str> = chain.entries.iter().map(|entry| uuid(entry)).collect();
    // The ancestors of messages on other branches.
    let mut elsewhere = HashSet::new();
    for entry in entries {
        if is_message(entry)
            && !truthy(entry.get("isSidechain"))
            && !truthy(entry.get("teamName"))
            && !seen.contains(uuid(entry))
        {
            let mut above = up(entry).and_then(|up| by_uuid.get(up));
            while let Some(entry) = above
                && !seen.contains(uuid(entry))
                && elsewhere.insert(uuid(entry))
            {
                above = up(entry).and_then(|up| by_uuid.get(up));
            }
        }
    }
    let mut queued = Vec::new();
    let mut stack: Vec<(&str, Option<&'a Entry>)> = vec![(leaf, None)];
    while let Some((id, entry)) = stack.pop() {
        if let Some(entry) = entry {
            if !seen.insert(id) {
                continue;
            }
            let is_queued = kind(entry) == Some("attachment")
                && entry
                    .get("attachment")
                    .and_then(|attachment| attachment.get("type"))
                    .and_then(Value::as_str)
                    == Some("queued_command");
            if is_queued && !elsewhere.contains(id) {
                queued.push(entry);
            }
        }
        let mut below = children.get(id).cloned().unwrap_or_default();
        below.sort_by(|a, b| timestamp(a).cmp(timestamp(b)));
        for child in below.into_iter().rev() {
            if !seen.contains(uuid(child)) {
                stack.push((uuid(child), Some(child)));
            }
        }
    }
    queued
}

/// The source uuid of a queued command (`Ld`).
pub(super) fn source_uuid(entry: &Entry) -> Option<&str> {
    queued_field(entry, "source_uuid")
}
