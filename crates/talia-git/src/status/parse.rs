//! What status reads from git's `-z` output.

use std::collections::{HashMap, HashSet};

use crate::diffs::is_binary_format;

/// The branch a `HEAD` ref line names.
pub(crate) fn branch_of_head_ref(value: &str) -> Option<String> {
    crate::text::ascii_trim(value)
        .strip_prefix("refs/heads/")
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

pub(crate) fn is_unborn_head(stderr: &str) -> bool {
    let text = stderr.to_lowercase();
    text.contains("bad revision 'head'")
        || (text.contains("unknown revision") && text.contains("path not in the working tree"))
}

/// The path of a porcelain v2 record. It may hold spaces, so it is all that
/// follows the fields before it.
pub(crate) fn porcelain_path(record: &str) -> Option<&str> {
    let before = match record.chars().next()? {
        '1' => 8,
        '2' => 9,
        'u' => 10,
        '?' | '!' => 1,
        _ => return None,
    };
    record
        .splitn(before + 1, ' ')
        .nth(before)
        .filter(|path| !path.is_empty())
}

/// `status --porcelain=2 --branch -z`.
#[derive(Debug, Default)]
pub(crate) struct Porcelain {
    pub branch: Option<String>,
    /// `(detached)` or `(unknown)`, which may also be a branch's name.
    pub marker: Option<String>,
    pub upstream: Option<String>,
    pub head: Option<String>,
    pub unborn: bool,
    pub has_divergence: bool,
    pub ahead: u64,
    pub behind: u64,
    pub has_changes: bool,
    /// Every path named, a rename with both of its names, in order.
    pub changed: Vec<String>,
    pub untracked: Vec<String>,
    /// How each of them differs from `HEAD`; none for the source of a copy.
    pub statuses: HashMap<String, &'static str>,
}

/// `parsePorcelainEntry`'s status of a record that names a path.
fn file_status(record: &str) -> Option<&'static str> {
    let xy = record.split(' ').nth(1).unwrap_or_default().as_bytes();
    let (index, work_tree) = (xy.first(), xy.get(1));
    match record.chars().next()? {
        '?' => Some("untracked"),
        '2' => Some("renamed"),
        'u' => Some("modified"),
        '1' if work_tree == Some(&b'D') || xy == b"D." => Some("deleted"),
        '1' if index == Some(&b'A') || work_tree == Some(&b'A') => Some("added"),
        '1' => Some("modified"),
        _ => None,
    }
}

fn divergence(value: &str) -> (u64, u64) {
    let parsed = value.strip_prefix('+').and_then(|rest| {
        let (ahead, behind) = rest.split_once(char::is_whitespace)?;
        let behind = behind.trim_start().strip_prefix('-')?;
        Some((ahead.parse().ok()?, behind.parse().ok()?))
    });
    parsed.unwrap_or_default()
}

