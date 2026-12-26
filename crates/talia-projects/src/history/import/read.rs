//! Reading a whole session file (`readTranscript`). Another program may be
//! writing it: it is opened for reading only, and what was read counts only if
//! the file is still the one it was. Everything here blocks.

use std::collections::VecDeque;
use std::fs::{File, Metadata};
use std::io::{BufReader, Read};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use talia_contracts_rpc::AgentSessionSource as Source;
use talia_prims::js;

use super::Why;
use super::parse::{self, ClaudeFields, Role};
use super::record::Record;

pub(super) const MAX_TRANSCRIPT_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// A line longer than this never ends.
const MAX_LINE_BYTES: u64 = 128 * 1024 * 1024;

/// How much of one session is taken.
#[derive(Clone, Copy, Debug)]
pub(super) struct Most {
    pub messages: usize,
    /// Of what is kept of it, in memory.
    bytes: u64,
    records: usize,
}

impl Most {
    /// The latest messages, as upstream takes them.
    pub(super) const LATEST: Self = Self {
        messages: 200,
        bytes: 32 * 1024 * 1024,
        records: 100_000,
    };
    /// All of it, short of what no conversation comes to.
    pub(super) const ALL: Self = Self {
        messages: usize::MAX,
        bytes: 512 * 1024 * 1024,
        records: 2_000_000,
    };
}

/// Which file this is, as upstream records it (`transcriptIdentity`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    pub path: String,
    pub size: u64,
    pub modified: Option<i64>,
    pub device: u64,
    pub inode: String,
    pub born: Option<i64>,
}

fn millis(time: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let since = time.ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

impl Identity {
    pub(super) fn of(path: &str, metadata: &Metadata) -> Self {
        Self {
            path: path.to_owned(),
            size: metadata.len(),
            modified: millis(metadata.modified()),
            device: metadata.dev(),
            inode: metadata.ino().to_string(),
            born: millis(metadata.created()),
        }
    }
}

pub(super) fn compressed(path: &str) -> bool {
    path.ends_with(".jsonl.zst")
}

pub(super) struct Snapshot {
    pub records: Vec<Record>,
    pub dropped: usize,
    pub cwd: Option<String>,
    pub claude: ClaudeFields,
    pub history: u64,
}

/// What a Claude session's thread shows is its first prompt and its latest
/// messages, so a long one keeps only those.
struct Window {
    most: usize,
    recent: VecDeque<(usize, Record, u64)>,
    first_user: Option<(usize, Option<Record>)>,
    pushed: usize,
    dropped: usize,
}

impl Window {
    /// Takes a record; returns the bytes it let go of.
    fn push(&mut self, record: Record, bytes: u64) -> u64 {
        self.pushed += 1;
        if self.first_user.is_none() && parse::claude_role(&record) == Some(Role::User) {
            self.first_user = Some((self.pushed, None));
        }
        self.recent.push_back((self.pushed, record, bytes));
        if self.recent.len() <= self.most {
            return 0;
        }
        let Some((number, record, bytes)) = self.recent.pop_front() else {
            return 0;
        };
        if let Some((first, held)) = &mut self.first_user
            && *first == number
        {
            *held = Some(record);
            return 0;
        }
        self.dropped += 1;
        bytes
    }

    fn records(self) -> Vec<Record> {
        let first = self.first_user.and_then(|(_, held)| held);
        first
            .into_iter()
            .chain(self.recent.into_iter().map(|(_, record, _)| record))
            .collect()
    }
}

struct Reading {
    source: Source,
    most: Most,
    records: Vec<Record>,
    window: Window,
    cwd: Option<String>,
    claude: ClaudeFields,
    history: u64,
}

fn not_blank(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !js::trim(text).is_empty())
        .map(str::to_owned)
}

/// Whether a record is part of what the thread shows or links it together.
pub(super) fn retained(source: Source, record: &Record) -> bool {
    match source {
        // Any Pi line can be a link of the branch in use.
        Source::Pi => true,
        Source::ClaudeAgent => {
            !parse::hidden(record)
                && parse::claude_role(record).is_some()
                && !parse::claude_visible(record).text.is_empty()
        }
        Source::Codex => {
            let payload = record.payload.as_ref();
            let kind = payload.and_then(|at| at.kind.as_deref());
            let role = payload.and_then(|at| at.role.as_deref());
            match record.kind.as_deref() {
                Some("session_meta" | "turn_context") => true,
                Some("event_msg") if kind == Some("user_message") => true,
                Some("response_item")
                    if kind == Some("message") && matches!(role, Some("user" | "assistant")) =>
                {
                    true
                }
                _ => cwd_of(record).is_some(),
            }
        }
    }
}

fn cwd_of(record: &Record) -> Option<String> {
    let filled = |text: &Option<String>| {
        text.as_ref()
            .filter(|text| !js::trim(text).is_empty())
            .cloned()
    };
    filled(&record.cwd).or_else(|| record.payload.as_ref().and_then(|at| filled(&at.cwd)))
}

