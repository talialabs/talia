//! "Pull request sharing" between machines
//! (`packages/client-runtime/src/connection/pullRequestRoutingPermissions.ts`): which machine this
//! device lets read, or act, through another's access to a code host. It is kept on this device only,
//! and [`route`] is the one place that sends a pull request call anywhere but where it was asked.

pub mod route;

use std::io;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::Store;
use crate::device::set_aside_unless;

/// What a machine takes part in. Nothing is shared until the person said so, for each machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    #[default]
    Off,
    Read,
    ReadWrite,
}

/// One machine the person trusted, as long as it is reached at the same addresses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trusted {
    pub environment_id: String,
    pub connection_key: String,
    pub permission: Permission,
}

/// Trust belongs to the saved addresses, never to the id a server says it has: another one ends it,
/// and their order does not matter (`pullRequestRoutingConnectionKey`). `None` where one of them
/// cannot be trusted.
#[must_use]
pub fn connection_key(environment_id: &str, ways: &[String]) -> Option<String> {
    let mut keys = Vec::new();
    for way in ways {
        let url = Url::parse(way).ok()?;
        let web = matches!(url.scheme(), "http" | "https");
        if !web || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let address = url.as_str().trim_end_matches('/');
        keys.push(serde_json::json!([environment_id, address]).to_string());
    }
    keys.sort();
    match keys.len() {
        0 | 1 => keys.pop(),
        _ => Some(serde_json::json!(keys).to_string()),
    }
}

#[must_use]
pub fn permission_of(trusted: &[Trusted], environment_id: &str, ways: &[String]) -> Permission {
    let Some(key) = connection_key(environment_id, ways) else {
        return Permission::Off;
    };
    let found = trusted.iter().find(|one| one.connection_key == key);
    found.map_or(Permission::Off, |one| one.permission)
}

/// Whether the machine is this computer, as its saved address says.
#[must_use]
pub fn is_local(origin: &str) -> bool {
    Url::parse(origin)
        .is_ok_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}

const FILE: &str = "pull-request-routing.json";

impl Store {
    /// Nothing is shared when the file cannot be read. Read anew at every question, so that turning
    /// sharing off counts for the very next call.
    #[must_use]
    pub fn pull_sharing(&self) -> Vec<Trusted> {
        let kept = std::fs::read(self.folder().join(FILE));
        let kept = kept
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        kept.unwrap_or_default()
    }

    /// Replaces what was kept about one machine. `Off` keeps nothing of it.
    ///
    /// # Errors
    /// When the machine has no address that can be trusted, or the file cannot be written.
    pub fn keep_pull_sharing(
        &self,
        environment_id: &str,
        ways: &[String],
        permission: Permission,
    ) -> io::Result<()> {
        // Another running app may be taking a trust away: not to be given back from what was
        // read before.
        let _held = self.hold_choices()?;
        let mut trusted = self.pull_sharing();
        trusted.retain(|one| one.environment_id != environment_id);
        if permission != Permission::Off {
            let connection_key = connection_key(environment_id, ways)
                .ok_or_else(|| io::Error::other("This machine has no saved address."))?;
            trusted.push(Trusted {
                environment_id: environment_id.to_owned(),
                connection_key,
                permission,
            });
        }
        self.write_pull_sharing(&trusted)
    }

