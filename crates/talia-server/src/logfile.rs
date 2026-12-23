//! `<state dir>/logs/talia.log`: what the terminal's log says, kept for a
//! report of a problem. Rotated as upstream rotates its server's files
//! (`shared/logging.ts`: `.1` is the newest of the older ones), five of 10 MB
//! at most, readable by the owner alone.
//!
//! The way in is printed to standard output and never logged. What is logged
//! can still quote others (a `git` error names a remote with its password, an
//! agent's own error output), so secrets are cut out of every line.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use regex::Regex;
use talia_store::StateDir;

const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Besides the one that is written.
const OLDER: u32 = 4;
/// Of one entry; a longer one is cut.
const MAX_ENTRY: usize = 64 * 1024;

const HIDDEN: &str = "<redacted>";

/// What is cut out: the pattern, and what takes the place of a match.
const SECRETS: &[(&str, &str)] = &[
    // The way in, should a line ever quote what was printed.
    (
        r"(?i)\b(pairing ?url|connection string|token): *\S+",
        "${1}: <redacted>",
    ),
    // In the query or fragment of an address.
    (
        r#"([?#&](?i:token|wsTicket|dpop|access_token|refresh_token|key|apikey|api_key|secret|sig|signature|code|password)=)[^&#\s"'\\<]+"#,
        "${1}<redacted>",
    ),
    // `https://user:password@host`.
    (
        r#"([A-Za-z][A-Za-z0-9+.-]*://)[^/\s"'\\<>]+@"#,
        "${1}<redacted>@",
    ),
    // `SOME_API_KEY=…`, `password="…"`.
    (
        r#"(?i)([\w-]*(?:token|secret|password|passwd|api_?key|api-key|cookie|credential)=\\?["']?)[^\s"'\\&,;<]+"#,
        "${1}<redacted>",
    ),
    // `"apiKey":"…"`, also inside a string that holds JSON.
    (
        r#"(?i)((?:token|secret|password|passwd|api_?key|api-key|cookie|credential|authorization)\\*"\s*:\s*\\*")[^"\\<]+"#,
        "${1}<redacted>",
    ),
    // Headers.
    (
        r#"(?i)\b((?:authorization|set-cookie|cookie|x-api-key)\s*:\s*)[^\r\n"'<]+"#,
        "${1}<redacted>",
    ),
    (r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{8,}", "${1}<redacted>"),
    // A token bound to a key. It has a dot: the reasons a proof is refused
    // for, which name DPoP too, stay readable.
    (
        r"(?i)\b(dpop\s+)[A-Za-z0-9_~+/=-]{8,}\.[A-Za-z0-9._~+/=-]+",
        "${1}<redacted>",
    ),
    // Keys that show what they are.
    (
        r"\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{16,}|xox[abposr]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,})",
        HIDDEN,
    ),
    // A JSON web token.
    (
        r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}",
        HIDDEN,
    ),
];

