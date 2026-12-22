//! The checkout an action works in (`ensureGit`, `GitWorkflowService.ts`).

use std::path::Path;

use serde_json::Value;
use talia_app::RpcError;
use talia_git::GitDriver;

use crate::errors;
use crate::failed::manager;

/// The top folder of the checkout `cwd` is in, without symlinks. `operation` is
/// what a refusal names.
pub(crate) async fn checkout_root(
    git: &GitDriver,
    operation: &str,
    cwd: &str,
) -> Result<String, RpcError> {
    const FALLBACK: &str = "Failed to resolve the VCS driver for this Git workflow.";
    let refused =
        |detail: String, cause: Value| manager(operation, cwd, detail, None, Some(cause)).error;
    match git.detect_repository(Path::new(cwd)).await {
        Ok(Some(repository)) => {
            let root = repository.root_path;
            let real = tokio::fs::canonicalize(&root).await.unwrap_or(root);
            Ok(real.to_string_lossy().into_owned())
        }
        Ok(None) => {
            let message = format!(
                "VCS operation is unsupported for unknown in VcsDriverRegistry.resolve: No \
                 supported VCS repository was detected at {cwd}."
            );
            let cause = errors::defect("VcsUnsupportedOperationError", message);
            Err(refused(FALLBACK.to_owned(), cause))
        }
        Err(error) if error.is_cancelled() => Err(RpcError::Interrupted),
        Err(error) => {
            let detail = match &error {
                talia_git::Error::RepositoryDetection { detail, .. } => detail.clone(),
                _ => FALLBACK.to_owned(),
            };
            Err(refused(detail, errors::defect(error.tag(), error)))
        }
    }
}
