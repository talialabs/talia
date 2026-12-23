//! Files a moved thread brought that are in the checkout as Git stores them: no
//! filter ran while they arrived. Git's `clean` filter would turn such a file
//! into something else again, so Git may only see it with the filters off. The
//! worktree's own Git directory lists them; a file is on the list for as long
//! as nobody checked it out again or changed it.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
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

fn failed(top: &Path, error: &io::Error) -> GitCommandError {
    let detail = "The list of files that are as Git stores them could not be used.";
    GitCommandError {
        cause: Some(Box::new(("PlatformError", error.to_string()))),
        ..GitCommandError::new(OPERATION, "git", top, detail)
    }
}

impl GitDriver {
    async fn as_stored_list(&self, top: &Path) -> Result<PathBuf> {
        let args = ["rev-parse", "--absolute-git-dir"];
        let done = self.run(Invoke::new(OPERATION, top, args)).await?;
        Ok(Path::new(strip_newline(&done.stdout)).join(LIST))
    }

    /// The object of each file's bytes, or with `filtered` the object that
    /// `git add` would make of it. All of them must be there.
    pub async fn object_ids(
        &self,
        top: &Path,
        paths: &[&Path],
        filtered: bool,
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
            if !filtered {
                args.push("--no-filters".as_ref());
            }
            args.push("--".as_ref());
            args.extend(now.iter().map(|path| path.as_os_str()));
            let done = self.run(Invoke::new(OPERATION, top, args)).await?;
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
        let path = self.as_stored_list(top).await?;
        fs::write(path, list).map_err(|error| failed(top, &error).into())
    }

    /// The files of the checkout at `top` that still are as Git stores them.
    pub async fn as_stored(&self, top: &Path) -> Result<Vec<AsStored>> {
        let list = match fs::read(self.as_stored_list(top).await?) {
            Ok(list) => list,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(top, &error).into()),
        };
        let fields: Vec<&[u8]> = list.split(|byte| *byte == 0).collect();
        let listed = fields
            .as_chunks()
            .0
            .iter()
            .filter_map(|[record, filter]| AsStored::read(record, filter));
        let there = listed.filter(|file| {
            let found = fs::symlink_metadata(top.join(&file.path));
            found.is_ok_and(|found| found.is_file())
        });
        let mut files: Vec<AsStored> = there.collect();
        let paths: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
        let mut now = self.object_ids(top, &paths, false).await?.into_iter();
        files.retain(|file| now.next().as_ref() == Some(&file.bytes_id));
        Ok(files)
    }

    /// Sees to it that the index holds these files as they are, and that Git
    /// knows it without reading them: with a filter it would find them changed.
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
        let mut filters: Vec<&str> = files.iter().map(|file| file.filter.as_str()).collect();
        filters.sort_unstable();
        filters.dedup();
        let off = filters.iter().flat_map(|name| {
            ["clean=", "smudge=", "process=", "required=false"]
                .map(|variable| format!("filter.{name}.{variable}"))
        });
        for option in config.iter().cloned().chain(off) {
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
