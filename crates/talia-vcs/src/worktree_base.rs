//! A new worktree as the server's features make one (`GitManager.createWorktree`):
//! git's part, then the base of its new branch told to the host
//! (`shareBranchBase`), since `gh pr create` run in the checkout takes it from
//! there.

use std::path::Path;

use talia_git::{GitDriver, NewWorktree, Worktree, WorktreeProgress, WorktreeSettings};

use crate::provider::recognize_remote;

pub(crate) async fn create_worktree(
    git: &GitDriver,
    request: &NewWorktree,
    settings: &WorktreeSettings,
    progress: Option<&WorktreeProgress>,
) -> talia_git::Result<Worktree> {
    let made = git.create_worktree(request, settings, progress).await?;
    let given = |name: &Option<String>| name.clone().filter(|name| !name.is_empty());
    if let (Some(branch), Some(_)) = (given(&request.new_ref_name), given(&request.base_ref_name))
        && on_github(git, &request.cwd).await
    {
        git.share_branch_base_with_gh(&request.cwd, &branch).await;
    }
    Ok(made)
}

/// Whether GitHub is the forge of the repository: that of `origin`, else of the
/// first remote of a known forge (`selectProviderContext`).
async fn on_github(git: &GitDriver, cwd: &Path) -> bool {
    let Ok(remotes) = git.list_remotes(cwd).await else {
        return false;
    };
    let known: Vec<(&str, String)> = remotes
        .iter()
        .filter_map(|remote| {
            let forge = recognize_remote(&remote.url)?;
            Some((remote.name.as_str(), forge.kind.to_string()))
        })
        .collect();
    let chosen = known
        .iter()
        .find(|(name, _)| *name == "origin")
        .or_else(|| known.iter().find(|(_, kind)| kind != "unknown"))
        .or_else(|| known.first());
    chosen.is_some_and(|(_, kind)| kind == "github")
}
