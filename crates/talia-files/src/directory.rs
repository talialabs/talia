//! `projects.listEntries` of one folder, as `WorkspaceEntries.list` answers
//! it: the folder's own entries, with those git ignores marked.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use talia_git::{Done, Invoke};

use crate::entries_errors::{EntriesError, ReadDirectory};
use crate::errno::{NodeError, defect, lossy, native_realpath};
use crate::git::Git;
use crate::host::is_network_path;
use crate::node_path;
use crate::search::{Entry, Kind, blocking};
use crate::workspace_paths::within_root;

const OPERATION: &str = "WorkspaceEntries.list";
const IGNORE_CHECK_CHUNK: usize = 1_000;
/// Fewer plain files than this are not worth asking the index about first.
const MIN_FILES_FOR_TRACKED_LOOKUP: usize = 100;
const PATHSPEC_BATCH_LENGTH: usize = 16_000;
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_OUTPUT: usize = 16 * 1024 * 1024;

struct Folder {
    entries: Vec<Entry>,
    /// Git refuses to classify paths beyond a symbolic link.
    through_symlink: bool,
    nested_git_roots: Vec<String>,
}

fn is_same_or_inside(parent: &str, child: &str) -> bool {
    let relative = node_path::relative(parent, child);
    relative != ".." && !relative.starts_with("../")
}

fn has_git_part(path: &str) -> bool {
    path.split('/').any(|part| part == ".git")
}

/// Why a folder could not be read, as the `cause` of the error.
fn node(error: &NodeError) -> Value {
    error.defect()
}

fn real(path: &str) -> Result<String, Value> {
    native_realpath(path).map_err(|error| node(&error))
}

/// Reads the folder at `relative` below `root_as_named`.
fn read(root_as_named: &str, absolute: &str, relative: &str) -> Result<Folder, Value> {
    let root = real(root_as_named)?;
    // Links may lead out of the root, but not onto a share.
    let is_listable = |resolved: &str| {
        if is_same_or_inside(&root, resolved) {
            !has_git_part(&node_path::relative(&root, resolved))
        } else {
            !is_network_path(resolved) && !has_git_part(resolved)
        }
    };
    let directory = real(absolute)?;
    if !is_listable(&directory) || has_git_part(relative) {
        return Err(defect(
            "Error",
            "Directory must not be a network share or inside .git.",
            None,
        ));
    }
    let scandir = |error| node(&NodeError::new(&error, "scandir", &directory));
    let mut children = std::fs::read_dir(&directory)
        .map_err(scandir)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(scandir)?;
    children.sort_by_key(std::fs::DirEntry::file_name);

    // The folders on the way here, so that a link back up cannot be followed
    // round and round.
    let mut visited: Option<Vec<String>> = None;
    let mut entries = Vec::new();
    for child in &children {
        let name = lossy(child.file_name().as_ref());
        if name == ".git" {
            continue;
        }
        let Ok(kind) = child.file_type() else {
            continue;
        };
        let kind = if kind.is_dir() {
            Kind::Directory
        } else if kind.is_file() {
            Kind::File
        } else if kind.is_symlink() {
            let link = node_path::join(&directory, &name);
            let Ok(resolved) = native_realpath(&link) else {
                continue;
            };
            if !is_listable(&resolved) {
                continue;
            }
            let Ok(target) = std::fs::metadata(&resolved) else {
                continue;
            };
            if target.is_file() {
                Kind::File
            } else if !target.is_dir() {
                continue;
            } else {
                let folders = match &visited {
                    Some(folders) => folders,
                    None => {
                        let mut folders = vec![root.clone()];
                        let mut current = root_as_named.to_owned();
                        for segment in relative.split('/').filter(|s| !s.is_empty()) {
                            current = node_path::join(&current, segment);
                            folders.push(real(&current)?);
                        }
                        visited.insert(folders)
                    }
                };
                if folders
                    .iter()
                    .any(|folder| is_same_or_inside(&resolved, folder))
                {
                    continue;
                }
                Kind::Directory
            }
        } else {
            continue;
        };
        let path = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        entries.push(Entry { path, kind });
    }

    let segments: Vec<&str> = relative.split('/').filter(|s| !s.is_empty()).collect();
    let nested_git_roots = (1..=segments.len())
        .map(|depth| segments[..depth].join("/"))
        .filter(|candidate| {
            let dot_git = node_path::join(root_as_named, &format!("{candidate}/.git"));
            Path::new(&dot_git).symlink_metadata().is_ok()
        })
        .collect();
    Ok(Folder {
        entries,
        through_symlink: node_path::relative(&root, &directory) != relative,
        nested_git_roots,
    })
}

