//! Entries of a project as the requests answer them, made from what the
//! engine found.

use std::collections::HashMap;

use serde_json::{Map, Value};
use talia_prims::collate::locale_compare;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Directory,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Directory => "directory",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub path: String,
    pub kind: Kind,
}

impl Entry {
    pub(crate) fn wire(&self, ignored: bool) -> Value {
        let mut entry = Map::new();
        entry.insert("path".into(), self.path.clone().into());
        entry.insert("kind".into(), self.kind.name().into());
        if ignored {
            entry.insert("ignored".into(), true.into());
        }
        entry.into()
    }
}

#[derive(Debug)]
pub(crate) struct Listing {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

impl Listing {
    pub(crate) fn wire(&self) -> Value {
        let entries: Vec<Value> = self.entries.iter().map(|e| e.wire(false)).collect();
        serde_json::json!({ "entries": entries, "truncated": self.truncated })
    }
}

/// One result of the engine, with the folder's trailing `/` it may have.
#[derive(Clone, Debug)]
pub(crate) struct Hit {
    pub path: String,
    pub kind: Kind,
}

impl Hit {
    fn entry(&self) -> Option<Entry> {
        let path = self.path.strip_suffix('/').unwrap_or(&self.path);
        (!path.is_empty()).then(|| Entry {
            path: path.to_owned(),
            kind: self.kind,
        })
    }
}

/// A page of results and how many there are in all.
#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    pub items: Vec<Hit>,
    pub total_matched: usize,
    pub total_files: usize,
}

/// Whether the root folder, which is no entry, is among the hits.
fn root_count(page: &Page) -> usize {
    usize::from(
        page.items
            .iter()
            .any(|hit| hit.kind == Kind::Directory && hit.path.is_empty()),
    )
}

pub(crate) fn map_files(page: &Page, limit: usize, keep: impl Fn(&str) -> bool) -> Listing {
    // One entry past the limit is enough to report `truncated`.
    let mut entries: Vec<Entry> = page
        .items
        .iter()
        .filter_map(Hit::entry)
        .filter(|entry| keep(&entry.path))
        .take(limit.saturating_add(1))
        .collect();
    let truncated = entries.len() > limit || page.total_matched > page.items.len();
    entries.truncate(limit);
    Listing { entries, truncated }
}

pub(crate) fn map_directories(page: &Page, limit: usize) -> Listing {
    let mut entries: Vec<Entry> = page.items.iter().filter_map(Hit::entry).collect();
    entries.truncate(limit);
    Listing {
        entries,
        truncated: page.total_matched.saturating_sub(root_count(page)) > limit,
    }
}

pub(crate) fn map_mixed(page: &Page, limit: usize) -> Listing {
    let mut entries = Vec::new();
    for entry in page.items.iter().filter_map(Hit::entry) {
        entries.push(entry);
        if entries.len() >= limit {
            break;
        }
    }
    Listing {
        entries,
        truncated: page.total_matched.saturating_sub(root_count(page)) > limit,
    }
}

fn parent(path: &str) -> Option<&str> {
    path.rfind('/').map(|slash| &path[..slash])
}

/// Adds the folders above each entry that are not there, then sorts by path
/// as `localeCompare` does.
pub(crate) fn tree(entries: Vec<Entry>) -> Vec<Entry> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut all: Vec<Entry> = Vec::new();
    for entry in &entries {
        match at.get(&entry.path) {
            Some(&index) => all[index] = entry.clone(),
            None => {
                at.insert(entry.path.clone(), all.len());
                all.push(entry.clone());
            }
        }
    }
    let mut expanded = std::collections::HashSet::new();
    for entry in &entries {
        let mut above = parent(&entry.path);
        while let Some(path) = above
            && !path.is_empty()
            && expanded.insert(path)
        {
            if !at.contains_key(path) {
                at.insert(path.to_owned(), all.len());
                all.push(Entry {
                    path: path.to_owned(),
                    kind: Kind::Directory,
                });
            }
            above = parent(path);
        }
    }
    all.sort_by(|left, right| locale_compare(&left.path, &right.path));
    all
}
