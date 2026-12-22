//! `filesystem.browse`, the folder picker: `WorkspaceEntries.browse`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::strings::js_trim;
use talia_prims::Clock;
use talia_prims::collate::locale_compare_numeric;
use tokio::sync::Semaphore;

use crate::errno::{NodeError, defect, lossy};
use crate::host::{expand_home, is_explicit_relative, is_windows_absolute};
use crate::node_path;
use crate::read::joined;

/// A link to an unresponsive network share must not hold up the entries beside
/// it.
const LINK_TIMEOUT: Duration = Duration::from_secs(1);
/// A `stat` that timed out cannot be stopped, so only this many wait at once.
pub(crate) const PENDING_LINKS: usize = 2;

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub partial: String,
    pub cwd: Option<String>,
}

#[derive(Debug)]
pub(crate) enum BrowseError {
    WindowsPath,
    CurrentProjectRequired,
    ReadDirectory { parent: String, error: NodeError },
}

impl BrowseError {
    /// `FilesystemBrowseError`.
    pub(crate) fn wire(self, request: &Request) -> Value {
        let partial = &request.partial;
        let from = request
            .cwd
            .as_ref()
            .map(|cwd| format!(" from '{cwd}'"))
            .unwrap_or_default();
        let mut fields = Map::new();
        fields.insert("_tag".to_owned(), "FilesystemBrowseError".into());
        fields.insert("partialPath".to_owned(), partial.as_str().into());
        if let Some(cwd) = &request.cwd {
            fields.insert("cwd".to_owned(), cwd.as_str().into());
        }
        let cause = match self {
            Self::WindowsPath => {
                fields.insert("failure".to_owned(), "windows_path_unsupported".into());
                fields.insert("platform".to_owned(), "linux".into());
                defect(
                    "WorkspaceEntriesWindowsPathUnsupportedError",
                    &format!(
                        "Windows-style workspace path '{partial}' is not supported on 'linux'{from}."
                    ),
                    None,
                )
            }
            Self::CurrentProjectRequired => {
                fields.insert("failure".to_owned(), "current_project_required".into());
                defect(
                    "WorkspaceEntriesCurrentProjectRequiredError",
                    &format!(
                        "A current project is required to browse relative workspace path '{partial}'."
                    ),
                    None,
                )
            }
            Self::ReadDirectory { parent, error } => {
                fields.insert("failure".to_owned(), "read_directory_failed".into());
                fields.insert("parentPath".to_owned(), parent.as_str().into());
                if error.is_missing() {
                    fields.insert("pathMissing".to_owned(), true.into());
                }
                defect(
                    "WorkspaceEntriesReadDirectoryError",
                    &format!(
                        "Failed to read workspace directory '{parent}' while browsing '{partial}'{from}."
                    ),
                    Some(error.defect()),
                )
            }
        };
        fields.insert(
            "message".to_owned(),
            format!("Failed to browse filesystem path '{partial}'{from}.").into(),
        );
        fields.insert("cause".to_owned(), cause);
        Value::Object(fields)
    }
}

/// What the request's path names, absolute.
fn target(request: &Request, home: &str, process_cwd: &str) -> Result<String, BrowseError> {
    if is_windows_absolute(&request.partial) {
        return Err(BrowseError::WindowsPath);
    }
    if !is_explicit_relative(&request.partial) {
        return Ok(node_path::resolve(
            process_cwd,
            &expand_home(&request.partial, home),
        ));
    }
    let Some(cwd) = &request.cwd else {
        return Err(BrowseError::CurrentProjectRequired);
    };
    let cwd = node_path::resolve(process_cwd, &expand_home(cwd, home));
    Ok(node_path::resolve(&cwd, &request.partial))
}

struct Entry {
    name: String,
    path: String,
}

struct Listing {
    parent: String,
    folders: Vec<Entry>,
    /// Links whose name fits; which of them lead to folders is still to ask.
    links: Vec<Entry>,
}

fn ends_in_whitespace(name: &str) -> bool {
    name.chars()
        .next_back()
        .is_some_and(|last| js_trim(last.encode_utf8(&mut [0; 4])).is_empty())
}

/// Blocks.
fn list(request: &Request, home: &str, process_cwd: &str) -> Result<Listing, BrowseError> {
    let resolved = target(request, home, process_cwd)?;
    let whole = request.partial.ends_with(['/', '\\']) || request.partial == "~";
    let (parent, prefix) = if whole {
        (resolved.clone(), "")
    } else {
        (
            node_path::dirname(&resolved).to_owned(),
            node_path::basename(&resolved),
        )
    };
    let show_hidden = whole || prefix.starts_with('.');
    let prefix = prefix.to_lowercase();

    let found = std::fs::read_dir(&parent).and_then(|entries| {
        entries
            .map(|entry| {
                let entry = entry?;
                Ok((entry.file_name(), entry.file_type()?))
            })
            .collect::<std::io::Result<Vec<_>>>()
    });
    let mut found = match found {
        Ok(found) => found,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Vec::new(),
        Err(error) => {
            let error = NodeError::new(&error, "scandir", &parent);
            return Err(BrowseError::ReadDirectory { parent, error });
        }
    };
    // Node's `readdir` answers in byte order.
    found.sort_by(|left, right| left.0.cmp(&right.0));

    let mut folders = Vec::new();
    let mut links = Vec::new();
    for (name, kind) in found {
        if !kind.is_dir() && !kind.is_symlink() {
            continue;
        }
        let name = lossy(name.as_ref());
        // A project's folder is trimmed on decode, so a trailing space would
        // add another path.
        if !name.to_lowercase().starts_with(&prefix)
            || (!show_hidden && name.starts_with('.'))
            || ends_in_whitespace(&name)
        {
            continue;
        }
        let path = node_path::join(&parent, &name);
        let entry = Entry { name, path };
        if kind.is_dir() {
            folders.push(entry);
        } else {
            links.push(entry);
        }
    }
    Ok(Listing {
        parent,
        folders,
        links,
    })
}

/// What `browse` needs of the server.
pub(crate) struct Browser {
    pub clock: Arc<dyn Clock>,
    pub home: String,
    pub process_cwd: String,
    pub links: Arc<Semaphore>,
}

impl Browser {
    /// The entry when its link leads to a folder and answers in time.
    async fn follow(&self, entry: Entry) -> Option<Entry> {
        let permit = Arc::clone(&self.links).try_acquire_owned().ok()?;
        let path = entry.path.clone();
        let stat = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            std::fs::metadata(path).is_ok_and(|found| found.is_dir())
        });
        let folder = talia_prims::clock::timeout(self.clock.as_ref(), LINK_TIMEOUT, stat).await?;
        joined(folder).then_some(entry)
    }
}

pub(crate) async fn browse(browser: Browser, request: Request) -> Result<Value, BrowseError> {
    let (home, process_cwd) = (browser.home.clone(), browser.process_cwd.clone());
    let listing = tokio::task::spawn_blocking(move || list(&request, &home, &process_cwd));
    let Listing {
        parent,
        mut folders,
        links,
    } = joined(listing.await)?;

    let mut links = links.into_iter();
    while let Some(first) = links.next() {
        let second = links.next();
        let (first, second) = tokio::join!(browser.follow(first), async {
            browser.follow(second?).await
        });
        folders.extend(first);
        folders.extend(second);
    }
    folders.sort_by(|left, right| locale_compare_numeric(&left.name, &right.name));
    let entries: Vec<Value> = folders
        .into_iter()
        .map(|entry| json!({ "name": entry.name, "fullPath": entry.path }))
        .collect();
    Ok(json!({ "parentPath": parent, "entries": entries }))
}
