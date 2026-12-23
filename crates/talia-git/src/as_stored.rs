//! Files a moved thread brought that are in the checkout as Git stores them: no
//! filter ran while they arrived. Git's `clean` filter would turn such a file
//! into something else again, so Git may only see it with the filters off. The
//! worktree's own Git directory lists them. A file is known by its bytes and not
//! by its name, which can change, and only for as long as it has those bytes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::driver::{GitDriver, strip_newline};
use crate::error::{GitCommandError, Result};
use crate::process::Env;
use crate::vcs::Invoke;

const OPERATION: &str = "GitVcsDriver.asStored";
/// In the Git directory of a worktree.
const LIST: &str = "talia-as-stored";
/// Bytes of file names in one command line.
const NAMES: usize = 32_000;

/// A file as Git stores it rather than as its filter would write it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsStored {
    /// From the top of the checkout.
    pub path: PathBuf,
    /// Git's name of the filter, `git-crypt` for example.
    pub filter: String,
    /// Of its entry in the index, `100644` for example.
    pub mode: String,
    /// The object it was checked out from.
    pub id: String,
    /// The object that its bytes would be if no filter and no conversion of
    /// line ends ran. Mostly the same as `id`.
    pub bytes_id: String,
}

impl AsStored {
    /// The entry of the index, as `ls-files --stage` writes it and
    /// `update-index --index-info` reads it.
    fn entry(&self) -> Vec<u8> {
        let mut entry = format!("{} {} 0\t", self.mode, self.id).into_bytes();
        entry.extend_from_slice(self.path.as_os_str().as_bytes());
        entry
    }

    fn read(record: &[u8], filter: &[u8]) -> Option<Self> {
        let tab = record.iter().position(|byte| *byte == b'\t')?;
        let about = std::str::from_utf8(&record[..tab]).ok()?;
        let mut about = about.split(' ').map(str::to_owned);
        Some(Self {
            bytes_id: about.next()?,
            mode: about.next()?,
            id: about.next()?,
            path: PathBuf::from(OsStr::from_bytes(&record[tab + 1..])),
            filter: String::from_utf8_lossy(filter).into_owned(),
        })
    }
}

/// The files a move brought to a checkout as Git stores them.
#[derive(Clone, Debug)]
pub struct AsStoredList {
    /// Of the checkout.
    pub top: PathBuf,
    arrived: Vec<AsStored>,
}

/// How `hash-object` is to read a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bytes {
    /// As they are.
    Raw,
    /// As they are, and the object is kept.
    Kept,
    /// Through the filters, as `git add` would.
    Filtered,
}

/// What `git add` takes, on standard input for `--pathspec-from-file=-` with
/// `--pathspec-file-nul`: the whole work tree but these files, which would go
/// through their filter once more. [`GitDriver::index_as_stored`] adds them.
pub fn all_but(files: &[AsStored]) -> Vec<u8> {
    let mut pathspecs = b":/\0".to_vec();
    for file in files {
        pathspecs.extend_from_slice(b":(top,exclude,literal)");
        pathspecs.extend_from_slice(file.path.as_os_str().as_bytes());
        pathspecs.push(0);
    }
    pathspecs
}

/// Entries of a configuration without the filters of these files.
pub(crate) fn filters_off(files: &[AsStored]) -> Vec<String> {
    let mut filters: Vec<&str> = files.iter().map(|file| file.filter.as_str()).collect();
    filters.sort_unstable();
    filters.dedup();
    let off = filters.iter().flat_map(|name| {
        ["clean=", "smudge=", "process=", "required=false"]
            .map(|variable| format!("filter.{name}.{variable}"))
    });
    off.collect()
}

