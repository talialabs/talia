//! How a person calls `talia connect` on this machine. The usual installation has no `talia` on the
//! `PATH`, so it is the whole address of the program. The home folder is `~`: whoever may read the
//! link's state need not learn the account's name.

use std::path::Path;

/// The version that is used. An update leads it to another folder.
const APP: &str = ".local/share/talia-app/talia";
/// One folder a version, which goes some updates later (`scripts/install`).
const VERSIONS: &str = ".local/share/talia-apps";
/// The data folder without `--base-dir`.
const DATA: &str = ".talia";

/// `program` has its links resolved.
pub(crate) fn command(program: &Path, home: &Path, base_dir: &Path) -> Option<String> {
    let real = home.canonicalize().unwrap_or_else(|_| home.to_owned());
    let versions = real.join(VERSIONS);
    let versions = versions.canonicalize().unwrap_or(versions);
    let program = match program.starts_with(versions) {
        true => home.join(APP),
        false => program.to_owned(),
    };
    let homes = [home, real.as_path()];
    let mut command = format!("{} connect", word(&program, &homes)?);
    if !homes.iter().any(|home| base_dir == home.join(DATA)) {
        command.push_str(" --base-dir ");
        command.push_str(&word(base_dir, &homes)?);
    }
    Some(command)
}

/// An address as a word for a shell. None for one that is no text.
fn word(path: &Path, homes: &[&Path]) -> Option<String> {
    let below = homes.iter().find_map(|home| path.strip_prefix(home).ok());
    let below = below.filter(|below| !below.as_os_str().is_empty());
    Some(match below {
        // In quotes the shell would not know what `~` is.
        Some(below) => format!("~/{}", quoted(below.to_str()?)),
        None => quoted(path.to_str()?),
    })
}

fn quoted(word: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte);
    match word.bytes().all(plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_call_that_works_there() {
        let home = Path::new("/home/someone");
        let own = Path::new("/home/someone/.talia");
        for (program, base_dir, expected) in [
            (
                "/home/someone/.local/share/talia-apps/0123abc/talia",
                own,
                "~/.local/share/talia-app/talia connect",
            ),
            // As older installations are.
            (
                "/home/someone/.local/share/talia-app/talia",
                own,
                "~/.local/share/talia-app/talia connect",
            ),
            (
                "/Applications/talia.app/Contents/MacOS/talia-server",
                own,
                "/Applications/talia.app/Contents/MacOS/talia-server connect",
            ),
            (
                "/home/someone/it's here/talia",
                Path::new("/srv/two words"),
                r"~/'it'\''s here/talia' connect --base-dir '/srv/two words'",
            ),
            (
                "/opt/talia",
                Path::new("/home/someone"),
                "/opt/talia connect --base-dir /home/someone",
            ),
        ] {
            let command = command(Path::new(program), home, base_dir);
            assert_eq!(command.as_deref(), Some(expected));
        }
    }
}