impl Reading {
    /// One line. False when the session is too large to take.
    fn line(&mut self, line: &[u8]) -> bool {
        let value = serde_json::from_slice::<Value>(line).ok();
        let Some(value) = value else {
            return true;
        };
        if self.source == Source::Pi && self.cwd.is_none() && value["type"] == "session" {
            self.cwd = not_blank(&value["cwd"]);
        }
        let record = match self.source {
            // Pi takes messages the schema does not, which still link the tree.
            Source::Pi => match Record::decode(value.clone()) {
                Some(record) => Some(record),
                None => {
                    self.records.extend(Record::links(value));
                    None
                }
            },
            Source::ClaudeAgent | Source::Codex => Record::decode(value),
        };
        if let Some(mut record) = record {
            let weight = record.weight();
            if self.history + weight > self.most.bytes {
                return false;
            }
            if self.source != Source::Pi && self.cwd.is_none() {
                self.cwd = cwd_of(&record);
            }
            if self.source == Source::ClaudeAgent {
                self.claude.fold(&record);
            }
            if retained(self.source, &record) {
                if self.source == Source::ClaudeAgent {
                    self.history += weight;
                    self.history -= self.window.push(record, weight);
                } else if self.source == Source::Pi
                    && record.kind.as_deref() == Some("message")
                    && !matches!(
                        record.message.as_ref().and_then(|m| m.role.as_deref()),
                        Some("user" | "assistant")
                    )
                {
                    // Tool output can be far larger than the conversation.
                    record.message = None;
                    self.records.push(record);
                } else {
                    self.history += weight;
                    self.records.push(record);
                }
            }
        }
        self.records.len() <= self.most.records
    }
}

/// The records of `path`, or why it cannot be taken. `expected` is what the
/// file was when it was listed. `prefix` reads only so many bytes, on top of
/// `history` bytes already held. `decompression` is what may still be unpacked.
pub(super) fn read(
    path: &str,
    expected: &Identity,
    source: Source,
    most: Most,
    decompression: &mut u64,
    prefix: Option<(u64, u64)>,
) -> Result<Snapshot, Why> {
    let gone = |_| Why::Unreadable;
    let packed = compressed(path);
    let to_end = packed && prefix.is_none();
    let wanted = match prefix {
        Some((end, _)) => end,
        None if packed => MAX_TRANSCRIPT_BYTES.min(*decompression),
        None => expected.size,
    };
    if !packed && wanted > expected.size {
        return Err(Why::Changed);
    }
    if wanted > MAX_TRANSCRIPT_BYTES {
        return Err(Why::TooLarge);
    }
    let file = File::open(Path::new(path)).map_err(gone)?;
    let same = |file: &File| -> Result<(), Why> {
        let now = Identity::of(path, &file.metadata().map_err(gone)?);
        (now == *expected).then_some(()).ok_or(Why::Changed)
    };
    same(&file)?;
    let mut source_bytes: Box<dyn Read + '_> = match packed {
        true => Box::new(zstd::Decoder::new(BufReader::new(&file)).map_err(gone)?),
        false => Box::new(&file),
    };
    let mut reading = Reading {
        source,
        most,
        records: Vec::new(),
        window: Window {
            most: most.messages,
            recent: VecDeque::new(),
            first_user: None,
            pushed: 0,
            dropped: 0,
        },
        cwd: None,
        claude: ClaudeFields::default(),
        history: prefix.map_or(0, |(_, history)| history),
    };
    let mut chunk = vec![0; 32 * 1024];
    let mut line: Vec<u8> = Vec::new();
    let mut read = 0;
    while read < wanted {
        let most = usize::try_from(wanted - read).map_or(chunk.len(), |left| left.min(chunk.len()));
        let count = source_bytes.read(&mut chunk[..most]).map_err(gone)?;
        if count == 0 {
            // How long a packed rollout is shows only at its end.
            if to_end {
                break;
            }
            return Err(Why::Changed);
        }
        read += count as u64;
        if packed {
            *decompression = decompression.saturating_sub(count as u64);
        }
        let mut rest = &chunk[..count];
        while let Some(newline) = rest.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&rest[..newline]);
            rest = &rest[newline + 1..];
            if !reading.line(&line) {
                return Err(Why::TooLarge);
            }
            line.clear();
        }
        line.extend_from_slice(rest);
        // A line that never ends would take all memory.
        if line.len() as u64 > MAX_LINE_BYTES {
            return Err(Why::TooLarge);
        }
    }
    // A packed rollout that fills the budget is only whole if it ends here.
    if to_end && read == wanted && source_bytes.read(&mut chunk[..1]).map_err(gone)? > 0 {
        return Err(Why::TooLarge);
    }
    if !line.is_empty() && !reading.line(&line) {
        return Err(Why::TooLarge);
    }
    drop(source_bytes);
    same(&file)?;
    let dropped = reading.window.dropped;
    Ok(Snapshot {
        records: match source {
            Source::ClaudeAgent => reading.window.records(),
            Source::Codex | Source::Pi => reading.records,
        },
        dropped,
        cwd: reading.cwd,
        claude: reading.claude,
        history: reading.history,
    })
}
