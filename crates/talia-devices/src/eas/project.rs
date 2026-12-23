//! The Expo project of a workspace's app (`easProjectId.ts`), which a session
//! is billed under. Configs are read, never run. The patterns are upstream's,
//! as it writes them.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regress::{Match, Regex};
use serde_json::Value;

const CONFIG_FILES: [&str; 5] = [
    "app.config.ts",
    "app.config.mts",
    "app.config.js",
    "app.config.mjs",
    "app.config.cjs",
];
const JSON_CONFIG_FILES: [&str; 2] = ["app.config.json", "app.json"];
/// Reading a config is linear in its size per entry; one this large is not an
/// app config but a file made to keep the server busy.
const MAX_CONFIG_LENGTH: usize = 256 * 1024;
/// UTF-8 takes at most three bytes for a unit of that length; a mark precedes.
const MAX_CONFIG_BYTES: u64 = 3 * MAX_CONFIG_LENGTH as u64 + 3;
const MAX_MENTIONS: usize = 32;

/// `None` only for a pattern that does not compile, which a test rules out.
fn compile(pattern: &str, flags: &str) -> Option<Regex> {
    Regex::with_flags(pattern, flags).ok()
}

macro_rules! pattern {
    ($name:ident, $flags:literal, $($part:expr),+) => {
        static $name: LazyLock<Option<Regex>> =
            LazyLock::new(|| compile(&[$($part),+].concat(), $flags));
    };
}

pattern!(
    UUID,
    "i",
    r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"
);
pattern!(
    QUOTED_PROJECT_ID,
    "i",
    r#"\bprojectId["']?\s*:\s*["'`]([^"'`\n]*)["'`](?=(?:\s|\/\/[^\n\r\u2028\u2029]*(?:[\n\r\u2028\u2029]|$)|\/\*(?:[^*]|\*(?!\/))*\*\/)*(?:[,;})\]]|$))"#
);
pattern!(PROJECT_ID_MENTION, "i", r"\bprojectId\b");
pattern!(SPREAD_LATER, "", r"\.\.\.");
// The sticky ones are anchored, and matched against the rest of the file.
pattern!(
    SPREAD_FILLER,
    "",
    r"^(?:\s+|\/\/[^\n\r\u2028\u2029]*|\/\*(?:[^*]|\*(?!\/))*\*\/|\()"
);
const EXTRA_OF_CONFIG: &str =
    r#"config(?:\s*\??\.\s*extra|\s*(?:\?\.)?\s*\[\s*["'\x60]extra["'\x60]\s*\])"#;
const EAS_OF_CONFIG: &str = r#"(?:\s*\??\.\s*eas|\s*(?:\?\.)?\s*\[\s*["'\x60]eas["'\x60]\s*\])"#;
const HOLDER_END: &str = r"(?![\p{ID_Continue}$\u200c\u200d\\]|\s*(?:[.\[(]|\?(?!\?)))";
pattern!(HOLDER_EXTRA, "u", "^", EXTRA_OF_CONFIG, HOLDER_END);
pattern!(
    HOLDER_EAS,
    "u",
    "^",
    EXTRA_OF_CONFIG,
    EAS_OF_CONFIG,
    HOLDER_END
);
pattern!(CONFIG_AT, "u", "^config", HOLDER_END);
pattern!(
    CONFIG_PART_AT,
    "u",
    r"^config(?:\s*\??\.\s*(?!extra(?![\p{ID_Continue}$]))([\p{ID_Start}$_][\p{ID_Continue}$\u200c\u200d]*))+",
    HOLDER_END
);
pattern!(IDENT_START, "u", r"^[\p{ID_Start}$_]");
pattern!(IDENT_REST, "u", r"^[\p{ID_Continue}$\u200c\u200d]");
pattern!(ASSIGNS_OVER, "", r"\bObject\s*\.\s*assign\b|\bassign\s*\(");
pattern!(
    REPLACES_HOLDER,
    "",
    r#"(?:\.\s*(?:extra|eas)|\[\s*["'`](?:extra|eas)["'`]\s*\])\s*=(?!=)|\bdelete\b|\brequire\s*\(|\bimport\s*\((?!\s*(["'])expo\/config\1\s*\)\s*\.\s*[A-Z])"#
);
pattern!(
    EXTRA_OR_EAS,
    "",
    r#"(?:\b(extra|eas)|["'`](extra|eas)["'`]\s*\]?)\s*:\s*"#
);
pattern!(
    SHORTHAND_EXTRA_OR_EAS,
    "u",
    r"(?<![.\p{ID_Continue}$])(?:extra|eas)\s*(?=[,}])"
);