    /// For a machine that is removed or has other addresses: paired again, it starts untrusted. A file that is not the
    /// list is set aside, with an empty one in its place.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn forget_pull_sharing(&self, environment_id: &str) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let kept = match std::fs::read(self.folder().join(FILE)) {
            Ok(kept) => kept,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let Ok(mut trusted) = serde_json::from_slice::<Vec<Trusted>>(&kept) else {
            return self.write_pull_sharing(&[]);
        };
        let held = trusted.len();
        trusted.retain(|one| one.environment_id != environment_id);
        if trusted.len() == held {
            return Ok(());
        }
        self.write_pull_sharing(&trusted)
    }

    fn write_pull_sharing(&self, trusted: &[Trusted]) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        // What cannot be read shares nothing; it is kept for the person and not written over.
        set_aside_unless(&self.folder().join(FILE), |old| {
            serde_json::from_slice::<Vec<Trusted>>(old).is_ok()
        })?;
        let bytes = serde_json::to_vec(trusted).map_err(io::Error::other)?;
        // Whole or not at all: a half-written file would read as nothing shared, a stale one as
        // shared still.
        let next = self.folder().join(format!("{FILE}.next"));
        std::fs::write(&next, bytes)?;
        std::fs::rename(next, self.folder().join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        (folder, store)
    }

    #[test]
    fn trust_stays_with_the_address_it_was_given_for() {
        let (_folder, store) = store();
        assert_eq!(store.pull_sharing(), Vec::new());
        store
            .keep_pull_sharing(
                "reef",
                &["https://reef.example.net/".to_owned()],
                Permission::ReadWrite,
            )
            .expect("kept");
        let trusted = store.pull_sharing();
        let of = |id: &str, origin: &str| permission_of(&trusted, id, &[origin.to_owned()]);
        assert_eq!(
            of("reef", "https://reef.example.net"),
            Permission::ReadWrite
        );
        assert_eq!(of("reef", "https://other.example.net"), Permission::Off);
        assert_eq!(of("desk", "https://reef.example.net"), Permission::Off);
        assert_eq!(of("reef", "not an address"), Permission::Off);
        store
            .keep_pull_sharing(
                "reef",
                &["https://reef.example.net".to_owned()],
                Permission::Off,
            )
            .expect("kept");
        assert_eq!(store.pull_sharing(), Vec::new());
    }

    #[test]
    fn a_file_that_cannot_be_read_shares_nothing() {
        let (folder, store) = store();
        std::fs::write(folder.path().join(FILE), b"[{\"environmentId\":").expect("written");
        assert_eq!(store.pull_sharing(), Vec::new());
    }

    #[test]
    fn what_cannot_be_read_is_set_aside_and_trusts_nothing() {
        let (folder, store) = store();
        // Half a file, then one that is JSON but not the list.
        let unread = [r#"[{"environmentId":"#, r#"{"reef":"read-write"}"#];
        for text in unread {
            std::fs::write(folder.path().join(FILE), text).expect("written");
            assert_eq!(store.pull_sharing(), Vec::new());
            store
                .keep_pull_sharing(
                    "desk",
                    &["https://desk.example.net".to_owned()],
                    Permission::Read,
                )
                .expect("kept");
            let trusted = store.pull_sharing();
            assert_eq!(trusted.len(), 1);
            assert_eq!(trusted[0].environment_id, "desk");
        }
        let kept = |end: &str| std::fs::read_to_string(folder.path().join(format!("{FILE}{end}")));
        assert_eq!(kept(".bad").expect("set aside"), unread[0]);
        assert_eq!(kept(".2.bad").expect("set aside"), unread[1]);
    }

    /// A folder where the lock's file should be: the lock cannot be taken.
    #[test]
    fn trust_is_changed_only_under_the_lock_of_the_choices() {
        let (folder, store) = store();
        let kept = r#"[{"environmentId":"reef","connectionKey":"k","permission":"read"}]"#;
        std::fs::write(folder.path().join(FILE), kept).expect("written");
        std::fs::create_dir(folder.path().join("choices.lock")).expect("made");
        store
            .keep_pull_sharing(
                "desk",
                &["https://desk.example.net".to_owned()],
                Permission::Read,
            )
            .expect_err("no lock");
        store.forget_pull_sharing("reef").expect_err("no lock");
        let now = std::fs::read_to_string(folder.path().join(FILE));
        assert_eq!(now.expect("the file"), kept);
    }

    #[test]
    fn a_removed_machine_leaves_no_trust_in_a_file_that_cannot_be_read() {
        let (folder, store) = store();
        let half = r#"[{"environmentId":"reef","connectionKey":"#;
        std::fs::write(folder.path().join(FILE), half).expect("written");
        store.forget_pull_sharing("reef").expect("forgotten");
        let now = std::fs::read_to_string(folder.path().join(FILE));
        assert_eq!(now.expect("the file"), "[]");
        let bad = std::fs::read_to_string(folder.path().join(format!("{FILE}.bad")));
        assert_eq!(bad.expect("set aside"), half);
    }

    #[test]
    fn only_the_names_of_this_computer_are_local() {
        for local in [
            "http://localhost:4100",
            "http://127.0.0.1:3773/",
            "http://[::1]:9",
        ] {
            assert!(is_local(local), "{local}");
        }
        for far in [
            "https://localhost.example.net",
            "http://abc.ssh.invalid",
            "x",
        ] {
            assert!(!is_local(far), "{far}");
        }
    }
}
