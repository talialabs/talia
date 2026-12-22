//! The folder a session ran in, from the first of its records that names one
//! (`AgentSessionScanner.readCwd`).

use std::cell::RefCell;
use std::fmt;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;
use talia_contracts_rpc::AgentSessionSource;
use talia_prims::js;

const READ_BYTES: usize = 8 * 1024;
/// How far into a session its folder is looked for.
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_RECORDS: usize = 1_000;

/// What reading the sessions of one agent may still cost.
pub(super) struct Budget {
    pub bytes: u64,
    pub operations: usize,
    pub records: usize,
    pub truncated: bool,
}

fn not_blank(text: &str) -> Option<String> {
    (!js::trim(text).is_empty()).then(|| text.to_owned())
}

/// What a record says about the folder.
#[derive(Default)]
struct Record {
    /// Read even when the record's end is not there yet.
    cwd: Option<String>,
    kind: Option<String>,
    payload: Option<Value>,
}

struct Fields<'a>(&'a RefCell<Record>);

impl<'de> Visitor<'de> for Fields<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a record")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "cwd" => {
                    let value: Value = map.next_value()?;
                    let mut record = self.0.borrow_mut();
                    if record.cwd.is_none() {
                        record.cwd = value.as_str().and_then(not_blank);
                    }
                }
                "type" => {
                    let value: Value = map.next_value()?;
                    self.0.borrow_mut().kind = value.as_str().map(str::to_owned);
                }
                "payload" => {
                    let payload = map.next_value_seed(Payload)?;
                    self.0.borrow_mut().payload = Some(payload);
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

/// The `cwd` and `source` of a payload, which can hold a whole prompt.
struct Payload;

impl<'de> serde::de::DeserializeSeed<'de> for Payload {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Payload {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a payload")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut kept = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if matches!(key.as_str(), "cwd" | "source") {
                kept.insert(key, map.next_value()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(Value::Object(kept))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_str<E>(self, _: &str) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

/// What the start of a record says.
enum Said {
    /// Nothing yet, or nothing at all.
    Nothing,
    Folder(String),
    /// A subagent's session, which is part of another.
    Skip,
}

fn read(source: AgentSessionSource, bytes: &[u8]) -> Said {
    let record = RefCell::default();
    let mut json = serde_json::Deserializer::from_slice(bytes);
    let whole = (&mut json).deserialize_map(Fields(&record)).is_ok() && json.end().is_ok();
    let record = record.into_inner();
    if source == AgentSessionSource::Pi {
        // Pi's header is small, and trusted only once all of it is there.
        return match record.cwd {
            Some(cwd) if whole && record.kind.as_deref() == Some("session") => Said::Folder(cwd),
            _ => Said::Nothing,
        };
    }
    // Claude writes the folder ahead of the message, which can hold an image.
    if let Some(cwd) = record.cwd {
        return Said::Folder(cwd);
    }
    let Some(payload) = record.payload.filter(|_| whole) else {
        return Said::Nothing;
    };
    let subagent = ["subagent", "subAgent"]
        .iter()
        .any(|key| payload["source"].get(key).is_some());
    if source == AgentSessionSource::Codex
        && record.kind.as_deref() == Some("session_meta")
        && subagent
    {
        return Said::Skip;
    }
    payload["cwd"]
        .as_str()
        .and_then(not_blank)
        .map_or(Said::Nothing, Said::Folder)
}

/// The folder of the session in `path`, `size` bytes long.
pub(super) fn of(
    source: AgentSessionSource,
    path: &Path,
    size: u64,
    budget: &mut Budget,
) -> Option<String> {
    if size == 0 {
        return None;
    }
    if budget.bytes == 0 || budget.operations < 2 || budget.records == 0 {
        budget.truncated = true;
        return None;
    }
    budget.operations -= 1;
    let file = File::open(path).ok()?;
    let compressed = path.to_string_lossy().ends_with(".jsonl.zst");
    let mut file: Box<dyn Read> = match compressed {
        true => Box::new(zstd::Decoder::new(BufReader::new(file)).ok()?),
        false => Box::new(file),
    };
    let size = if compressed { u64::MAX } else { size };
    let mut chunk = vec![0; READ_BYTES];
    // The record being read, and how much of it was there at the last look.
    let (mut record, mut looked): (Vec<u8>, usize) = (Vec::new(), 0);
    let (mut bytes, mut records) = (0_u64, 0);
    let end = size.min(MAX_BYTES);
    while bytes < end {
        if budget.bytes == 0 || budget.operations == 0 {
            budget.truncated = true;
            return None;
        }
        let wanted = (READ_BYTES as u64).min(end - bytes).min(budget.bytes);
        budget.operations -= 1;
        budget.bytes -= wanted;
        let wanted = usize::try_from(wanted).unwrap_or(READ_BYTES);
        let count = file.read(&mut chunk[..wanted]).ok()?;
        if count == 0 {
            return last(source, &record, records, budget);
        }
        bytes += count as u64;
        let mut rest = &chunk[..count];
        while let Some(newline) = rest.iter().position(|byte| *byte == b'\n') {
            record.extend_from_slice(&rest[..newline]);
            rest = &rest[newline + 1..];
            if !reserve(&mut records, budget) {
                return None;
            }
            match read(source, &record) {
                Said::Folder(cwd) => return Some(cwd),
                Said::Skip => return None,
                Said::Nothing => {}
            }
            record.clear();
            looked = 0;
        }
        record.extend_from_slice(rest);
        // The start of a long record is looked at again each time it doubles.
        if source != AgentSessionSource::Pi && record.len() > looked * 2 {
            looked = record.len();
            if let Said::Folder(cwd) = read(source, &record) {
                return reserve(&mut records, budget).then_some(cwd);
            }
        }
    }
    if bytes < size {
        budget.truncated = true;
        return None;
    }
    last(source, &record, records, budget)
}

/// The last record, which ends with the file.
fn last(
    source: AgentSessionSource,
    record: &[u8],
    mut records: usize,
    budget: &mut Budget,
) -> Option<String> {
    if record.is_empty() || !reserve(&mut records, budget) {
        return None;
    }
    match read(source, record) {
        Said::Folder(cwd) => Some(cwd),
        Said::Skip | Said::Nothing => None,
    }
}

/// Counts one record; false when no more may be read.
fn reserve(records: &mut usize, budget: &mut Budget) -> bool {
    if *records == MAX_RECORDS || budget.records == 0 {
        budget.truncated = true;
        return false;
    }
    *records += 1;
    budget.records -= 1;
    true
}
