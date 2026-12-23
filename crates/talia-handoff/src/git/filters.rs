//! Files under a Git filter other than LFS, git-crypt for example. No filter
//! runs while a repository arrives, so they are checked out as Git stores them.
//! This keeps Git from taking them for changed ones, and names them for the
//! person. Upstream runs these filters.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_git::AsStored;

use super::modules::under;
use super::run::Repo;
use crate::refusal::Refusal;

/// Files the person is told by name.
const NAMED: usize = 5;
/// Older than the index by more than any file system's clock step: Git reads a
/// file again whose time is that of the index.
const OLDER: Duration = Duration::from_secs(10);

/// A file that arrived as Git stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Arrived {
    /// From the top of the thread's checkout.
    pub path: String,
    pub filter: String,
    pub in_submodule: bool,
}

/// What was checked out.
pub(super) struct CheckedOut<'a> {
    pub tree: &'a str,
    /// The commit the work is on, and the staged version when it is its own.
    pub tip: &'a str,
    pub staged: Option<&'a str>,
    /// The path of the submodule.
    pub prefix: &'a str,
}

type Entries = HashMap<Vec<u8>, (String, String)>;

/// Mode and object of every path of a tree.
async fn entries(repo: &Repo, top: &Path, tree: &str) -> Result<Entries, Refusal> {
    let args = ["ls-tree", "-r", "-z", "--full-tree", tree];
    let listed = repo.bytes(top, &args, None).await?;
    let entries = listed.split(|byte| *byte == 0).filter_map(|entry| {
        let tab = entry.iter().position(|byte| *byte == b'\t')?;
        let mut about = std::str::from_utf8(&entry[..tab]).ok()?.split(' ');
        let (mode, _, id) = (about.next()?, about.next()?, about.next()?);
        Some((entry[tab + 1..].to_vec(), (mode.to_owned(), id.to_owned())))
    });
    Ok(entries.collect())
}

/// The filters set up here that leave a file as Git stores it when it is
/// checked out: they only have a `clean`, or `cat` for the way back.
async fn without_effect(repo: &Repo, top: &Path) -> Result<HashSet<String>, Refusal> {
    let args = [
        "config",
        "--null",
        "--get-regexp",
        "^filter\\..+\\.(clean|smudge|process)$",
    ];
    let listed = repo.with_filters().answer(top, &args).await?;
    // The last value of a key counts.
    let mut commands: HashMap<(&str, &str), &str> = HashMap::new();
    for record in listed.stdout.split('\0') {
        let (key, value) = record.split_once('\n').unwrap_or((record, ""));
        let key = key.strip_prefix("filter.");
        if let Some((name, variable)) = key.and_then(|it| it.rsplit_once('.')) {
            commands.insert((name, variable), value.trim());
        }
    }
    let command = |name, variable| *commands.get(&(name, variable)).unwrap_or(&"");
    let names = commands.keys().map(|(name, _)| *name);
    let without = names.filter(|name| {
        command(name, "process").is_empty() && matches!(command(name, "smudge"), "" | "cat")
    });
    Ok(without.map(str::to_owned).collect())
}

/// The files of `entries` that a filter would have written otherwise.
async fn filtered(repo: &Repo, top: &Path, entries: &Entries) -> Result<Vec<AsStored>, Refusal> {
    let files = entries
        .iter()
        .filter(|(_, (mode, _))| mode.starts_with("100"));
    let mut input = Vec::new();
    for (path, _) in files {
        input.extend_from_slice(path);
        input.push(0);
    }
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let args = ["check-attr", "-z", "--stdin", "filter"];
    let answers = repo.bytes(top, &args, Some(&input)).await?;
    let answers: Vec<&[u8]> = answers.split(|byte| *byte == 0).collect();
    let mut found = Vec::new();
    for [path, _, filter] in answers.as_chunks().0 {
        // LFS has its own way (`lfs.rs`).
        if matches!(*filter, b"unspecified" | b"unset" | b"set" | b"lfs") {
            continue;
        }
        if let Some((mode, id)) = entries.get(*path) {
            found.push(AsStored {
                path: PathBuf::from(OsStr::from_bytes(path)),
                filter: String::from_utf8_lossy(filter).into_owned(),
                mode: mode.clone(),
                id: id.clone(),
                bytes_id: String::new(),
            });
        }
    }
    if !found.is_empty() {
        let without = without_effect(repo, top).await?;
        found.retain(|file| !without.contains(&file.filter));
        found.sort_by(|a, b| a.path.cmp(&b.path));
    }
    Ok(found)
}

/// A staged version besides those of the commit and of the working tree would
/// be lost, since the index has to hold what is in the folder.
async fn require_one_version(
    repo: &Repo,
    top: &Path,
    tip: &str,
    staged: &str,
    files: &[AsStored],
) -> Result<(), Refusal> {
    let before = entries(repo, top, tip).await?;
    let index = entries(repo, top, staged).await?;
    for file in files {
        let path = file.path.as_os_str().as_bytes();
        let held = index.get(path);
        let is_working = held.is_some_and(|(mode, id)| *mode == file.mode && *id == file.id);
        if held != before.get(path) && !is_working {
            return Err(Refusal::refused(format!(
                "{} is staged in another version than the one in its folder, and a move cannot carry both of a file with the Git filter {}. Stage it as it is or unstage it, then move again.",
                file.path.display(),
                file.filter
            )));
        }
    }
    Ok(())
}