/// Whether a regular file is at this path itself and not behind a link.
fn is_here(top: &Path, path: &Path) -> bool {
    let is_link = |folder: &Path| {
        let found = fs::symlink_metadata(top.join(folder));
        found.is_ok_and(|found| found.is_symlink())
    };
    let folders = path.ancestors().skip(1);
    fs::symlink_metadata(top.join(path)).is_ok_and(|found| found.is_file())
        && !folders
            .filter(|folder| !folder.as_os_str().is_empty())
            .any(is_link)
}

fn failed(top: &Path, error: &io::Error) -> GitCommandError {
    let detail = "The list of files that are as Git stores them could not be used.";
    GitCommandError {
        cause: Some(Box::new(("PlatformError", error.to_string()))),
        ..GitCommandError::new(OPERATION, "git", top, detail)
    }
}

impl GitDriver {
    /// The object of each file's bytes, without any filter. All of the files
    /// must be there.
    pub async fn object_ids(&self, top: &Path, paths: &[&Path]) -> Result<Vec<String>> {
        self.hashed(top, paths, Bytes::Raw, &Env::new()).await
    }

    /// The object that `git add` would make of each file.
    pub(crate) async fn filtered_ids(&self, top: &Path, paths: &[&Path]) -> Result<Vec<String>> {
        self.hashed(top, paths, Bytes::Filtered, &Env::new()).await
    }

    async fn hashed(
        &self,
        top: &Path,
        paths: &[&Path],
        bytes: Bytes,
        env: &Env,
    ) -> Result<Vec<String>> {
        let mut ids = Vec::with_capacity(paths.len());
        let mut rest = paths;
        while !rest.is_empty() {
            let mut length = 0;
            let fits = rest.iter().take_while(|path| {
                length += path.as_os_str().len() + 1;
                length <= NAMES
            });
            let (now, later) = rest.split_at(fits.count().max(1));
            rest = later;
            let mut args: Vec<&OsStr> = vec!["hash-object".as_ref()];
            if bytes == Bytes::Kept {
                args.push("-w".as_ref());
            }
            if bytes != Bytes::Filtered {
                args.push("--no-filters".as_ref());
            }
            args.push("--".as_ref());
            args.extend(now.iter().map(|path| path.as_os_str()));
            let done = self.run(Invoke::new(OPERATION, top, args).env(env)).await?;
            ids.extend(done.stdout.lines().map(str::to_owned));
        }
        Ok(ids)
    }

    /// Remembers which files of the checkout at `top` are as Git stores them.
    pub async fn list_as_stored(&self, top: &Path, files: &[AsStored]) -> Result<()> {
        let mut list = Vec::new();
        for file in files {
            list.extend_from_slice(file.bytes_id.as_bytes());
            list.push(b' ');
            list.extend_from_slice(&file.entry());
            list.push(0);
            list.extend_from_slice(file.filter.as_bytes());
            list.push(0);
        }
        let args = ["rev-parse", "--absolute-git-dir"];
        let done = self.run(Invoke::new(OPERATION, top, args)).await?;
        let path = Path::new(strip_newline(&done.stdout)).join(LIST);
        fs::write(path, list).map_err(|error| failed(top, &error).into())
    }

