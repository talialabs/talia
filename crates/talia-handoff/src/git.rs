//! The Git side of a move (`HandoffGit.ts`). Packing and applying a checkout
//! are refused until they are built.

use std::path::{Path, PathBuf};

use talia_git::Invoke;
use talia_model::{ProjectId, Thread};

use crate::conversation::{Carried, Subagents};
use crate::receive::{Bundle, SubagentBranch};
use crate::refusal::Refusal;
use crate::service::Moves;

const NOT_BUILT: &str = "Moving a thread's checkout is not built yet.";

/// A branch to take along, from the checkout of a subagent or an earlier move.
pub(crate) struct Extra {
    pub cwd: Option<String>,
    pub branch: String,
}

pub(crate) struct PackRequest<'a> {
    pub thread: &'a Thread,
    pub cwd: &'a str,
    pub project_root: Option<&'a str>,
    pub handoff_id: &'a str,
    /// An earlier attempt sent an import.
    pub confirming: bool,
    pub extras: Vec<Extra>,
}

pub(crate) struct Package {
    pub bytes: Vec<u8>,
    pub branch: Option<String>,
    pub tip: String,
    pub snapshot: String,
    pub extras: Vec<Carried>,
    pub lfs: bool,
}

pub(crate) struct ApplyRequest<'a> {
    pub project_id: &'a ProjectId,
    pub repo_root: &'a str,
    pub handoff_id: &'a str,
    pub bundle_path: &'a PathBuf,
    pub bundle: &'a Bundle,
    pub extras: &'a [SubagentBranch],
    pub fenced: bool,
}

pub(crate) struct Applied {
    pub worktree_path: String,
    pub branch: Option<String>,
}

impl Moves {
    /// Whether `cwd` is a Git checkout with a commit.
    pub async fn can_pack(&self, cwd: &str) -> bool {
        let args = ["rev-parse", "--verify", "--quiet", "HEAD"];
        let invoke = Invoke::new("HandoffGit.canPack", Path::new(cwd), args).allow_failure();
        let done = self.git().run(invoke).await;
        done.is_ok_and(|done| done.exit_code == 0)
    }

    pub fn requested_branches(
        &self,
        _thread: &Thread,
        _subagents: &Subagents,
        _handoff_id: &str,
        _cwd: Option<&str>,
    ) -> Vec<Extra> {
        Vec::new()
    }

    pub async fn pack(&self, _request: PackRequest<'_>) -> Result<Package, Refusal> {
        Err(Refusal::refused(NOT_BUILT))
    }

    pub async fn apply(&self, _request: ApplyRequest<'_>) -> Result<Applied, Refusal> {
        Err(Refusal::refused(NOT_BUILT))
    }

    /// Takes back a checkout made for a thread that was not written.
    pub async fn unapply(&self, _applied: Applied) {}
}
