//! The changed files of a work tree with their line counts, from what
//! `diff-index` counted and what `status` named. There can be 100,000 of them.

use std::collections::{HashMap, HashSet};

use talia_contracts_rpc::VcsStatusLocalResultWorkingTreeFilesItem;

use super::parse::Stat;

#[derive(Debug, Default)]
pub(super) struct ChangedFiles {
    /// In the order the panel lists them.
    pub files: Vec<VcsStatusLocalResultWorkingTreeFilesItem>,
    pub insertions: u64,
    pub deletions: u64,
    /// A skipped index refresh left a file looking changed.
    pub stale: bool,
}

/// `changed` is every path `status` named, `skipped` whether the index was
/// read without a refresh.
pub(super) fn changed_files(
    stats: Vec<Stat>,
    changed: &[String],
    statuses: &HashMap<String, &'static str>,
    skipped: bool,
) -> ChangedFiles {
    // Both are asked for every file, so neither is a list that is searched.
    let named: HashSet<&str> = changed.iter().map(String::as_str).collect();
    let mut places: HashMap<String, usize> = HashMap::with_capacity(stats.len());
    let mut stale = false;
    // In the order git first counted each file.
    let mut totals: Vec<(String, u64, u64)> = Vec::with_capacity(stats.len());
    for stat in stats {
        // A skipped refresh can leave a touched file looking changed.
        if skipped
            && stat.additions == 0
            && stat.deletions == 0
            && !named.contains(stat.path.as_str())
        {
            stale = true;
            continue;
        }
        match places.get(&stat.path) {
            Some(&at) => {
                totals[at].1 += stat.additions;
                totals[at].2 += stat.deletions;
            }
            None => {
                places.insert(stat.path.clone(), totals.len());
                totals.push((stat.path, stat.additions, stat.deletions));
            }
        }
    }
    let insertions = totals.iter().map(|t| t.1).sum();
    let deletions = totals.iter().map(|t| t.2).sum();

    let status_of = |path: &str| {
        let status = statuses.get(path)?;
        Some(Some((*status).to_owned()))
    };
    let file = |path: &str, insertions, deletions| VcsStatusLocalResultWorkingTreeFilesItem {
        path: path.to_owned(),
        insertions,
        deletions,
        status: status_of(path),
    };
    let mut files: Vec<VcsStatusLocalResultWorkingTreeFilesItem> = totals
        .iter()
        .map(|(path, insertions, deletions)| file(path, *insertions, *deletions))
        .collect();
    for path in changed {
        if !places.contains_key(path) {
            files.push(file(path, 0, 0));
        }
    }
    files.sort_by(|a, b| talia_prims::collate::locale_compare(&a.path, &b.path));
    ChangedFiles {
        files,
        insertions,
        deletions,
        stale,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn stat(path: String, additions: u64, deletions: u64) -> Stat {
        Stat {
            path,
            previous_path: None,
            status: None,
            additions,
            deletions,
        }
    }

    fn listed(found: &ChangedFiles) -> Vec<(&str, u64, u64)> {
        let files = found.files.iter();
        files
            .map(|file| (file.path.as_str(), file.insertions, file.deletions))
            .collect()
    }

    #[test]
    fn counted_files_come_once_and_named_ones_are_added() {
        let stats = vec![
            stat("b".into(), 1, 2),
            stat("a".into(), 3, 0),
            stat("b".into(), 4, 1),
            stat("touched".into(), 0, 0),
        ];
        let changed = ["C".to_owned(), "a".to_owned(), "b".to_owned()];
        let found = changed_files(stats.clone(), &changed, &HashMap::new(), true);
        assert_eq!(listed(&found), [("a", 3, 0), ("b", 5, 3), ("C", 0, 0)]);
        assert_eq!(
            (found.insertions, found.deletions, found.stale),
            (8, 3, true)
        );
        let found = changed_files(stats, &changed, &HashMap::new(), false);
        assert_eq!(found.files.len(), 4);
        assert!(!found.stale);
    }

    /// Searching a list for every file takes minutes here; once through takes
    /// about a second in a debug build, nearly all of it the sorting.
    #[test]
    fn a_hundred_thousand_changed_files_are_counted_in_one_pass() {
        let path = |number: u32| format!("folder/of/the/files/file-{number:06}.txt");
        let stats: Vec<Stat> = (0..100_000).map(|n| stat(path(n), 1, 0)).collect();
        let changed: Vec<String> = (0..100_000).map(path).collect();
        let started = Instant::now();
        let found = changed_files(stats, &changed, &HashMap::new(), true);
        let taken = started.elapsed();
        assert_eq!((found.files.len(), found.insertions), (100_000, 100_000));
        assert!(taken < Duration::from_secs(30), "took {taken:?}");
    }
}
