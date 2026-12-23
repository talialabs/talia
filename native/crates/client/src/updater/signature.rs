//! SECURITY: who signed a version of this app.

use std::path::Path;

use super::Failure;

/// Whether `app` was signed by who signs talia. Linux has no such signature; what stands in for it
/// there, and what does not, is said in [`super::fetch`].
///
/// # Errors
/// When it was not.
pub fn verify(_app: &Path, _version: &str) -> Result<(), Failure> {
    if cfg!(target_os = "macos") {
        return Err(Failure::Signature("it was not looked at".to_owned()));
    }
    Ok(())
}