/// Looks after the files under a filter in the checkout at `top`, made by
/// `repo` with every filter off. The index gets what is in the folder: checked
/// out again from there they are the files that were sent, and Git, which goes
/// by their time and size, does not run the filter on them. So a change to
/// such a file shows as staged.
pub(super) async fn settle(
    repo: &Repo,
    top: &Path,
    made: &CheckedOut<'_>,
) -> Result<Vec<Arrived>, Refusal> {
    let mut files = filtered(repo, top, &entries(repo, top, made.tree).await?).await?;
    if files.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(staged) = made.staged {
        require_one_version(repo, top, made.tip, staged, &files).await?;
    }
    for file in &files {
        let older = File::open(top.join(&file.path)).and_then(|open| {
            let modified = open.metadata()?.modified()?;
            open.set_modified(modified.checked_sub(OLDER).unwrap_or(modified))
        });
        older.map_err(|_| Refusal::refused("The files under a Git filter could not be read."))?;
    }
    let paths: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
    let ids = repo.object_ids(top, &paths).await?;
    for (file, id) in files.iter_mut().zip(ids) {
        file.bytes_id = id;
    }
    repo.index_as_stored(top, &files).await?;
    repo.list_as_stored(top, &files).await?;
    let arrived = files.into_iter().map(|file| Arrived {
        path: under(made.prefix, &file.path.to_string_lossy()),
        filter: file.filter,
        in_submodule: !made.prefix.is_empty(),
    });
    Ok(arrived.collect())
}

/// A name inside a sentence of Markdown.
fn quoted(name: &str) -> String {
    let plain = |ch: char| match ch {
        '`' => '\'',
        ch if ch.is_control() => ' ',
        ch => ch,
    };
    let name: String = name.chars().map(plain).collect();
    format!("`{}`", talia_prims::js::slice(&name, 0, Some(200)))
}

/// What the person reads in the moved thread about files that arrived as Git
/// stores them.
pub(crate) fn notice(files: &[Arrived]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let mut names: Vec<String> = files
        .iter()
        .take(NAMED)
        .map(|it| quoted(&it.path))
        .collect();
    if files.len() > NAMED {
        names.push(format!("{} more", files.len() - NAMED));
    }
    let names = match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    };
    let mut filters: Vec<String> = files.iter().map(|it| quoted(&it.filter)).collect();
    filters.sort();
    filters.dedup();
    filters.truncate(NAMED);
    let filters = filters.join(", ");
    let (subject, them, how) = match files.len() {
        1 => (
            "1 file is".to_owned(),
            "it",
            "delete the file and run `git checkout -- <file>`",
        ),
        count => (
            format!("{count} files are"),
            "them",
            "delete each file and run `git checkout -- <file>` for it",
        ),
    };
    let mut text = format!(
        "{subject} here as Git stores {them}, for example encrypted: {names}. Git filters ({filters}) do not run while a thread moves. To get {them} as before, set up the filter on this machine, {how}. Before that, do not edit, rename, unstage or commit {them} by hand: a change to {them} is staged on purpose."
    );
    if files.iter().any(|it| it.in_submodule) {
        text.push_str(" For a file of a submodule, run it in the folder of the submodule.");
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{Arrived, notice};

    fn arrived(path: &str) -> Arrived {
        Arrived {
            path: path.to_owned(),
            filter: "git-crypt".to_owned(),
            in_submodule: false,
        }
    }

    #[test]
    fn the_person_is_told_a_few_names_and_the_number() {
        assert_eq!(notice(&[]), None);
        assert_eq!(
            notice(&[arrived("a.env")]).unwrap(),
            "1 file is here as Git stores it, for example encrypted: `a.env`. Git filters (`git-crypt`) do not run while a thread moves. To get it as before, set up the filter on this machine, delete the file and run `git checkout -- <file>`. Before that, do not edit, rename, unstage or commit it by hand: a change to it is staged on purpose."
        );
        let mut many: Vec<_> = (1..=7).map(|n| arrived(&format!("{n}`\n.env"))).collect();
        many[6].in_submodule = true;
        assert_eq!(
            notice(&many).unwrap(),
            "7 files are here as Git stores them, for example encrypted: `1' .env`, `2' .env`, `3' .env`, `4' .env`, `5' .env` and 2 more. Git filters (`git-crypt`) do not run while a thread moves. To get them as before, set up the filter on this machine, delete each file and run `git checkout -- <file>` for it. Before that, do not edit, rename, unstage or commit them by hand: a change to them is staged on purpose. For a file of a submodule, run it in the folder of the submodule."
        );
    }
}