    /// The list of the checkout around `cwd`; `None` where no move brought such
    /// a file, as in almost every checkout.
    pub async fn as_stored_list(&self, cwd: &Path) -> Result<Option<AsStoredList>> {
        let both = ["rev-parse", "--show-toplevel", "--absolute-git-dir"];
        let done = self.run(Invoke::new(OPERATION, cwd, both).allow_failure());
        let done = done.await?;
        if done.exit_code != 0 {
            return Ok(None);
        }
        let said = strip_newline(&done.stdout);
        let (top, git_dir) = match said.split_once('\n') {
            Some((top, git_dir)) if !git_dir.contains('\n') => (top.to_owned(), git_dir.to_owned()),
            // A path holds a line break.
            _ => {
                let [top, git_dir] = [both[1], both[2]]
                    .map(|flag| self.run(Invoke::new(OPERATION, cwd, ["rev-parse", flag])));
                let line = |text: &str| strip_newline(text).to_owned();
                (line(&top.await?.stdout), line(&git_dir.await?.stdout))
            }
        };
        let top = PathBuf::from(top);
        let list = match fs::read(Path::new(&git_dir).join(LIST)) {
            Ok(list) => list,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(&top, &error).into()),
        };
        let fields: Vec<&[u8]> = list.split(|byte| *byte == 0).collect();
        let arrived = fields.as_chunks().0.iter();
        let arrived = arrived.filter_map(|[record, filter]| AsStored::read(record, filter));
        let arrived: Vec<AsStored> = arrived.collect();
        Ok((!arrived.is_empty()).then_some(AsStoredList { top, arrived }))
    }

    /// The files that still are as Git stores them, under whatever name, among
    /// those that `git add --all` would take into the index of `env`: what it
    /// holds and what no ignore rule covers, besides those of `forced`. Each
    /// has the object it came from and the mode that it has now.
    pub async fn as_stored(
        &self,
        list: &AsStoredList,
        env: &Env,
        forced: &[String],
    ) -> Result<Vec<AsStored>> {
        let top = &list.top;
        let mut listing = Vec::new();
        let mut sink = |chunk: &[u8]| listing.extend_from_slice(chunk);
        // `-t` tells an entry of the index from a file that is not in it.
        let args = [
            "ls-files",
            "-t",
            "-z",
            "--stage",
            "--others",
            "--exclude-standard",
        ];
        let listed = Invoke::new(OPERATION, top, args).env(env);
        self.run(listed.on_stdout(&mut sink)).await?;
        // With the mode in the index.
        let mut held: BTreeMap<&[u8], Option<&[u8]>> = BTreeMap::new();
        for record in listing.split(|byte| *byte == 0) {
            if let Some(path) = record.strip_prefix(b"? ") {
                held.entry(path).or_default();
            } else if let Some(tab) = record.iter().position(|byte| *byte == b'\t') {
                held.insert(&record[tab + 1..], record.get(2..8));
            }
        }
        for path in forced {
            held.entry(path.as_bytes()).or_default();
        }
        if held.is_empty() {
            return Ok(Vec::new());
        }

        let mut input = Vec::new();
        for path in held.keys() {
            input.extend_from_slice(path);
            input.push(0);
        }
        let mut answers = Vec::new();
        let mut sink = |chunk: &[u8]| answers.extend_from_slice(chunk);
        let args = ["check-attr", "-z", "--stdin", "filter"];
        let asked = Invoke::new(OPERATION, top, args).stdin(&input);
        self.run(asked.on_stdout(&mut sink)).await?;
        let answers: Vec<&[u8]> = answers.split(|byte| *byte == 0).collect();
        let mut arrived: HashMap<&str, Vec<&AsStored>> = HashMap::new();
        for file in &list.arrived {
            arrived.entry(&file.bytes_id).or_default().push(file);
        }
        let known: HashSet<&Path> = list.arrived.iter().map(|it| it.path.as_path()).collect();
        // An empty file with a new name says nothing about where it came from.
        let is_telling = |path: &Path| {
            known.contains(path) || fs::metadata(top.join(path)).is_ok_and(|it| it.len() > 0)
        };
        let under_filter: Vec<(&Path, &[u8])> = answers
            .as_chunks()
            .0
            .iter()
            .filter(|[_, _, filter]| {
                !matches!(*filter, b"unspecified" | b"unset" | b"set" | b"lfs")
            })
            .map(|[path, _, filter]| (Path::new(OsStr::from_bytes(path)), *filter))
            .filter(|(path, _)| is_here(top, path) && is_telling(path))
            .collect();
        let paths: Vec<&Path> = under_filter.iter().map(|(path, _)| *path).collect();
        let ids = self.object_ids(top, &paths).await?;

        let mut files = Vec::new();
        for ((path, filter), bytes_id) in under_filter.into_iter().zip(ids) {
            let Some(same) = arrived.get(bytes_id.as_str()) else {
                continue;
            };
            let same = same.iter().filter(|it| it.filter.as_bytes() == filter);
            let origins: HashSet<&str> = same.map(|it| it.id.as_str()).collect();
            let origins = Vec::from_iter(origins);
            let [id] = origins[..] else {
                let detail = format!(
                    "{} has the content of a file that came with a moved thread and is still as Git stores it, but not its Git filter. Its filter would run on it a second time. Give it its old name again, or check it out again once the filter is set up.",
                    path.display()
                );
                return Err(GitCommandError::new(OPERATION, "git add", top, detail).into());
            };
            files.push(AsStored {
                path: path.to_owned(),
                filter: String::from_utf8_lossy(filter).into_owned(),
                mode: String::new(),
                id: id.to_owned(),
                bytes_id,
            });
        }
        if files.is_empty() {
            return Ok(files);
        }
        // Git may have thrown the object away while no index held it.
        let whole = files.iter().filter(|file| file.id == file.bytes_id);
        let whole: Vec<&Path> = whole.map(|file| file.path.as_path()).collect();
        self.hashed(top, &whole, Bytes::Kept, env).await?;
        let args = ["config", "--type=bool", "--get", "core.fileMode"];
        let asked = Invoke::new(OPERATION, top, args).allow_failure();
        let modes_count = strip_newline(&self.run(asked).await?.stdout) != "false";
        for file in &mut files {
            let in_index = held
                .get(file.path.as_os_str().as_bytes())
                .copied()
                .flatten();
            let is_executable = if modes_count {
                let found = fs::metadata(top.join(&file.path));
                found.is_ok_and(|found| found.permissions().mode() & 0o100 != 0)
            } else {
                in_index == Some(b"100755".as_slice())
            };
            file.mode = if is_executable { "100755" } else { "100644" }.to_owned();
        }
        Ok(files)
    }

    /// Puts these files in the index as they are, new ones too, and lets Git
    /// know it without reading them: with a filter it would find them changed.
    /// `config` goes before each command, as `-c` options.
    pub async fn index_as_stored(
        &self,
        top: &Path,
        files: &[AsStored],
        env: &Env,
        config: &[String],
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut options: Vec<OsString> = Vec::new();
        for option in config.iter().cloned().chain(filters_off(files)) {
            options.extend(["-c".into(), option.into()]);
        }
        let command = |args: &[&str]| {
            let mut all = options.clone();
            all.extend(args.iter().map(OsString::from));
            all
        };

        let mut listing = Vec::new();
        let mut sink = |chunk: &[u8]| listing.extend_from_slice(chunk);
        let list = command(&["ls-files", "--stage", "-z", "--full-name"]);
        let list = Invoke::new(OPERATION, top, list).env(env);
        self.run(list.on_stdout(&mut sink)).await?;
        let held: HashMap<&[u8], &[u8]> = listing
            .split(|byte| *byte == 0)
            .filter_map(|entry| {
                let tab = entry.iter().position(|byte| *byte == b'\t')?;
                Some((&entry[tab + 1..], entry))
            })
            .collect();
        let mut records = Vec::new();
        for file in files {
            let entry = file.entry();
            if held.get(file.path.as_os_str().as_bytes()) != Some(&entry.as_slice()) {
                records.extend_from_slice(&entry);
                records.push(0);
            }
        }
        if !records.is_empty() {
            let put = command(&["update-index", "--replace", "-z", "--index-info"]);
            let put = Invoke::new(OPERATION, top, put).env(env);
            self.run(put.stdin(&records)).await?;
        }
        // It fails for files that did change.
        let refresh = command(&["update-index", "-q", "--refresh"]);
        let refresh = Invoke::new(OPERATION, top, refresh).env(env);
        self.run(refresh.allow_failure()).await?;
        Ok(())
    }
}
