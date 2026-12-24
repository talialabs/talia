//! A run that could not begin because its thread's folder is gone
//! (`packages/contracts/src/orchestrationV2.ts`, `missingWorkspacePath`).

/// What the server's error begins with; the folder's path follows.
const SAID: &str = "This thread's workspace folder no longer exists or is not a directory: ";

/// What an older server put behind the path.
const ADVICE: &str = ". Restore the folder at this path before retrying.";

/// The folder that `error` says is gone.
#[must_use]
pub fn path_of(error: &str) -> Option<&str> {
    let path = error.strip_prefix(SAID)?;
    let path = path.strip_suffix(ADVICE).unwrap_or(path);
    (!path.is_empty()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_read_from_the_error_of_a_new_and_of_an_older_server() {
        let said = format!("{SAID}/home/keeper/code/a. b");
        assert_eq!(path_of(&said), Some("/home/keeper/code/a. b"));
        assert_eq!(path_of(&format!("{said}{ADVICE}")), path_of(&said));
        assert_eq!(path_of(SAID), None);
        assert_eq!(path_of("The provider stopped."), None);
    }
}
