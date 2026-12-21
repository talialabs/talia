//! Reading a transcript (`wke`, `zM`) and parsing it (`vke`, `YF`, `ZF`).

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::Path;

use serde_json::Value;

use super::Entry;
use crate::options::Env;

/// A larger file is read from its last compaction (`HM`).
const SKIP_OVER: u64 = 5 * 1024 * 1024;
/// The pieces the SDK reads in (`FM`). Which lines cross a piece's edge
/// decides how they are looked at.
const PIECE: usize = 1024 * 1024;

const SNAPSHOT: &[u8] = b"{\"type\":\"attribution-snapshot\"";
const SYSTEM: &[u8] = b"{\"type\":\"system\"";
const BOUNDARY: &[u8] = b"\"compact_boundary\"";
/// A whole line is looked at for a boundary when the mark starts this early.
const BOUNDARY_WINDOW: usize = 256;

/// The queued commands the CLI says it took in mid-turn, by `delivery:<id>`,
/// `uuid:<source uuid>` or `entry:<entry uuid>`, with how many copies.
pub(super) type Delivered = HashMap<String, usize>;

pub(super) struct Parsed {
    pub entries: Vec<Entry>,
    pub delivered: Delivered,
}

fn skip_disabled(env: &Env) -> bool {
    env.get(OsStr::new("CLAUDE_CODE_DISABLE_PRECOMPACT_SKIP"))
        .is_some_and(|value| {
            matches!(
                value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
}

/// The part of the file that is loaded.
pub(super) fn read_for_load(file: &Path, size: u64, env: &Env) -> Option<Vec<u8>> {
    let bytes = std::fs::read(file).ok()?;
    if size > SKIP_OVER && !skip_disabled(env) {
        return Some(after_last_compaction(&bytes));
    }
    Some(bytes)
}

/// Whether the line is a `compact_boundary`, and if so whether it keeps some
/// of what came before (`$M`).
fn boundary(line: &[u8]) -> Option<bool> {
    let value = talia_json::parse(&String::from_utf8_lossy(line)).ok()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    if text("type") != Some("system") || text("subtype") != Some("compact_boundary") {
        return None;
    }
    let metadata = value.get("compactMetadata");
    let kept = |key: &str| super::view::truthy(metadata.and_then(|m| m.get(key)));
    Some(kept("preservedSegment") || kept("preservedMessages"))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Drops everything before the last compaction that keeps nothing, and all
/// attribution snapshots but the last, which goes to the end.
fn after_last_compaction(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut snapshot: Option<&[u8]> = None;
    let mut start = 0;
    while let Some(length) = bytes[start..].iter().position(|byte| *byte == b'\n') {
        let newline = start + length;
        let line = &bytes[start..=newline];
        let text = &bytes[start..newline];
        // How much of the line came before the piece that ends it.
        let carried = (newline / PIECE * PIECE).saturating_sub(start);
        let carry = &bytes[start..start + carried];
        let is_boundary = if carried > 0 && carry.starts_with(SNAPSHOT) {
            snapshot = Some(line);
            start = newline + 1;
            continue;
        } else if carried >= SNAPSHOT.len() {
            carry.starts_with(SYSTEM).then(|| boundary(text)).flatten()
        } else if line.starts_with(SNAPSHOT) {
            snapshot = Some(line);
            start = newline + 1;
            continue;
        } else {
            let window = line.len().min(BOUNDARY_WINDOW + BOUNDARY.len() - 1);
            contains(&line[..window], BOUNDARY)
                .then(|| boundary(text))
                .flatten()
        };
        if is_boundary == Some(false) {
            out.clear();
            snapshot = None;
        }
        out.extend_from_slice(line);
        start = newline + 1;
    }
    let last = &bytes[start..];
    if last.starts_with(SNAPSHOT) {
        snapshot = Some(last);
    } else {
        out.extend_from_slice(last);
    }
    if let Some(snapshot) = snapshot {
        if out.last().is_some_and(|byte| *byte != b'\n') {
            out.push(b'\n');
        }
        out.extend_from_slice(snapshot);
    }
    out
}

/// Each line of the file as a JSON object. Blank lines, lines that do not
/// parse and other values are left out.
pub(super) fn lines(bytes: &[u8]) -> impl Iterator<Item = Entry> + '_ {
    bytes.split(|byte| *byte == b'\n').filter_map(|line| {
        let start = line.iter().position(|byte| *byte > b' ')?;
        match talia_json::parse(&String::from_utf8_lossy(&line[start..])) {
            Ok(Value::Object(entry)) => Some(entry),
            _ => None,
        }
    })
}

pub(super) fn text<'a>(entry: &'a Entry, key: &str) -> Option<&'a str> {
    entry.get(key).and_then(Value::as_str)
}

/// A string field of a `queued_command` attachment (`cF`), when not empty.
pub(super) fn queued_field<'a>(entry: &'a Entry, key: &str) -> Option<&'a str> {
    if text(entry, "type") != Some("attachment") {
        return None;
    }
    let attachment = entry.get("attachment")?.as_object()?;
    if text(attachment, "type") != Some("queued_command") {
        return None;
    }
    text(attachment, key).filter(|value| !value.is_empty())
}