fn find(regex: &LazyLock<Option<Regex>>, text: &str) -> Option<Match> {
    regex.as_ref()?.find(text)
}

fn matches(regex: &LazyLock<Option<Regex>>, text: &str) -> bool {
    find(regex, text).is_some()
}

fn all(regex: &LazyLock<Option<Regex>>, text: &str, limit: usize) -> Vec<Match> {
    let found = regex.as_ref().map(|regex| regex.find_iter(text));
    found.into_iter().flatten().take(limit).collect()
}

/// Past space, comments and opening parentheses.
fn skip_filler(source: &str, mut at: usize) -> usize {
    while let Some(filler) = find(&SPREAD_FILLER, &source[at..]) {
        if filler.range().is_empty() {
            break;
        }
        at += filler.range().end;
    }
    at
}

/// The key of the object or array entry whose first item starts at `at`
/// (`key: {` or `key: [`), for upstream's `PART_OPENER`.
fn opener(source: &str, at: usize) -> Option<&str> {
    let back = |end: usize, accept: &dyn Fn(char) -> bool| {
        let found = source[..end].chars().next_back().filter(|c| accept(*c))?;
        Some(end - found.len_utf8())
    };
    let space = |mut end: usize| {
        while let Some(before) = back(end, &|c| c.is_whitespace() || c == '\u{feff}') {
            end = before;
        }
        end
    };
    let quote = |end: usize| back(end, &|c| c == '"' || c == '\'').unwrap_or(end);
    let end = space(back(space(at), &|c| c == '[' || c == '{')?);
    let end = quote(space(back(end, &|c| c == ':')?));
    let mut start = end;
    while let Some(before) = back(start, &|c| matches(&IDENT_REST, &c.to_string())) {
        start = before;
    }
    let key = &source[start..end];
    let before = quote(start);
    let opens = back(space(before), &|c| c == '{' || c == ',').is_some();
    (matches(&IDENT_START, key) && opens).then_some(key)
}

#[derive(PartialEq, Eq)]
enum ConfigUse {
    Spreads,
    Replaces,
    Unclear,
}

/// Only Expo's `config`, its own `extra`/`extra.eas`, and parts kept in their
/// own entry can preserve app.json's id. Other spreads may replace it.
fn static_config_use(source: &str) -> ConfigUse {
    let mut spreads = 0;
    let mut at = 0;
    loop {
        let Some(found) = source[at..].find("...") else {
            return if spreads > 0 {
                ConfigUse::Spreads
            } else {
                ConfigUse::Unclear
            };
        };
        let next = at + found;
        at = skip_filler(source, next + 3);
        let rest = &source[at..];
        if matches(&CONFIG_AT, rest) {
            spreads += 1;
            continue;
        }
        // Expo reads a returned `expo` entry as the whole config.
        let part = find(&CONFIG_PART_AT, rest)
            .and_then(|found| found.group(1))
            .map(|group| &rest[group]);
        if part.is_some() && part == opener(source, next) && part != Some("expo") {
            continue;
        }
        if !matches(&HOLDER_EXTRA, rest) && !matches(&HOLDER_EAS, rest) {
            return ConfigUse::Replaces;
        }
    }
}

