//! The hosts that a person can choose several of at once: those that the settings of `ssh` name,
//! and those that T3 Code's desktop app reached over SSH, where it can be told.
//!
//! That app wrote its machines into a plain file until June 2026 (`DesktopSavedEnvironments.ts`),
//! which newer versions read once and leave where it is. They keep theirs in
//! `connection-catalog.json`, encrypted and together with the tokens: that one is not opened. Of
//! the plain file only the host, the user and the port are taken.

use std::path::Path;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::{From, Target, discover};

/// In the state folder of T3 Code.
const PLAIN: &str = "saved-environments.json";
/// Larger than that it is no list of machines.
const LARGEST: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    pub target: Target,
    /// T3 Code had it, maybe a while ago.
    pub was_in_other_app: bool,
}

impl Host {
    /// What tells it from the others: who signs in where.
    #[must_use]
    pub fn name(&self) -> String {
        self.target.name()
    }
}

fn port_of(target: &Target) -> u16 {
    target.port.unwrap_or(22)
}

/// Its records hold a sign-in each, too: nothing but the host is taken out of the text.
#[derive(Default, Deserialize)]
struct Document {
    #[serde(default)]
    records: Vec<Record>,
}

#[derive(Deserialize)]
struct Record {
    #[serde(default, rename = "desktopSsh", deserialize_with = "theirs")]
    ssh: Option<Theirs>,
}

/// None for what nobody can read: the other records count all the same. A record that is no object
/// spoils the list, as it does for the other app.
fn theirs<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Theirs>, D::Error> {
    Ok(Theirs::deserialize(Value::deserialize(from)?).ok())
}

#[derive(Deserialize)]
struct Theirs {
    alias: String,
    hostname: String,
    username: Option<String>,
    port: Option<u16>,
}

fn of_other_app(state: &Path) -> Vec<Theirs> {
    let path = state.join(PLAIN);
    // Reading a pipe in its place would never end.
    let is_list = |about: std::fs::Metadata| about.is_file() && about.len() <= LARGEST;
    if !std::fs::metadata(&path).is_ok_and(is_list) {
        return Vec::new();
    }
    let read = std::fs::read(path).unwrap_or_default();
    let document: Document = serde_json::from_slice(&read).unwrap_or_default();
    let records = document.records.into_iter();
    records.filter_map(|record| record.ssh).collect()
}