/// What `YF` collects while the lines go by.
#[derive(Default)]
struct Deliveries {
    counts: Delivered,
    /// The attachment first seen for a source uuid.
    copies: HashMap<String, String>,
    /// Source uuids whose copies differ.
    mixed: HashSet<String>,
    by_delivery: HashMap<String, Vec<String>>,
    seen: HashSet<String>,
}

impl Deliveries {
    fn take(&mut self, entry: &Entry) {
        let kind = text(entry, "type");
        let delivery = text(entry, "deliveryId");
        let command = text(entry, "commandUuid");
        if kind == Some("queue-operation")
            && text(entry, "operation") == Some("remove")
            && text(entry, "reason") == Some("absorbed_mid_turn")
            && (delivery.is_some() || command.is_some())
        {
            let key = match delivery.filter(|id| !id.is_empty()) {
                Some(id) => Some(format!("delivery:{id}")),
                None => command.map(|uuid| format!("uuid:{uuid}")),
            };
            if let Some(key) = key {
                *self.counts.entry(key).or_default() += 1;
            }
            return;
        }
        let Some(uuid) = text(entry, "uuid") else {
            return;
        };
        if let Some(id) = queued_field(entry, "delivery_id") {
            if self.seen.insert(uuid.to_owned()) {
                let key = format!("delivery:{id}");
                self.by_delivery
                    .entry(key)
                    .or_default()
                    .push(uuid.to_owned());
            }
            return;
        }
        let Some(source) = queued_field(entry, "source_uuid") else {
            return;
        };
        let copy = entry
            .get("attachment")
            .map(talia_json::stringify)
            .unwrap_or_default();
        match self.copies.get(source) {
            None => {
                self.copies.insert(source.to_owned(), copy);
            }
            Some(first) if *first != copy => {
                self.mixed.insert(source.to_owned());
            }
            Some(_) => {}
        }
    }

    fn finish(mut self) -> Delivered {
        for source in &self.mixed {
            self.counts.remove(&format!("uuid:{source}"));
        }
        for (key, copies) in &self.by_delivery {
            let delivered = self.counts.get(key).copied().unwrap_or(0);
            for uuid in &copies[copies.len().saturating_sub(delivered)..] {
                self.counts.insert(format!("entry:{uuid}"), 1);
            }
        }
        self.counts
    }
}

/// The entries of a session's chain, and what was delivered.
pub(super) fn parse(bytes: &[u8]) -> Parsed {
    let mut entries = Vec::new();
    let mut deliveries = Deliveries::default();
    for entry in lines(bytes) {
        deliveries.take(&entry);
        if matches!(
            text(&entry, "type"),
            Some("user" | "assistant" | "progress" | "system" | "attachment")
        ) && text(&entry, "uuid").is_some()
        {
            entries.push(entry);
        }
    }
    Parsed {
        entries,
        delivered: deliveries.finish(),
    }
}