impl Porcelain {
    pub fn parse(output: &str, include_divergence: bool) -> Self {
        let mut read = Self::default();
        let mut seen = HashSet::new();
        let mut records = output.split('\0');
        while let Some(line) = records.next() {
            if line == "# branch.oid (initial)" {
                read.unborn = true;
            } else if let Some(oid) = line.strip_prefix("# branch.oid ") {
                read.head = Some(talia_prims::js::trim(oid).to_owned());
            } else if let Some(head) = line.strip_prefix("# branch.head ") {
                let value = crate::text::ascii_trim(head).to_owned();
                if value == "(detached)" || value == "(unknown)" {
                    read.marker = Some(value);
                } else {
                    read.branch = Some(value);
                }
            } else if let Some(upstream) = line.strip_prefix("# branch.upstream ") {
                let value = crate::text::ascii_trim(upstream);
                read.upstream = Some(value.to_owned()).filter(|v| !v.is_empty());
            } else if let Some(counts) = line.strip_prefix("# branch.ab ") {
                read.has_divergence = true;
                if include_divergence {
                    (read.ahead, read.behind) = divergence(talia_prims::js::trim(counts));
                }
            } else if !line.is_empty() && !line.starts_with('#') {
                read.has_changes = true;
                let mut name = |path: &str| {
                    if seen.insert(path.to_owned()) {
                        read.changed.push(path.to_owned());
                    }
                };
                if let Some(path) = porcelain_path(line) {
                    name(path);
                    match file_status(line) {
                        Some(status) => read.statuses.insert(path.to_owned(), status),
                        None => read.statuses.remove(path),
                    };
                    if line.starts_with("? ") {
                        read.untracked.push(path.to_owned());
                    }
                }
                // A rename is followed by its original path; listing it keeps
                // the deletion selectable when committing only some files.
                if line.starts_with("2 ")
                    && let Some(original) = records.next().filter(|p| !p.is_empty())
                {
                    let first = !read.statuses.contains_key(original);
                    name(original);
                    // The old name of a rename is gone; a copy's source stays.
                    let renamed = line.split(' ').nth(1).is_some_and(|xy| xy.contains('R'));
                    if first && renamed {
                        read.statuses.insert(original.to_owned(), "deleted");
                    }
                }
            }
        }
        read
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    pub path: String,
    pub previous_path: Option<String>,
    /// The status letter of the `--raw` record for this path.
    pub status: Option<String>,
    pub additions: u64,
    pub deletions: u64,
}

/// The modes and blob ids of a `--raw` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawMeta {
    pub old_mode: String,
    pub new_mode: String,
    pub old_oid: String,
    pub new_oid: String,
    pub status: String,
}

#[derive(Debug, Default)]
pub(crate) struct Numstat {
    pub files: Vec<Stat>,
    pub raw: std::collections::HashMap<String, RawMeta>,
    pub binary: HashSet<String>,
}

fn count(field: &str) -> Option<Option<u64>> {
    if field == "-" {
        return Some(None);
    }
    let digits = !field.is_empty() && field.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| field.parse().ok())
}

/// `--numstat -z`, optionally preceded by `--raw` records.
pub(crate) fn parse_numstat_records(output: &str) -> Numstat {
    let mut result = Numstat::default();
    let mut statuses = std::collections::HashMap::new();
    let mut fields = output.split('\0');
    while let Some(field) = fields.next() {
        if let Some(record) = field.strip_prefix(':') {
            let parts: Vec<&str> = record.split(' ').collect();
            let status = parts.last().copied().unwrap_or_default();
            if status.starts_with(['R', 'C']) {
                fields.next();
            }
            let Some(path) = fields.next() else { break };
            statuses.insert(path.to_owned(), status.to_owned());
            if parts.len() >= 5 {
                result.raw.insert(
                    path.to_owned(),
                    RawMeta {
                        old_mode: parts[0].to_owned(),
                        new_mode: parts[1].to_owned(),
                        old_oid: parts[2].to_owned(),
                        new_oid: parts[3].to_owned(),
                        status: status.to_owned(),
                    },
                );
            }
            continue;
        }
        let mut columns = field.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) =
            (columns.next(), columns.next(), columns.next())
        else {
            continue;
        };
        let (Some(added), Some(removed)) = (count(added), count(removed)) else {
            continue;
        };
        let previous = if path.is_empty() {
            fields.next().map(str::to_owned)
        } else {
            None
        };
        let path = if path.is_empty() {
            match fields.next() {
                Some(path) => path.to_owned(),
                None => break,
            }
        } else {
            path.to_owned()
        };
        // Symlinks and gitlinks hold paths and commit ids whatever their name.
        let links_only = result.raw.get(&path).is_some_and(|meta| {
            [&meta.old_mode, &meta.new_mode]
                .iter()
                .all(|mode| matches!(mode.as_str(), "120000" | "160000" | "000000"))
        });
        let binary = added.is_none() || (!links_only && is_binary_format(&path));
        if binary {
            result.binary.insert(path.clone());
        }
        result.files.push(Stat {
            status: statuses.get(&path).cloned(),
            previous_path: previous,
            additions: if binary { 0 } else { added.unwrap_or(0) },
            deletions: if binary { 0 } else { removed.unwrap_or(0) },
            path,
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_with_spaces_is_kept_whole() {
        let record = "1 .M N... 100644 100644 100644 aaa bbb a  b.txt";
        assert_eq!(porcelain_path(record), Some("a  b.txt"));
    }
}
