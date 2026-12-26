//! The hosts that a person can choose several of at once: those that the settings of `ssh` name,
//! and those that T3 Code's desktop app reached over SSH, where it can be told.
//!
//! That app wrote its machines into a plain file until June 2026 (`DesktopSavedEnvironments.ts`),
//! which newer versions read once and leave where it is. They keep theirs in
//! `connection-catalog.json`, encrypted and together with the tokens: that one is not opened. Of
//! the plain file only the host, the user and the port are taken.

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use super::{From, Target, discover};

/// In the state folder of T3 Code.
const PLAIN: &str = "saved-environments.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    pub target: Target,
    /// T3 Code had it, maybe a while ago.
    pub was_in_other_app: bool,
}

#[derive(Deserialize)]
struct Theirs {
    alias: String,
    hostname: String,
    username: Option<String>,
    port: Option<u16>,
}

fn of_other_app(state: &Path) -> Vec<Theirs> {
    let read = std::fs::read(state.join(PLAIN)).unwrap_or_default();
    let document: Value = serde_json::from_slice(&read).unwrap_or_default();
    let records = document["records"].as_array().into_iter().flatten();
    records
        .filter_map(|record| Theirs::deserialize(&record["desktopSsh"]).ok())
        .collect()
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
        if !all.iter().any(|host| host.target == target) {
            all.push(Host {
                target,
                was_in_other_app: true,
            });
        }
    }
    let theirs = all.len();
    for one in found.into_iter().filter(|one| one.from == From::Config) {
        let is_there = |host: &Host| [&one.alias, &one.hostname].contains(&&host.target.alias);
        if all[..theirs].iter().any(is_there) {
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
            // Not over SSH, and what nobody can read.
            r#"{"label": "Two", "httpBaseUrl": "http://192.0.2.8:3773"}"#.to_owned(),
            record(r#"{"alias": "-oProxyCommand=x", "hostname": "-oProxyCommand=x"}"#),
            record("7"),
            "null".to_owned(),
        ];
        let file = state.join(PLAIN);
        write(
            &file,
            &format!(r#"{{"version": 1, "records": [{}]}}"#, records.join(",")),
        );
        let expected = [
            ("me@devbox".to_owned(), Some(22), true),
            ("192.0.2.9".to_owned(), Some(2222), true),
            own("tower"),
        ];
        assert_eq!(names(&hosts(home, &state)), expected);

        for text in ["{", "[]", r#"{"records": {}}"#] {
            write(&file, text);
            assert_eq!(names(&hosts(home, &state)), [own("devbox"), own("tower")]);
        }
    }
}
