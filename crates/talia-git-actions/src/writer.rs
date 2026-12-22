//! Who writes the message of a commit that was given none.

use std::path::PathBuf;

use async_trait::async_trait;

/// What upstream asks `textGeneration.generateCommitMessage`.
#[derive(Clone, Debug)]
pub struct CommitQuestion {
    pub cwd: PathBuf,
    pub branch: Option<String>,
    /// The names and states of what would be committed, not cut to a length.
    pub staged_summary: String,
    pub staged_patch: String,
    /// Also name a new branch for the commit.
    pub include_branch: bool,
    pub project_id: Option<String>,
    pub thread_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct WrittenCommit {
    pub subject: String,
    pub body: String,
    pub branch: Option<String>,
}

/// A feature that provides this lets people commit without typing a message.
/// Without one such a commit is refused.
#[async_trait]
pub trait CommitWriter: Send + Sync {
    /// The error says why no message was written.
    async fn write(&self, question: CommitQuestion) -> Result<WrittenCommit, String>;
}
