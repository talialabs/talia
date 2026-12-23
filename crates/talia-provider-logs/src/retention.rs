//! `enforceRetention`: what keeps all the logs together small. A file and what
//! a rotation left beside it go together.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};

use regex::Regex;
use talia_prims::collate::locale_compare;

use crate::sink::sidecar_base;

pub(crate) struct Rules<'a> {
    pub folder: &'a Path,
    /// `events.`: files of this log need no look inside.
    pub prefix: &'a str,
    pub max_total_bytes: u64,
    pub max_age: Duration,
    /// Files that were written since the last pass, which stay.
    pub active: &'a HashSet<PathBuf>,
}

struct Group {
    name: String,
    members: Vec<(PathBuf, u64)>,
    modified: i64,
}

/// A pattern of this file; one that did not compile matches nothing.
type Pattern = LazyLock<Option<Regex>>;

static NAME: Pattern = LazyLock::new(|| Regex::new(r"\.log(?:\.[0-9]+)?$").ok());
static LINE: Pattern = LazyLock::new(|| Regex::new(r"^\[[^\]\r\n]+\] (?:NTIVE|CANON|ORCH): ").ok());

fn matches(pattern: &Pattern, text: &str) -> bool {
    pattern.as_ref().is_some_and(|regex| regex.is_match(text))
}

/// Whether the file is a provider log: of this log by name, of another one by
/// its first line.
fn is_log(path: &Path, name: &str, prefix: &str) -> io::Result<bool> {
    if !matches(&NAME, name) {
        return Ok(false);
    }
    if name.starts_with(prefix) {
        return Ok(true);
    }
    let mut start = Vec::new();
    File::open(path)?.take(256).read_to_end(&mut start)?;
    Ok(matches(&LINE, &String::from_utf8_lossy(&start)))
}

/// The name without the number of a backup.
fn unnumbered(name: &str) -> &str {
    let digits = name.trim_end_matches(|found: char| found.is_ascii_digit());
    digits
        .strip_suffix('.')
        .filter(|_| digits.len() < name.len())
        .unwrap_or(name)
}

fn modified(found: &fs::Metadata) -> io::Result<i64> {
    let since = found.modified()?.duration_since(UNIX_EPOCH);
    Ok(since.map_or(0, |it| i64::try_from(it.as_millis()).unwrap_or(i64::MAX)))
}

/// Removes what is too old, and then the oldest until the rest is small
/// enough. Returns what could not be read or removed.
pub(crate) fn enforce(rules: &Rules<'_>, now: i64) -> Vec<(PathBuf, io::Error)> {
    let mut failures = Vec::new();
    let entries = fs::read_dir(rules.folder).and_then(|found| {
        let mut files = Vec::new();
        for entry in found {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                files.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        Ok(files)
    });
    let names = match entries {
        Ok(names) => names,
        Err(error) => return vec![(rules.folder.to_owned(), error)],
    };
    let pending: HashSet<&str> = names
        .iter()
        .filter_map(|name| sidecar_base(name))
        .filter(|base| base.starts_with(rules.prefix) && base.ends_with(".log"))
        .collect();

    let mut groups: Vec<Group> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut unreadable = HashSet::new();
    let mut total = 0_u64;
    for name in &names {
        let path = rules.folder.join(name);
        let sidecar = sidecar_base(name);
        let base = sidecar.unwrap_or_else(|| unnumbered(name));
        let group = if pending.contains(base) { base } else { name };
        let found = (|| {
            let staged = sidecar.is_some_and(|base| pending.contains(base));
            if !staged && !is_log(&path, name, rules.prefix)? {
                return Ok(None);
            }
            let found = fs::metadata(&path)?;
            Ok::<_, io::Error>(Some((found.len(), modified(&found)?)))
        })();
        match found {
            Ok(None) => {}
            Ok(Some((size, time))) => {
                let index = *at.entry(group.to_owned()).or_insert_with(|| {
                    groups.push(Group {
                        name: group.to_owned(),
                        members: Vec::new(),
                        modified: time,
                    });
                    groups.len() - 1
                });
                groups[index].members.push((path, size));
                groups[index].modified = groups[index].modified.max(time);
                total += size;
            }
            Err(error) => {
                unreadable.insert(group.to_owned());
                failures.push((path, error));
            }
        }
    }

    // The staged file and the journal stay until the rest is gone.
    let order = |path: &Path| {
        let name = path.to_string_lossy();
        if name.ends_with(".rotating.json") {
            2
        } else {
            u8::from(name.ends_with(".rotating"))
        }
    };
    let mut remove = |group: &mut Group, total: &mut u64| {
        if unreadable.contains(&group.name)
            || rules.active.contains(&rules.folder.join(&group.name))
        {
            return false;
        }
        group.members.sort_by_key(|(path, _)| order(path));
        while let Some((path, size)) = group.members.first() {
            match fs::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    failures.push((path.clone(), error));
                    return false;
                }
                _ => {}
            }
            *total = total.saturating_sub(*size);
            group.members.remove(0);
        }
        true
    };

    let max_age = i64::try_from(rules.max_age.as_millis()).unwrap_or(i64::MAX);
    let mut kept = Vec::new();
    for mut group in groups {
        if now.saturating_sub(group.modified) <= max_age || !remove(&mut group, &mut total) {
            kept.push(group);
        }
    }
    kept.sort_by(|left, right| {
        let names = || locale_compare(&left.name, &right.name);
        left.modified.cmp(&right.modified).then_with(names)
    });
    for mut group in kept {
        if total <= rules.max_total_bytes {
            break;
        }
        remove(&mut group, &mut total);
    }
    failures
}
