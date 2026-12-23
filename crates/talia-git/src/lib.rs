//! Everything upstream's server does by running the `git` command, as a
//! library that knows nothing about threads or RPC.

mod actions;
mod as_stored;
mod cache;
mod change_requests;
mod checkout_cache;
mod checkpoints;
mod clone;
mod core;
mod diffs;
mod driver;
mod error;
mod git_text;
mod gitmodules;
mod naming;
mod patch_path;
mod paths;
mod process;
mod project_file;
mod pull;
mod refs;
mod review;
mod status;
mod text;
mod vcs;
mod version;
mod worktrees;

pub use actions::{
    ChangeRequestBase, CommitContext, CommitOptions, Committed, GitProgress, ProgressSink,
    Published, PushHooks, PushTarget, Pushed, PushedStatus, RangeContext, Refusal, Stage,
    is_private_name,
};
pub use as_stored::{AsStored, AsStoredList, all_but};
pub use change_requests::{Refresh, Refreshed};
pub use checkout_cache::{CheckoutCache, CheckoutCloner, native_cloner};
pub use checkpoints::{
    CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, CHECKPOINT_REFS_PREFIX, Capture, CheckpointDiff,
    CheckpointRange, DiffFormat, Restore, RestoredFiles, SavedFolder, SlowStaging, Submodules,
    begun_ref, checkpoint_ref, ignored_ref, is_rewound_ref, made_anew_ref, pre_rewind_ref,
    rewound_ref, turn_start_ref,
};
pub use diffs::{
    DiffFile, collapse_binary_format_patches, is_binary_format, is_git_import, parse_numstat,
};
pub use driver::{ConfiguredHook, GitDriver, Remote, Repository, WorkspaceFiles, resolve_path};
pub use error::{
    Error, ExitError, FailureKind, GitCommandError, GitFailureReason, Invocation, Result,
};
pub use gitmodules::gitmodules_paths;
pub use naming::{
    BranchNaming, flatten_temporary_worktree_branch_name, fold_latin_diacritics,
    format_generated_branch_name, is_temporary_worktree_branch, local_branch_name_from_remote_ref,
    resolve_auto_feature_branch_name, sanitize_branch_fragment, sanitize_feature_branch_name,
    temporary_worktree_branch_name,
};
/// A path of a patch without its quotes and escapes (`unquoteGitPatchPath`).
pub use patch_path::unquote as unquote_patch_path;
pub use process::{
    ChunkSink, Env, Output, OutputMode, OutputStream, RunError, Spec, run, run_with_all_it_starts,
    wait_for_abandoned,
};
pub use project_file::{
    ProjectRepositories, SubmoduleMode, project_icon_path, project_repositories,
    project_starts_in_worktree, project_submodules,
};
pub use refs::refs_digest;
pub use status::{
    LocalStatusOptions, RemoteStatusDetails, RemoteStatusOptions, StatusDetails, StatusPoll,
    refresh,
};
pub use vcs::{Done, GIT_INDEX_LOCKED_DETAIL, GitSettings, Invoke};
pub use worktrees::{
    Aside, BaseCommit, CountToo, InWorktree, NewWorktree, RemoteBranch, RemoveWorktree, Removing,
    ShippedRef, SubmoduleWork, Unasked, UnsavedWork, Worktree, WorktreeEvent, WorktreeProgress,
    WorktreeSettings, WorktreeStart, WorktreeState, drop_aside, empty_aside, is_aside,
    is_home_in_worktree, is_own_worktree_name, look_aside, put_back, worktrees_directory,
    written_since,
};
