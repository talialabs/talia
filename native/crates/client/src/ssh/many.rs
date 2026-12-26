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