/// An `extra`/`eas` object must start by spreading the matching `config` entry
/// to keep app.json's id.
fn keeps_static_extra(source: &str) -> bool {
    if matches(&SHORTHAND_EXTRA_OR_EAS, source) {
        return false;
    }
    let entries = all(&EXTRA_OR_EAS, source, MAX_MENTIONS + 1);
    if entries.len() > MAX_MENTIONS {
        return false;
    }
    entries.iter().all(|entry| {
        let name = entry.group(1).or_else(|| entry.group(2));
        let holder = match name.map(|group| &source[group]) {
            Some("extra") => &HOLDER_EXTRA,
            _ => &HOLDER_EAS,
        };
        let at = entry.range().end;
        if !source[at..].starts_with('{') {
            return false;
        }
        let at = skip_filler(source, at + 1);
        source[at..].starts_with("...") && matches(holder, &source[skip_filler(source, at + 3)..])
    })
}

/// The ids a dynamic config names; `None` when it could name any project.
fn dynamic_ids(source: &str) -> Option<Vec<String>> {
    // Every mention of `projectId` must be a quoted entry: one set from a
    // variable, or assigned later, makes the answer unknown.
    if source.encode_utf16().count() > MAX_CONFIG_LENGTH {
        return None;
    }
    let mentions = all(&PROJECT_ID_MENTION, source, MAX_MENTIONS + 1).len();
    if mentions > MAX_MENTIONS {
        return None;
    }
    let entries = all(&QUOTED_PROJECT_ID, source, usize::MAX);
    let quoted: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry.group(1))
        .map(|group| &source[group])
        .collect();
    if quoted.len() != mentions
        || quoted.iter().any(|id| id.contains("${"))
        || matches(&ASSIGNS_OVER, source)
        || matches(&REPLACES_HOLDER, source)
        || entries
            .iter()
            .any(|entry| matches(&SPREAD_LATER, &source[entry.range().end..]))
    {
        return None;
    }
    let ids: Vec<String> = quoted
        .iter()
        .filter(|id| matches(&UUID, id))
        .map(|id| id.to_lowercase())
        .collect();
    // Only a config shown to spread `config` and nothing else carries app.json's
    // entry through unchanged.
    if ids.is_empty()
        && (static_config_use(source) != ConfigUse::Spreads || !keeps_static_extra(source))
    {
        return None;
    }
    Some(ids)
}

/// `extra.eas.projectId` of an object, which may have neither; `Err` for any
/// other shape.
fn extra_id(holder: &Value) -> Result<Option<&str>, ()> {
    let object = |value: &'_ Value| value.as_object().map(|_| ()).ok_or(());
    let Some(extra) = holder.get("extra") else {
        return Ok(None);
    };
    object(extra)?;
    let Some(eas) = extra.get("eas") else {
        return Ok(None);
    };
    object(eas)?;
    match eas.get("projectId") {
        None => Ok(None),
        Some(id) => id.as_str().map(Some).ok_or(()),
    }
}

/// The id a static config names; `Err` when it cannot be read.
fn static_id(json: &str) -> Result<Option<String>, ()> {
    let value: Value = serde_json::from_str(json).map_err(|_| ())?;
    value.as_object().ok_or(())?;
    let top = extra_id(&value)?;
    let id = match value.get("expo") {
        Some(expo) => {
            expo.as_object().ok_or(())?;
            extra_id(expo)?
        }
        None => top,
    };
    Ok(id.filter(|id| matches(&UUID, id)).map(str::to_lowercase))
}

