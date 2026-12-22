//! What a running command printed so far (`ClaudeTaskOutputTail.ts`). The CLI
//! says it only with the result, but writes it to a file as it comes. Where that
//! file is can change; then nothing is shown until the result.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_claude_cli::Env;
use talia_prims::js;

use crate::launch;

pub const POLL: Duration = Duration::from_millis(250);
/// How often to look for a file that Claude may never write.
const MAX_LOCATE_ATTEMPTS: u32 = 40;
/// Of a command that writes faster than this per look, the middle is left out:
/// only the end is shown.
const MAX_READ_BYTES: u64 = 256 * 1024;

/// Claude Code's folder for temporary files of this user
/// (`claudeTaskOutputRoot`), for a CLI started in `cwd` with `env`.
pub fn root(env: &Env, cwd: Option<&str>, mac: bool) -> PathBuf {
    let var = |name: &str| {
        let value = env.get(std::ffi::OsStr::new(name))?;
        let value = value.to_string_lossy().into_owned();
        (!value.is_empty()).then_some(value)
    };
    // The build for macOS does not look at TMPDIR.
    let fallback = ["TMPDIR", "TMP", "TEMP"].into_iter().filter(|_| !mac);
    let base = var("CLAUDE_CODE_TMPDIR")
        .map(|base| js::trim(&base).to_owned())
        .filter(|base| !base.is_empty())
        .or_else(|| fallback.into_iter().find_map(var))
        .unwrap_or_else(|| "/tmp".to_owned());
    let user = rustix::process::getuid().as_raw();
    launch::resolve(cwd, &base).join(format!("claude-{user}"))
}

/// `TextDecoder` with `stream: true`: a character that is not whole yet waits
/// for its other bytes, and a byte order mark at the start is dropped.
#[derive(Debug, Default)]
struct Decoder {
    waiting: Vec<u8>,
    started: bool,
}

impl Decoder {
    fn decode(&mut self, bytes: &[u8]) -> String {
        self.waiting.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest = self.waiting.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(whole) => {
                    text += whole;
                    rest = &[];
                    break;
                }
                Err(error) => {
                    let (whole, after) = rest.split_at(error.valid_up_to());
                    text += &String::from_utf8_lossy(whole);
                    rest = after;
                    let Some(wrong) = error.error_len() else {
                        break;
                    };
                    text.push(char::REPLACEMENT_CHARACTER);
                    rest = &rest[wrong..];
                }
            }
        }
        self.waiting = rest.to_vec();
        self.without_mark(text)
    }

    /// The end: what still waits will never be whole.
    fn end(&mut self) -> String {
        if std::mem::take(&mut self.waiting).is_empty() {
            return String::new();
        }
        char::REPLACEMENT_CHARACTER.to_string()
    }

    fn without_mark(&mut self, mut text: String) -> String {
        if !text.is_empty()
            && !std::mem::replace(&mut self.started, true)
            && text.starts_with('\u{feff}')
        {
            text.remove(0);
        }
        text
    }
}

/// The output file of one task.
#[derive(Debug)]
pub struct Tail {
    root: PathBuf,
    session: String,
    task: String,
    file: Option<PathBuf>,
    attempts: u32,
    offset: u64,
    decoder: Decoder,
    ended: bool,
}

impl Tail {
    pub fn new(root: PathBuf, session: &str, task: &str) -> Self {
        Self {
            root,
            session: session.to_owned(),
            task: task.to_owned(),
            file: None,
            attempts: 0,
            offset: 0,
            decoder: Decoder::default(),
            ended: false,
        }
    }

    /// Nothing more will come.
    pub fn is_over(&self) -> bool {
        self.ended || (self.file.is_none() && self.attempts >= MAX_LOCATE_ATTEMPTS)
    }

    /// What was written since the last look. Look every [`POLL`].
    pub fn poll(&mut self) -> Option<String> {
        if self.is_over() {
            return None;
        }
        if self.file.is_none() {
            self.attempts += 1;
            self.file = self.locate();
        }
        self.read()
    }

    /// The last look, when the command is over.
    pub fn finish(&mut self) -> Vec<String> {
        if self.ended {
            return Vec::new();
        }
        // A file that was not there at the look before is not waited for.
        let last = if self.file.is_some() || self.attempts == 0 {
            self.poll()
        } else {
            None
        };
        self.ended = true;
        let rest = Some(self.decoder.end()).filter(|rest| !rest.is_empty());
        last.into_iter().chain(rest).collect()
    }

    fn locate(&self) -> Option<PathBuf> {
        let projects = std::fs::read_dir(&self.root).ok()?;
        let name = format!("{}.output", self.task);
        projects
            .flatten()
            .filter(|project| {
                project
                    .file_type()
                    .is_ok_and(|it| it.is_dir() || it.is_symlink())
            })
            .map(|project| project.path().join(&self.session).join("tasks").join(&name))
            .find(|file| file.exists())
    }

    fn read(&mut self) -> Option<String> {
        let file = self.file.as_deref()?;
        let size = std::fs::metadata(file).map_or(self.offset, |found| found.size());
        if size < self.offset {
            self.offset = 0;
            self.decoder = Decoder::default();
        }
        if size == self.offset {
            return None;
        }
        let start = self.offset.max(size.saturating_sub(MAX_READ_BYTES));
        let bytes = read_between(file, start, size).ok()?;
        if bytes.is_empty() {
            return None;
        }
        let mut text = String::new();
        let mut from = 0;
        if start > self.offset {
            // Two lines that do not belong together stay apart, and what is
            // left of a character that was cut goes.
            text.push('\n');
            self.decoder = Decoder::default();
            from = bytes
                .iter()
                .take_while(|byte| **byte & 0xc0 == 0x80)
                .count();
        }
        self.offset = start + bytes.len() as u64;
        text += &self.decoder.decode(&bytes[from..]);
        Some(text).filter(|text| !text.is_empty())
    }
}

fn read_between(file: &Path, start: u64, end: u64) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(file)?;
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(end - start).read_to_end(&mut bytes)?;
    Ok(bytes)
}