fn is_glob_path(path: &str) -> bool {
    path.contains(['*', '?', '[', '\\'])
}

/// The repository git is asked in: the workspace, or a nested clone in it.
struct Repository<'a> {
    git: &'a Git,
    workspace: &'a str,
    root: String,
    prefix: String,
}

impl Repository<'_> {
    fn cwd(&self) -> String {
        node_path::join(self.workspace, &self.root)
    }

    /// `path`, from this repository.
    fn within<'p>(&self, path: &'p str) -> &'p str {
        path.get(self.prefix.len()..).unwrap_or_default()
    }

    async fn run(&self, args: Vec<OsString>, stdin: Option<&[u8]>) -> Option<Done> {
        let cwd = self.cwd();
        let mut invoke = Invoke::new(OPERATION, cwd.as_ref(), args)
            .allow_failure()
            .timeout(TIMEOUT)
            .max_output(MAX_OUTPUT);
        if let Some(input) = stdin {
            invoke = invoke.stdin(input);
        }
        self.git.attempt(invoke).await
    }

    async fn check_ignore(&self, paths: &[&str]) -> Option<Done> {
        // stdin avoids argument limits, and `./` a leading `:`.
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(b"./");
            input.extend_from_slice(self.within(path).as_bytes());
            input.push(0);
        }
        let args = [
            "-c",
            "core.fsmonitor=false",
            "check-ignore",
            "-z",
            "--stdin",
        ];
        self.run(args.map(OsString::from).to_vec(), Some(&input))
            .await
    }

    /// The paths of `entries` without a glob character that git ignores.
    async fn ignored_plain(
        &self,
        entries: &[Entry],
        folder: &str,
        through_symlink: bool,
        ignored: &mut HashSet<String>,
    ) {
        let plain: Vec<&Entry> = entries.iter().filter(|e| !is_glob_path(&e.path)).collect();
        let files = plain.iter().filter(|e| e.kind == Kind::File).count();
        let mut paths: Vec<&str> = plain.iter().map(|e| e.path.as_str()).collect();
        // check-ignore scans the index per path; one glob lists the tracked
        // files of the folder, which it need not be asked about.
        if !through_symlink && files >= MIN_FILES_FOR_TRACKED_LOOKUP {
            let pathspec = if folder.is_empty() {
                ":(glob)*".to_owned()
            } else {
                format!(":(glob){folder}/*")
            };
            let cwd = self.cwd();
            let args = [
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "-z",
                "--cached",
                "--",
                &pathspec,
            ];
            let invoke = Invoke::new(OPERATION, cwd.as_ref(), args)
                .allow_failure()
                .timeout(TIMEOUT)
                .max_output(1024 * 1024)
                .fail_over_limit();
            if let Some(done) = self.git.attempt(invoke).await
                && done.exit_code == 0
                && !done.stdout_invalid_utf8
            {
                let tracked: HashSet<&str> = done.stdout.split('\0').collect();
                paths.retain(|path| !tracked.contains(self.within(path)));
            }
        }
        for chunk in paths.chunks(IGNORE_CHECK_CHUNK) {
            let Some(done) = self.check_ignore(chunk).await else {
                break;
            };
            if done.exit_code != 0 && done.exit_code != 1 {
                break;
            }
            ignored.extend(
                done.stdout.split('\0').map(|path| {
                    format!("{}{}", self.prefix, path.strip_prefix("./").unwrap_or(path))
                }),
            );
        }
    }

    /// The same for paths with a glob character, which `check-ignore` would
    /// read as a pattern when it looks for tracked files. `status` takes them
    /// literally.
    async fn ignored_globs(&self, entries: &[Entry], ignored: &mut HashSet<String>) {
        // Pathspecs go in arguments, so they are asked in batches.
        let mut batches: Vec<Vec<&str>> = Vec::new();
        let mut length = usize::MAX / 2;
        for entry in entries.iter().filter(|e| is_glob_path(&e.path)) {
            let path = self.within(&entry.path);
            let units = path.encode_utf16().count();
            if length + units > PATHSPEC_BATCH_LENGTH {
                batches.push(Vec::new());
                length = 0;
            }
            if let Some(batch) = batches.last_mut() {
                batch.push(path);
            }
            length += units + 1;
        }
        if batches.is_empty() {
            return;
        }
        // status prints paths from the repository's root, while pathspecs are
        // read from the folder git runs in.
        let prefix = ["rev-parse", "--show-prefix"].map(OsString::from).to_vec();
        let Some(prefix) = self.run(prefix, None).await.filter(|d| d.exit_code == 0) else {
            return;
        };
        let prefix = prefix.stdout.strip_suffix('\n').unwrap_or(&prefix.stdout);
        let listed = format!("!! {prefix}");
        for batch in batches {
            let mut args: Vec<OsString> = [
                "--no-optional-locks",
                "--literal-pathspecs",
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                // `matching` reports a folder only when a rule matches it.
                "--ignored=matching",
                "--untracked-files=normal",
                "--",
            ]
            .map(OsString::from)
            .to_vec();
            args.extend(batch.iter().map(OsString::from));
            // A cut-off answer cannot say which paths are missing from it.
            let Some(done) = self
                .run(args, None)
                .await
                .filter(|d| d.exit_code == 0 && !d.stdout_truncated)
            else {
                continue;
            };
            let matched: HashSet<&str> = done
                .stdout
                .split('\0')
                .filter_map(|record| record.strip_prefix(&listed))
                .collect();
            for path in batch {
                // A matching folder must be the entry itself or a parent.
                let hit = matched.contains(path)
                    || matched.contains(format!("{path}/").as_str())
                    || path
                        .match_indices('/')
                        .any(|(slash, _)| matched.contains(&path[..=slash]));
                if hit {
                    ignored.insert(format!("{}{path}", self.prefix));
                }
            }
        }
    }
}