/// A file's text as Node reads it: a byte order mark is not part of it.
///
/// The folder is whatever a repository or an agent made of it, so only a plain
/// file is opened (opening a pipe blocks), and no more of it is read than a
/// config of the longest length can hold.
fn read(path: &Path) -> io::Result<String> {
    let too_much = || io::Error::other("not a config file");
    if !std::fs::metadata(path)?.is_file() {
        return Err(too_much());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(too_much());
    }
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// The ids of one folder's configs; `None` for one that could name any project.
fn ids_of(folder: &Path) -> Option<Vec<String>> {
    let mut ids = Vec::new();
    let config = CONFIG_FILES
        .iter()
        .map(|file| folder.join(file))
        .find(|file| file.exists());
    if let Some(config) = config {
        let source = read(&config).unwrap_or_else(|_| "projectId".to_owned());
        ids = dynamic_ids(&source)?;
    }
    for file in JSON_CONFIG_FILES {
        match read(&folder.join(file)) {
            Ok(json) => {
                ids.extend(static_id(&json).ok()?);
                // Expo reads only the first static config it finds.
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(ids)
}

/// The folders in `parent`, links to folders too.
fn folders(parent: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(parent).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

/// The project of the app at `workspace`, or of one below `apps/` or
/// `packages/`. `None` when there is none, a config is ambiguous or the apps
/// disagree, so that the user is asked instead of the wrong project billed.
pub(crate) fn find_project_id(workspace: &Path) -> Option<String> {
    let mut directories = vec![workspace.to_path_buf()];
    directories.extend(folders(&workspace.join("apps")));
    directories.extend(folders(&workspace.join("packages")));
    let mut distinct = BTreeSet::new();
    for directory in directories {
        distinct.extend(ids_of(&directory)?);
    }
    let mut distinct = distinct.into_iter();
    let only = distinct.next();
    only.filter(|_| distinct.next().is_none())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use anyhow::Context as _;
    use serde_json::Value;

    use super::*;

    #[test]
    fn every_pattern_compiles() {
        for regex in [
            &UUID,
            &QUOTED_PROJECT_ID,
            &PROJECT_ID_MENTION,
            &SPREAD_LATER,
            &SPREAD_FILLER,
            &HOLDER_EXTRA,
            &HOLDER_EAS,
            &CONFIG_AT,
            &CONFIG_PART_AT,
            &IDENT_START,
            &IDENT_REST,
            &ASSIGNS_OVER,
            &REPLACES_HOLDER,
            &EXTRA_OR_EAS,
            &SHORTHAND_EXTRA_OR_EAS,
        ] {
            assert!(regex.is_some());
        }
    }

    /// Upstream's answer for each workspace of `tests/upstream/eas.test.ts`.
    #[test]
    fn a_workspace_names_the_project_upstream_finds() -> anyhow::Result<()> {
        let recorded: Value = serde_json::from_str(include_str!("../../tests/expected/eas.json"))?;
        let cases = recorded["projects"].as_array().context("no cases")?;
        anyhow::ensure!(cases.len() >= 70, "the recording has lost cases");
        for case in cases {
            let dir = tempfile::tempdir()?;
            for (file, content) in case["files"].as_object().context("no files")? {
                let file = dir.path().join(file);
                fs::create_dir_all(file.parent().context("no folder")?)?;
                fs::write(file, content.as_str().context("no text")?)?;
            }
            let found = find_project_id(dir.path());
            let shown: String = case["files"].to_string().chars().take(300).collect();
            assert_eq!(found.as_deref(), case["id"].as_str(), "{shown}");
        }
        Ok(())
    }

    /// What a repository (a link) or an agent (a pipe) can put where a config
    /// is expected. None of them may hang or be read whole.
    #[test]
    fn only_a_plain_file_of_a_configs_size_is_read() -> anyhow::Result<()> {
        let id = "d763fcb8-d37c-41ea-a773-b54a0ab4a454";
        let app = format!(r#"{{ "expo": {{ "extra": {{ "eas": {{ "projectId": "{id}" }} }} }} }}"#);
        let padded = app.clone() + &" ".repeat(usize::try_from(MAX_CONFIG_BYTES)?);
        for name in ["app.json", "app.config.ts"] {
            for kind in ["pipe", "endless", "too long"] {
                let dir = tempfile::tempdir()?;
                let file = dir.path().join(name);
                match kind {
                    "pipe" => {
                        let made = std::process::Command::new("mkfifo").arg(&file).status()?;
                        anyhow::ensure!(made.success(), "mkfifo");
                    }
                    "endless" => std::os::unix::fs::symlink("/dev/zero", &file)?,
                    _ => fs::write(&file, &padded)?,
                }
                let (send, found) = std::sync::mpsc::channel();
                let folder = dir.path().to_path_buf();
                std::thread::spawn(move || send.send(find_project_id(&folder)));
                let found = found.recv_timeout(std::time::Duration::from_secs(10));
                assert_eq!(found, Ok(None), "{name}: {kind}");
            }
        }
        // The same file at its own length is read.
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("app.json"), app)?;
        assert_eq!(find_project_id(dir.path()).as_deref(), Some(id));
        Ok(())
    }
}
