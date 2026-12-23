//! The folders a thread works in besides its own
//! (`WorkspaceFolders.forThread`), which its agent is told about and granted.

use std::ffi::OsString;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use talia_kernel::{Cause, ThreadFolders, cause};
use talia_model::ProjectId;
use talia_provider::{Workspace, WorkspaceFolder};

use super::repositories::{is_repository, project_folders};
use super::{Folder, store};
use crate::feature::{Services, Shared};
use crate::records;
use crate::restore::real_location;

/// As many as Linux follows.
const MOST_LINKS: usize = 40;

fn nothing() -> Workspace {
    Workspace {
        folders: Vec::new(),
        extra_roots: Vec::new(),
        nested_roots: Vec::new(),
    }
}

impl Services {
    /// The tracked repositories someone checked out where the task folder
    /// would have put them, after it was made (`checkedOutSince`). Only those
    /// inside the thread's own folder count: they need no grant.
    async fn checked_out_since(
        &self,
        cwd: &str,
        folder: &Folder,
    ) -> Result<Vec<WorkspaceFolder>, Cause> {
        let project = records::project(&self.store, &folder.project_id).await;
        let Some(project) = project.map_err(cause)? else {
            return Ok(Vec::new());
        };
        let stored = records::tracked_folders(&self.store, &folder.project_id).await;
        let stored = stored.map_err(cause)?.unwrap_or_default();
        let recorded = |path: &str| {
            let mut all = folder.repositories.iter();
            all.any(|it| it.repository_path == path || it.worktree_path == path)
        };
        let cwd = real_location(Path::new(cwd)).await;
        let mut found = Vec::new();
        for tracked in project_folders(&project.workspace_root, stored).await {
            let source = tracked.path.as_str();
            if recorded(source) || !Path::new(source).starts_with(&folder.anchor) {
                continue;
            }
            let checkout = folder.mapped(source);
            if recorded(&checkout) || !Path::new(&checkout).join(".git").exists() {
                continue;
            }
            let real = real_location(Path::new(&checkout)).await;
            if real != cwd && real.starts_with(&cwd) {
                found.push(WorkspaceFolder {
                    name: tracked.name.to_string(),
                    path: checkout,
                    is_git_repository: true,
                });
            }
        }
        Ok(found)
    }

    pub(crate) async fn folders_of_thread(
        &self,
        project_id: &str,
        worktree: Option<&str>,
    ) -> Result<Workspace, Cause> {
        let mut task_root = None;
        let (folders, own) = match worktree {
            // A task folder's worktrees stand in for the tracked folders: the
            // thread is told about only those, never the checkouts they were
            // made from. A plain worktree has none.
            Some(worktree) => {
                let found = store::find_containing(&self.store, worktree).await;
                let Some(found) = found.map_err(cause)? else {
                    return Ok(nothing());
                };
                let since = self.checked_out_since(worktree, &found).await?;
                task_root = Some(real_location(Path::new(&found.root)).await);
                let checkouts = found.repositories.into_iter();
                let mut folders: Vec<_> = checkouts
                    .map(|it| WorkspaceFolder {
                        name: it.name,
                        path: it.worktree_path,
                        is_git_repository: true,
                    })
                    .collect();
                folders.extend(since);
                (folders, worktree.to_owned())
            }
            None => {
                let project = records::project(&self.store, project_id).await;
                let Some(project) = project.map_err(cause)? else {
                    return Ok(nothing());
                };
                let stored = records::tracked_folders(&self.store, project_id).await;
                let stored = stored.map_err(cause)?.unwrap_or_default();
                let tracked = project_folders(&project.workspace_root, stored).await;
                let folders: Vec<_> = tracked
                    .into_iter()
                    .filter(|it| Path::new(it.path.as_str()).is_dir())
                    .map(|it| WorkspaceFolder {
                        name: it.name.to_string(),
                        is_git_repository: is_repository(Path::new(it.path.as_str())),
                        path: it.path.to_string(),
                    })
                    .collect();
                (folders, project.workspace_root)
            }
        };
        let own = real_location(Path::new(&own)).await;
        let found = tokio::task::spawn_blocking(move || {
            let roots = roots_of(&own, task_root.as_deref(), &folders);
            (folders, roots)
        });
        let (folders, (extra_roots, nested_roots)) = found.await.map_err(cause)?;
        Ok(Workspace {
            folders,
            extra_roots,
            nested_roots,
        })
    }
}

/// Where a path leads and the links on the way there, each where it lies.
struct Way {
    end: PathBuf,
    links: Vec<PathBuf>,
}

/// `None` when the links never end. A part that is not there is taken as it is
/// written. One look: asked twice, a folder that something swaps meanwhile
/// could answer with one link and lead elsewhere.
fn way(path: &Path) -> Option<Way> {
    fn parts(path: &Path) -> impl Iterator<Item = OsString> {
        let parts = path.components().rev();
        parts.map(|part| part.as_os_str().to_owned())
    }
    let mut ahead: Vec<OsString> = parts(path).collect();
    let mut at = PathBuf::new();
    let mut links = Vec::new();
    while let Some(part) = ahead.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        // The root takes the place of what came before it.
        let next = at.join(part);
        let Ok(target) = std::fs::read_link(&next) else {
            at = next;
            continue;
        };
        if links.len() == MOST_LINKS {
            return None;
        }
        links.push(next);
        ahead.extend(parts(&target));
    }
    Some(Way { end: at, links })
}

