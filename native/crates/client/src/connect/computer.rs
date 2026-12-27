//! What this computer is called, for the list of the account's apps: a person who lost one has to
//! find it there.

/// The service takes no longer names (`app_name`), counted as JavaScript does.
const LONGEST: usize = 80;

/// As the account's list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Computer {
    pub(super) name: Option<String>,
    pub(super) system: &'static str,
}

impl Computer {
    pub(super) fn unnamed() -> Self {
        Self {
            name: None,
            system: system(),
        }
    }

    /// This one. It may start a program and wait for it.
    pub(crate) fn here() -> Self {
        Self {
            name: called().as_deref().and_then(shown),
            system: system(),
        }
    }
}

fn system() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    }
}

/// The name in one line that is not too long, without the network it is in.
fn shown(name: &str) -> Option<String> {
    let name = crate::one_line(name);
    // A Mac's own name may have a dot; one of a network has no spaces.
    let name = match name.split_once('.') {
        Some((own, _)) if !name.contains(' ') => own,
        _ => &name,
    };
    let mut long = 0;
    let fits = name.trim().chars().take_while(|one| {
        long += one.len_utf16();
        long <= LONGEST
    });
    let name: String = fits.collect();
    (!name.is_empty() && name != "localhost").then_some(name)
}

/// The name that the person gave it in the settings: that of the network follows wherever it is.
#[cfg(target_os = "macos")]
fn called() -> Option<String> {
    let mut asks = std::process::Command::new("/usr/sbin/scutil");
    let said = asks.args(["--get", "ComputerName"]).output().ok();
    let said = said.filter(|said| said.status.success());
    let name = said.and_then(|said| String::from_utf8(said.stdout).ok());
    { name.filter(|name| !name.trim().is_empty()) }.or_else(on_network)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn called() -> Option<String> {
    on_network()
}

#[cfg(unix)]
fn on_network() -> Option<String> {
    let system = rustix::system::uname();
    Some(system.nodename().to_str().ok()?.to_owned())
}

#[cfg(not(unix))]
fn called() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_has_a_short_name_or_none() {
        let name = |name: &str| shown(name);
        assert_eq!(name("study.example.org\n").as_deref(), Some("study"));
        assert_eq!(name("The Dr. Book").as_deref(), Some("The Dr. Book"));
        assert_eq!(name(" \n"), None);
        assert_eq!(name("localhost.localdomain"), None);
        let long = name(&"\u{1f4bb}".repeat(60)).expect("a name");
        assert_eq!(long.encode_utf16().count(), LONGEST);
        assert!(!Computer::here().system.is_empty());
    }
}
