//! How a session begins and what it is called: what the list shows of it. Only
//! the start and the end of its file are read. Everything here blocks.

use std::fs::File;
use std::io::{BufRead as _, BufReader, Read, Seek as _, SeekFrom};

use serde_json::Value;
use talia_contracts_rpc::AgentSessionSource as Source;

use super::parse::{self, COMPACTION, ClaudeFields, Role};
use super::read;
use super::record::Record;
use super::text;

/// How far the first prompt is looked for: there may be pictures before it.
const MAX_START: u64 = 8 * 1024 * 1024;
/// Claude writes a session's name again as it goes on.
const END: u64 = 64 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Opening {
    /// The name its agent or the user gave it.
    pub title: Option<String>,
    /// The first line of its first prompt.
    pub first: Option<String>,
}

fn record(line: &[u8]) -> Option<Record> {
    Record::decode(serde_json::from_slice::<Value>(line).ok()?)
}

/// What the user typed on a line, and the part of it that says what it is about.
fn asked(source: Source, record: &Record) -> Option<(String, Option<String>)> {
    let (said, about) = match source {
        Source::ClaudeAgent => {
            if parse::hidden(record) || parse::claude_role(record) != Some(Role::User) {
                return None;
            }
            let typed = parse::claude_visible(record);
            (typed.text, typed.title)
        }
        Source::Codex => {
            let said = match parse::user_event(record) {
                Some(said) => said.to_owned(),
                None => {
                    parse::codex_message(record, &["user"])?;
                    text::of(record.payload.as_ref().and_then(|at| at.content.as_ref()))
                }
            };
            (said.clone(), said)
        }
        Source::Pi => {
            if parse::is_pi_conversation(record) != Some(Role::User) {
                return None;
            }
            let said = text::of(record.message.as_ref().and_then(|at| at.content.as_ref()));
            (said.clone(), said)
        }
    };
    let title = text::title(source, &about);
    (title.is_some() || !said.is_empty()).then_some((said, title))
}

/// The names on the last lines of a Claude session.
fn last_names(file: &mut File, size: u64, claude: &mut ClaudeFields) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(size.saturating_sub(END)))?;
    let mut end = Vec::new();
    file.take(END).read_to_end(&mut end)?;
    let named = |line: &&[u8]| {
        let has = |word: &[u8]| line.windows(word.len()).any(|at| at == word);
        has(b"\"customTitle\"") || has(b"\"aiTitle\"")
    };
    // The first of them may be cut, and is then no JSON.
    let lines = end.split(|byte| *byte == b'\n').filter(named);
    lines
        .filter_map(record)
        .for_each(|record| claude.fold(&record));
    Ok(())
}

/// `None` when there is nothing in the file that a person said.
pub(crate) fn of(source: Source, path: &str) -> Option<Opening> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut claude = ClaudeFields::default();
    let mut opening = Opening::default();
    let mut whole = false;
    {
        let bytes: Box<dyn Read + '_> = match read::compressed(path) {
            true => Box::new(zstd::Decoder::new(BufReader::new(&file)).ok()?),
            false => Box::new(&file),
        };
        let mut lines = BufReader::with_capacity(64 * 1024, bytes.take(MAX_START));
        let mut line = Vec::new();
        // A bare command says little, but more than nothing where it was answered.
        let (mut command, mut answered) = (None, false);
        let mut read = 0;
        loop {
            line.clear();
            let count = lines.read_until(b'\n', &mut line).ok()?;
            read += count as u64;
            if count == 0 {
                whole = read < MAX_START;
                break;
            }
            let Some(record) = record(&line) else {
                continue;
            };
            if source == Source::ClaudeAgent {
                claude.fold(&record);
                answered |= parse::claude_role(&record) == Some(Role::Assistant);
            }
            match asked(source, &record) {
                Some((_, Some(title))) => {
                    opening.first = Some(title);
                    break;
                }
                Some((said, None)) if source == Source::ClaudeAgent => {
                    let line = said.lines().next().unwrap_or_default();
                    command.get_or_insert(line.chars().take(100).collect::<String>());
                }
                _ => {}
            }
        }
        if opening.first.is_none() && (answered || !whole) {
            opening.first = command;
        }
    }
    if source == Source::ClaudeAgent && size > 0 {
        last_names(&mut file, size, &mut claude).ok()?;
        opening.title = claude.custom_title.or(claude.title);
        if opening.title.as_deref() == Some(COMPACTION) {
            return None;
        }
    }
    (opening.first.is_some() || !whole).then_some(opening)
}
