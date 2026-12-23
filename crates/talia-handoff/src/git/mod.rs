//! The Git side of a move (`HandoffGit.ts`). [`pack`] reads a checkout into a
//! bundle and leaves it as it was; [`apply`] puts a bundle of the other machine
//! into a new worktree. No hook of either repository runs.

mod apply;
mod checkout_modules;
mod filters;
mod lfs;
mod modules;
mod pack;
mod run;
#[cfg(test)]
mod tests;

use std::path::Path;

use talia_model::Thread;

pub(crate) use apply::{Applied, ApplyRequest};
pub(crate) use filters::notice;
pub(crate) use pack::PackRequest;

use crate::conversation::Subagents;
use crate::service::Moves;
use run::Repo;

/// Where the work of a subagent's own checkout arrives.
const MOVED_BRANCH_PREFIX: &str = "t3code/moved/";
/// The most one bundle carries.
const MAX_BUNDLE_BYTES: u64 = 50 * 1024 * 1024;

/// The refs a move holds while it packs or applies.
fn temporary_ref(handoff_id: &str, name: &str) -> String {
    format!("refs/t3code/handoff/{handoff_id}/{name}")
}

/// Below the move's refs, a branch of the bundle that holds private work is
/// named by a ref, `private/<owner>/<name>.private/<branch as it arrives>`: a
/// receiver fetches only the refs it knows, so upstream's passes over these,
/// where it would refuse an argument it does not know or drop a field of the
/// bundle's.
const PRIVATE_REFS: &str = "private/";
/// Stands for a private repository that was named in a way this cannot read.
const UNNAMED_PRIVATE: &str = "unknown/unknown.private";

/// A branch to take along, from the checkout of a subagent or an earlier move.
pub(crate) struct Extra {
    pub cwd: Option<String>,
    pub branch: String,
}

/// A branch name there for a subagent's work, distinct per move and checkout.
fn moved_branch(handoff_id: &str, index: usize, from: Option<&str>) -> String {
    let mut slug = String::new();
    let plain = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-');
    let mut skipped = false;
    for ch in from.unwrap_or_default().chars() {
        if plain(ch) {
            if skipped {
                slug.push('-');
                skipped = false;
            }
            slug.push(ch);
        } else {
            skipped = true;
        }
    }
    if skipped {
        slug.push('-');
    }
    let slug: String = slug.trim_matches('-').chars().take(80).collect();
    let slug = if slug.is_empty() { "subagent" } else { &slug };
    let short = handoff_id.get(..8).unwrap_or(handoff_id);
    format!("{MOVED_BRANCH_PREFIX}{short}/{}-{slug}", index + 1)
}

impl Moves {
    fn repo(&self) -> Repo {
        Repo::new(self.git().clone())
    }

    /// Whether `cwd` is a Git checkout with a commit.
    pub async fn can_pack(&self, cwd: &str) -> bool {
        self.repo()
            .ok(Path::new(cwd), &["rev-parse", "--verify", "HEAD"])
            .await
    }

    /// The branches beside the thread's own: those an earlier move brought, and
    /// one for each checkout its subagents worked in.
    pub fn requested_branches(
        &self,
        thread: &Thread,
        subagents: &Subagents,
        handoff_id: &str,
        cwd: Option<&str>,
    ) -> Vec<Extra> {
        let moved = thread.moved_subagent_branches.iter().flatten().flatten();
        let mut requested: Vec<Extra> = moved
            .map(|branch| Extra {
                cwd: None,
                branch: branch.to_string(),
            })
            .collect();
        let mut seen: Vec<&str> = Vec::new();
        for child in subagents.listed.iter().rev() {
            let Some(own) = &child.thread else {
                continue;
            };
            let Some(path) = own.worktree_path.as_ref().map(|it| it.as_str()) else {
                continue;
            };
            if Some(path) == cwd || seen.contains(&path) {
                continue;
            }
            let from = own.branch.as_ref().map(|it| it.as_str());
            requested.push(Extra {
                cwd: Some(path.to_owned()),
                branch: moved_branch(handoff_id, seen.len(), from),
            });
            seen.push(path);
        }
        requested
    }
}