fn answer(entries: &[Entry], ignored: impl Fn(&Entry) -> bool) -> Value {
    let entries: Vec<Value> = entries.iter().map(|e| e.wire(ignored(e))).collect();
    serde_json::json!({ "entries": entries, "truncated": false })
}

/// The listing of `path` in the workspace at `root`.
pub(crate) async fn list(
    git: &Git,
    process_cwd: &str,
    root: String,
    path: String,
) -> Result<Value, EntriesError> {
    let parent = node_path::resolve(&root, &path);
    let failed = |cause: Value| {
        EntriesError::ReadDirectory(Box::new(ReadDirectory {
            cwd: root.clone(),
            partial: path.clone(),
            parent: parent.clone(),
            cause,
        }))
    };
    let (absolute, relative) = if path.is_empty() {
        (root.clone(), String::new())
    } else {
        let within = within_root(&root, &path, process_cwd).ok_or_else(|| {
            failed(defect(
                "WorkspacePathOutsideRootError",
                &format!("Workspace file path must be relative to the project root: {path}"),
                None,
            ))
        })?;
        (within.absolute, within.relative)
    };
    let folder = {
        let (root, relative) = (root.clone(), relative.clone());
        blocking(move || read(&root, &absolute, &relative))
            .await
            .map_err(failed)?
    };

    let mut repository = Repository {
        git,
        workspace: &root,
        root: String::new(),
        prefix: String::new(),
    };
    // Git refuses paths inside a submodule (128) but answers for nested clones.
    for nested in &folder.nested_git_roots {
        let probe = format!("{nested}/.git");
        if repository
            .check_ignore(&[&probe])
            .await
            .is_none_or(|done| done.exit_code != 128)
        {
            continue;
        }
        repository.root = nested.clone();
        repository.prefix = format!("{nested}/");
    }
    let directory = repository.within(&relative).to_owned();
    // An ignored folder is checked once: exit 0 means nothing tracked is in
    // it. Links and glob characters still need a look at each child.
    if folder.entries.len() > IGNORE_CHECK_CHUNK
        && !directory.is_empty()
        && !folder.through_symlink
        && !is_glob_path(&directory)
        && repository
            .check_ignore(&[&relative])
            .await
            .is_some_and(|done| done.exit_code == 0)
    {
        return Ok(answer(&folder.entries, |_| true));
    }
    let mut ignored = HashSet::new();
    repository
        .ignored_plain(
            &folder.entries,
            &directory,
            folder.through_symlink,
            &mut ignored,
        )
        .await;
    repository
        .ignored_globs(&folder.entries, &mut ignored)
        .await;
    Ok(answer(&folder.entries, |entry| {
        ignored.contains(&entry.path)
    }))
}