pub(crate) struct Redactor(Vec<(Regex, &'static str)>);

impl Redactor {
    pub(crate) fn new() -> Result<Self, regex::Error> {
        let compiled = SECRETS
            .iter()
            .map(|(pattern, with)| Ok((Regex::new(pattern)?, *with)));
        Ok(Self(compiled.collect::<Result<_, regex::Error>>()?))
    }

    pub(crate) fn clean(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (pattern, with) in &self.0 {
            if let std::borrow::Cow::Owned(cleaned) = pattern.replace_all(&text, *with) {
                text = cleaned;
            }
        }
        text
    }
}

/// A file that is put aside as `.1` when it is full, and `.1` as `.2`, up to
/// `older` of them; all readable by the owner alone.
pub(crate) struct Rotating {
    path: PathBuf,
    file: File,
    bytes: u64,
    max_bytes: u64,
    older: u32,
}

fn older(path: &Path, number: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{number}"));
    name.into()
}

/// For appending, readable by the owner alone.
fn append(path: &Path) -> io::Result<(File, u64)> {
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(Permissions::from_mode(0o600))?;
    let bytes = file.metadata()?.len();
    Ok((file, bytes))
}

fn absent_is_fine(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

impl Rotating {
    pub(crate) fn open(path: PathBuf, max_bytes: u64, keep: u32) -> io::Result<Self> {
        let (file, bytes) = append(&path)?;
        for number in 1..=keep {
            let owner_only = Permissions::from_mode(0o600);
            absent_is_fine(fs::set_permissions(older(&path, number), owner_only))?;
        }
        Ok(Self {
            path,
            file,
            bytes,
            max_bytes,
            older: keep,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        absent_is_fine(fs::remove_file(older(&self.path, self.older)))?;
        for number in (1..self.older).rev() {
            absent_is_fine(fs::rename(
                older(&self.path, number),
                older(&self.path, number + 1),
            ))?;
        }
        absent_is_fine(fs::rename(&self.path, older(&self.path, 1)))?;
        (self.file, self.bytes) = append(&self.path)?;
        Ok(())
    }

    pub(crate) fn write(&mut self, entry: &[u8]) -> io::Result<()> {
        let length = entry.len() as u64;
        if self.bytes > 0 && self.bytes + length > self.max_bytes {
            self.rotate()?;
        }
        self.file.write_all(entry)?;
        self.bytes += length;
        Ok(())
    }
}

/// The open log file. Clones write to the same one.
#[derive(Clone)]
pub struct LogFile(Arc<Mutex<Rotating>>, Arc<Redactor>);

impl LogFile {
    /// Opens `logs/talia.log` in the state folder, making what is not there.
    pub fn open(state_dir: &Path) -> anyhow::Result<Self> {
        StateDir::new(state_dir).create()?;
        let folder = state_dir.join("logs");
        fs::create_dir_all(&folder)?;
        Self::at(folder.join("talia.log"), MAX_BYTES)
    }

    fn at(path: PathBuf, max_bytes: u64) -> anyhow::Result<Self> {
        let redactor = Redactor::new()?;
        let rotating = Rotating::open(path, max_bytes, OLDER)?;
        Ok(Self(Arc::new(Mutex::new(rotating)), Arc::new(redactor)))
    }
}

/// One `write` is one entry of the log: `tracing` writes each in one call.
impl Write for LogFile {
    fn write(&mut self, entry: &[u8]) -> io::Result<usize> {
        let mut text = self.1.clean(&String::from_utf8_lossy(entry));
        if text.len() > MAX_ENTRY {
            let cut = (0..=MAX_ENTRY).rev().find(|at| text.is_char_boundary(*at));
            text.truncate(cut.unwrap_or(0));
            text.push_str(" … (cut)\n");
        }
        let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // A full disk must not stop the server, and the terminal has the line.
        let _ = file.write(text.as_bytes());
        Ok(entry.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(text: &str) -> String {
        Redactor::new().unwrap().clean(text)
    }

    #[test]
    fn secrets_are_cut_out() {
        // Put together here, so that no scanner takes the source for a leak.
        let key = format!("sk-{}-{}", "ant", "0123456789abcdefghij");
        let line = format!("key {key} refused");
        let cleaned = clean(&line);
        assert_eq!(cleaned, "key <redacted> refused");
        for (line, secret) in [
            ("  pairingUrl: http://127.0.0.1:1/pair#token=AB12CD", "AB12"),
            ("Token: AB12CD34", "AB12"),
            ("open http://10.0.0.2:1/pair#token=AB12CD", "AB12"),
            ("GET /ws?wsTicket=abc.def&x=1", "abc"),
            (
                "fatal: could not read https://me:hunter2@github.com/a/b.git",
                "hunter2",
            ),
            (
                "fatal: https://x-access-token@github.com/a",
                "x-access-token",
            ),
            (
                "failed x: ANTHROPIC_API_KEY=abcdef123 was refused",
                "abcdef",
            ),
            (r#"{"apiKey":"zzz999","a":1}"#, "zzz999"),
            (r#"stderr="{\"access_token\": \"zzz999\"}""#, "zzz999"),
            ("Authorization: Basic dXNlcjpwYXNz", "dXNlcj"),
            ("sent bearer 0123456789abcdef", "0123456789"),
            ("sent DPoP 0123456789abcdef.ghijklmnop", "0123456789"),
            ("remote: ghp_0123456789abcdefghijABCDEF", "0123456789"),
            ("jwt eyJhbGciOi.eyJzdWIiOi.c2lnbmF0dXJl here", "c2lnbmF0"),
        ] {
            let cleaned = clean(line);
            assert!(!cleaned.contains(secret), "{line} -> {cleaned}");
            assert!(cleaned.contains(HIDDEN), "{line} -> {cleaned}");
        }
        for line in [
            "2026-12-22T08:00:00Z  INFO talia_server::run: listening on http://127.0.0.1:4773",
            "missing  subscribeResourceTelemetry (the stream stays silent)",
            "usage: 120 input tokens: 40 cached",
            r#"failed   git.pull: {"_tag":"GitCommandError","cwd":"/home/u/p","exitCode":128}"#,
            "started again without CLAUDE_CODE_TASK_LIST_ID, T3CODE_HOST",
            "git@github.com:owner/repo.git",
            "DPoP authorization with a token that is not bound",
            "invalid DPoP signature",
        ] {
            assert_eq!(clean(line), line);
        }
    }

    #[test]
    fn the_files_stay_small_and_private() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("talia.log");
        // One that somebody else could read before.
        fs::write(older(&path, 2), "old\n").unwrap();
        fs::set_permissions(older(&path, 2), Permissions::from_mode(0o644)).unwrap();
        let mut log = LogFile::at(path.clone(), 100).unwrap();
        // As `tracing` does: an entry in one call.
        let entry = |log: &mut LogFile, text: String| log.write_all(text.as_bytes()).unwrap();
        for number in 0..100 {
            entry(&mut log, format!("entry {number:040}\n"));
        }
        let mut names: Vec<String> = fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "talia.log",
                "talia.log.1",
                "talia.log.2",
                "talia.log.3",
                "talia.log.4"
            ]
        );
        for name in &names {
            let found = fs::metadata(folder.path().join(name)).unwrap();
            assert!(found.len() <= 100, "{name}: {}", found.len());
            assert_eq!(found.permissions().mode() & 0o777, 0o600, "{name}");
        }
        let newest = fs::read_to_string(&path).unwrap();
        assert!(newest.ends_with(&format!("entry {:040}\n", 99)), "{newest}");
        // A start appends to what is there.
        drop(log);
        let mut log = LogFile::at(path.clone(), 1000).unwrap();
        entry(&mut log, "again\n".to_owned());
        assert!(fs::read_to_string(&path).unwrap().starts_with(&newest));
    }

    #[test]
    fn a_long_entry_is_cut() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("talia.log");
        let mut log = LogFile::at(path.clone(), MAX_BYTES).unwrap();
        log.write_all(format!("{}\n", "é".repeat(MAX_ENTRY)).as_bytes())
            .unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.len() < MAX_ENTRY + 20 && written.ends_with("(cut)\n"));
    }
}