/// Device and inode.
fn identity(path: &Path) -> Option<(u64, u64)> {
    let found = std::fs::metadata(path).ok()?;
    Some((found.dev(), found.ino()))
}

/// A folder the agent may write to.
struct Place {
    path: PathBuf,
    identity: Option<(u64, u64)>,
}

impl Place {
    fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            identity: identity(path),
        }
    }

    /// By name, and by which folder each one above is: a Mac takes `Shop` for
    /// `shop`, and a bind mount gives a folder a second name.
    fn holds(&self, link: &Path) -> bool {
        let mut above = link.ancestors().skip(1);
        link.starts_with(&self.path)
            || self
                .identity
                .is_some_and(|own| above.any(|it| identity(it) == Some(own)))
    }
}

/// A folder outside the thread's own.
struct Outside<'a> {
    stored: &'a str,
    way: Way,
}

impl Outside<'_> {
    /// Whether whoever may write in `places` chooses where this folder leads.
    fn steered_from(&self, places: &[Place]) -> bool {
        let mut links = self.way.links.iter();
        links.any(|link| places.iter().any(|place| place.holds(link)))
    }
}

/// What the agent may write to besides its own folder, without asking: the
/// roots, and the folders inside one of them.
///
/// An agent can replace a folder where it may write with a link, to the home
/// folder, say. So a folder that is reached through a link lying in its own
/// folder, its task folder or another of these folders gives nothing; it stays
/// in the list, and the agent has to ask. Upstream grants the link's target.
fn roots_of(
    own: &Path,
    task_root: Option<&Path>,
    folders: &[WorkspaceFolder],
) -> (Vec<String>, Vec<String>) {
    let mut outside = Vec::new();
    for folder in folders {
        let stored = folder.path.as_str();
        if let Some(way) = way(Path::new(stored))
            && !way.end.starts_with(own)
        {
            outside.push(Outside { stored, way });
        }
    }
    let written = |folders: &[Outside<'_>], linked: bool| -> Vec<Place> {
        let folders = folders.iter();
        let folders = folders.filter(|it| linked || it.way.links.is_empty());
        let ends = folders.map(|it| it.way.end.as_path());
        let all = [own].into_iter().chain(task_root).chain(ends);
        all.map(Place::new).collect()
    };
    // First by the places no link leads to: a folder that now leads to a large
    // place must not make that place count against the others.
    let places = written(&outside, false);
    outside.retain(|it| !it.steered_from(&places));
    let places = written(&outside, true);
    outside.retain(|it| !it.steered_from(&places));

    let mut roots: Vec<String> = Vec::new();
    let mut nested: Vec<String> = Vec::new();
    for folder in &outside {
        let end = &folder.way.end;
        // One inside another is writable with it. Its own name is one the agent
        // could give a link during the session, and sandboxes follow it then.
        let mut others = outside.iter().map(|it| &it.way.end);
        let is_inside = others.any(|it| end != it && end.starts_with(it));
        let into = if is_inside { &mut nested } else { &mut roots };
        // Both spellings: agents are told the stored path, sandboxes check the
        // real one.
        for path in [folder.stored.to_owned(), end.to_string_lossy().into_owned()] {
            if !into.contains(&path) {
                into.push(path);
            }
        }
    }
    (roots, nested)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[tokio::test]
    async fn one_look_ends_where_two_did() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = std::fs::canonicalize(folder.path()).expect("it is there");
        std::fs::create_dir_all(root.join("deep/inner")).expect("folders");
        std::fs::create_dir(root.join("deep/lib")).expect("a folder");
        symlink("deep/inner", root.join("hop")).expect("a link");
        // `..` after a link leaves where the link leads, not where it lies.
        symlink("hop/../lib", root.join("back")).expect("a link");
        symlink(root.join("back"), root.join("chain")).expect("a link");
        for path in ["chain", "hop/not/there", "not/there", "deep/lib"] {
            let path = root.join(path);
            let end = way(&path).expect("an end").end;
            assert_eq!(end, real_location(&path).await, "{}", path.display());
        }
        let chain = way(&root.join("chain")).expect("an end");
        assert_eq!(chain.end, root.join("deep/lib"));
        let links = ["chain", "back", "hop"].map(|name| root.join(name));
        assert_eq!(chain.links, links);
    }

    #[test]
    fn links_without_an_end_grant_nothing() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path();
        symlink("one", root.join("two")).expect("a link");
        symlink("two", root.join("one")).expect("a link");
        assert!(way(&root.join("one/below")).is_none());
        let looping = WorkspaceFolder {
            name: "one".to_owned(),
            path: root.join("one").to_string_lossy().into_owned(),
            is_git_repository: false,
        };
        let roots = roots_of(&root.join("own"), None, &[looping]);
        assert_eq!(roots, (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_place_holds_what_lies_in_it_under_another_name() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path();
        std::fs::create_dir_all(root.join("shop/sub")).expect("folders");
        // Stands for a bind mount or a name in other letters.
        symlink("shop", root.join("alias")).expect("a link");
        let place = Place::new(&root.join("alias"));
        assert!(place.holds(&root.join("shop/sub/link")));
        assert!(!place.holds(&root.join("elsewhere/link")));
    }
}

#[async_trait]
impl ThreadFolders for Shared {
    async fn for_thread(
        &self,
        project_id: &ProjectId,
        worktree_path: Option<&str>,
    ) -> Result<Workspace, Cause> {
        let services = self.get();
        services
            .folders_of_thread(project_id.as_str(), worktree_path)
            .await
    }
}