/// The hosts to choose from: those of T3 Code, whose state folder is `other`, then the others.
/// Those of `known_hosts` are left to the search of "Connect over SSH…": most are no computers
/// of the person's.
#[must_use]
pub fn hosts(home: &Path, other: &Path) -> Vec<Host> {
    let found = discover(home);
    let mut all: Vec<Host> = Vec::new();
    for one in of_other_app(other) {
        // A name that the settings no longer have leads nowhere.
        let is_named = found.iter().any(|found| found.alias == one.alias);
        let name = if is_named { &one.alias } else { &one.hostname };
        let port = one.port.map(|port| port.to_string()).unwrap_or_default();
        let user = one.username.unwrap_or_default();
        let Ok(target) = Target::typed(name, &user, &port) else {
            continue;
        };
        let is_same = |host: &Host| {
            let has = &host.target;
            (&has.alias, &has.username, port_of(has))
                == (&target.alias, &target.username, port_of(&target))
        };
        if !all.iter().any(is_same) {
            all.push(Host {
                target,
                was_in_other_app: true,
            });
        }
    }
    let theirs = all.len();
    for one in found.into_iter().filter(|one| one.from == From::Config) {
        // By its name alone: several can be behind one address, each on a port of its own.
        if { all[..theirs].iter() }.any(|host| host.target.alias == one.alias) {
            continue;
        }
        if let Ok(target) = Target::typed(&one.alias, "", "") {
            all.push(Host {
                target,
                was_in_other_app: false,
            });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn names(all: &[Host]) -> Vec<(String, Option<u16>, bool)> {
        { all.iter() }
            .map(|one| {
                let target = &one.target;
                (target.destination(), target.port, one.was_in_other_app)
            })
            .collect()
    }

    #[test]
    fn those_of_the_other_app_come_first_and_none_twice() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let state = home.join(".t3/userdata");
        assert_eq!(hosts(home, &state), []);

        write(
            &home.join(".ssh/config"),
            "Host devbox\n  HostName 192.0.2.7\nHost tower\nHost *.example.test\n",
        );
        write(
            &home.join(".ssh/known_hosts"),
            "elsewhere ssh-ed25519 AAAA\n",
        );
        let own = |name: &str| (name.to_owned(), None, false);
        assert_eq!(names(&hosts(home, &state)), [own("devbox"), own("tower")]);

        let record = |ssh: &str| {
            format!(r#"{{"label": "One", "encryptedBearerToken": "made-up", "desktopSsh": {ssh}}}"#)
        };
        let records = [
            record(r#"{"alias": "devbox", "hostname": "192.0.2.7", "username": "me", "port": 22}"#),
            // The settings have lost this name.
            record(r#"{"alias": "old", "hostname": "192.0.2.9", "username": null, "port": 2222}"#),
            record(r#"{"alias": "old", "hostname": "192.0.2.9", "username": null, "port": 2222}"#),
            record(r#"{"alias": "devbox", "hostname": "192.0.2.7", "username": "me"}"#),
            record(r#"{"alias": "old", "hostname": "192.0.2.9", "username": null, "port": null}"#),
            // Not over SSH, and what nobody can read.
            r#"{"label": "Two", "httpBaseUrl": "http://192.0.2.8:3773"}"#.to_owned(),
            record(r#"{"alias": "-oProxyCommand=x", "hostname": "-oProxyCommand=x"}"#),
            record("7"),
            record("null"),
        ];
        let file = state.join(PLAIN);
        write(
            &file,
            &format!(r#"{{"version": 1, "records": [{}]}}"#, records.join(",")),
        );
        let expected = [
            ("me@devbox".to_owned(), Some(22), true),
            ("192.0.2.9".to_owned(), Some(2222), true),
            ("192.0.2.9".to_owned(), None, true),
            own("tower"),
        ];
        let found = hosts(home, &state);
        assert_eq!(names(&found), expected);
        let shown: Vec<String> = found.iter().map(Host::name).collect();
        assert_eq!(shown, ["me@devbox", "192.0.2.9:2222", "192.0.2.9", "tower"]);

        let large = format!(
            r#"{{"records": [{}], "rest": "{}"}}"#,
            records[0],
            "x".repeat(1 << 20)
        );
        for text in [
            "{",
            "[]",
            r#"{"records": {}}"#,
            r#"{"records": [null]}"#,
            &large,
        ] {
            write(&file, text);
            assert_eq!(names(&hosts(home, &state)), [own("devbox"), own("tower")]);
        }
    }

    /// What stands in the place of the file is not waited for.
    #[cfg(unix)]
    #[test]
    fn a_pipe_is_not_read() {
        let home = tempfile::tempdir().unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(home.path().join(PLAIN))
            .status();
        assert!(made.unwrap().success());
        assert_eq!(hosts(home.path(), home.path()), []);
    }

    /// Two behind one address are two, also when the other app had the address itself.
    #[test]
    fn a_name_is_not_hidden_by_an_address() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        write(
            &home.join(".ssh/config"),
            "Host vm1\n  HostName 192.0.2.7\n  Port 2201\nHost vm2\n  HostName 192.0.2.7\n  Port 2202\n",
        );
        let theirs =
            r#"{"records": [{"desktopSsh": {"alias": "192.0.2.7", "hostname": "192.0.2.7"}}]}"#;
        write(&home.join(PLAIN), theirs);
        let shown: Vec<String> = hosts(home, home).iter().map(Host::name).collect();
        assert_eq!(shown, ["192.0.2.7", "vm1", "vm2"]);
    }
}
