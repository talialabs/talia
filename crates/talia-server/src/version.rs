//! What a package says it was built from: the `VERSION` that
//! `scripts/package.sh` puts beside the program.

use std::path::Path;

/// The lines of the `VERSION` beside `program`, or that there is none. The
/// program's path has its links resolved, so a switched `talia-app` link does
/// not change what a running server says.
pub fn of(program: Option<&Path>) -> String {
    let found = program
        .and_then(Path::parent)
        .and_then(|folder| std::fs::read_to_string(folder.join("VERSION")).ok());
    match found.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => text.to_owned(),
        _ => "talia, not from a package: no VERSION beside the program".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_says_what_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("talia");
        assert!(of(Some(&program)).contains("not from a package"));
        std::fs::write(
            folder.path().join("VERSION"),
            "talia abc1234\nweb app def5678\n",
        )
        .unwrap();
        assert_eq!(of(Some(&program)), "talia abc1234\nweb app def5678");
        assert!(of(None).contains("not from a package"));
    }
}
