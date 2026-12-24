//! The open-source notices of the About page: what this app and its server really contain.
//! `native/scripts/licenses` makes `data/licenses.json.gz` from the lock files; the file is
//! never written by hand.

use std::io::Read as _;
use std::sync::OnceLock;

use serde::Deserialize;

/// The compressed list.
const DATA: &[u8] = include_bytes!("../data/licenses.json.gz");

/// The list is a few hundred kilobytes; a file that opens to far more is not ours.
const LARGEST: u64 = 16 * 1024 * 1024;

/// One thing that is inside.
#[derive(Debug, Deserialize)]
pub struct Entry {
    pub name: String,
    /// Empty for what is no package.
    pub version: String,
    pub license: String,
    /// The address of its source; empty where it names none.
    pub source: String,
    /// `app`, `server` or both.
    of: Vec<String>,
    /// `linux`, `macos` or both.
    systems: Vec<String>,
    /// Which of the texts are its notices.
    texts: Vec<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct List {
    texts: Vec<String>,
    entries: Vec<Entry>,
}

fn list() -> &'static List {
    static LIST: OnceLock<List> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut words = String::new();
        let read = flate2::read::GzDecoder::new(DATA)
            .take(LARGEST)
            .read_to_string(&mut words);
        read.ok()
            .and_then(|_| serde_json::from_str(&words).ok())
            .unwrap_or_default()
    })
}

impl Entry {
    /// Which programs it is in, as the list shows it.
    #[must_use]
    pub fn bundles(&self) -> String {
        let words = self.of.iter().map(|of| match of.as_str() {
            "app" => "Desktop",
            "server" => "Server",
            other => other,
        });
        words.collect::<Vec<_>>().join(", ")
    }

    /// The name and version together, which no two entries share.
    #[must_use]
    pub fn id(&self) -> String {
        format!("{} {}", self.name, self.version)
    }

    /// What its authors wrote; empty where its sources carry no such file.
    #[must_use]
    pub fn notice(&self) -> String {
        let texts = &list().texts;
        let parts: Vec<&str> = (self.texts.iter())
            .filter_map(|at| texts.get(*at).map(String::as_str))
            .collect();
        parts.join("\n\n----\n\n")
    }

    /// Whether it is in the app of `app` system, or in a server of `server` system.
    fn inside(&self, app: &str, server: &str) -> bool {
        let of = |who: &str, system: &str| {
            self.of.iter().any(|one| one == who) && self.systems.iter().any(|one| one == system)
        };
        of("app", app) || of("server", server)
    }

    fn matches(&self, terms: &[String]) -> bool {
        let words = format!(
            "{} {} {} {}",
            self.name,
            self.version,
            self.license,
            self.bundles()
        )
        .to_lowercase();
        terms.iter().all(|term| words.contains(term))
    }
}

/// The system this app is built for, as the list names it.
pub const APP_SYSTEM: &str = if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

/// The server's system, from the `platform.os` of its description. A server that has not said is
/// taken to be like this computer.
#[must_use]
pub fn server_system(platform_os: Option<&str>) -> &'static str {
    match platform_os {
        Some("darwin") => "macos",
        Some("linux") => "linux",
        _ => APP_SYSTEM,
    }
}

/// What is inside this app and a server of `server` system and has every word of `query` in its
/// name, version, licence or program, as the web page's search has it.
#[must_use]
pub fn entries(server: &str, query: &str) -> Vec<&'static Entry> {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    (list().entries.iter())
        .filter(|entry| entry.inside(APP_SYSTEM, server) && entry.matches(&terms))
        .collect()
}

/// One entry by its [`Entry::id`].
#[must_use]
pub fn find(id: &str) -> Option<&'static Entry> {
    list().entries.iter().find(|entry| entry.id() == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked(lock: &str) -> Vec<(String, String)> {
        let mut found = Vec::new();
        let mut name = None;
        for line in lock.lines() {
            if let Some(rest) = line.strip_prefix("name = ") {
                name = Some(rest.trim_matches('"').to_owned());
            } else if let Some(rest) = line.strip_prefix("version = ")
                && let Some(name) = name.take()
            {
                found.push((name, rest.trim_matches('"').to_owned()));
            }
        }
        found
    }

    #[test]
    fn every_crate_of_the_list_is_in_a_lock_file() {
        let mut locks = locked(include_str!("../../../Cargo.lock"));
        locks.extend(locked(include_str!("../../../../Cargo.lock")));
        let crates: Vec<&Entry> = (list().entries.iter())
            .filter(|entry| !entry.version.is_empty())
            .collect();
        assert!(crates.len() > 200, "{}", crates.len());
        for entry in crates {
            assert!(
                locks.contains(&(entry.name.clone(), entry.version.clone())),
                "{} is in no lock file: run native/scripts/licenses",
                entry.id()
            );
        }
    }

    #[test]
    fn the_list_holds_the_app_the_server_and_what_is_no_crate() {
        let all = entries(APP_SYSTEM, "");
        for name in [
            "tokio",
            "rune",
            "T3 Code",
            "refurnish",
            "Fonts and grammars that Rune brings",
        ] {
            assert!(all.iter().any(|entry| entry.name == name), "{name}");
        }
        assert!(all.iter().any(|entry| entry.bundles() == "Server"));
        assert!(all.iter().any(|entry| entry.bundles() == "Desktop"));
        let upstream = all.iter().find(|entry| entry.name == "T3 Code");
        let notice = upstream.map(|entry| entry.notice()).unwrap_or_default();
        assert!(notice.contains("Permission is hereby granted"), "{notice}");
    }

    #[test]
    fn every_word_of_a_search_must_be_there() {
        let found = entries(APP_SYSTEM, "TOKIO mit");
        assert!(!found.is_empty());
        assert!(
            found.iter().all(|entry| entry.name.contains("tokio")
                || entry.license.to_lowercase().contains("tokio"))
        );
        assert!(entries(APP_SYSTEM, "tokio nothing-has-this-word").is_empty());
    }

    #[test]
    fn a_server_that_has_not_said_is_like_this_computer() {
        assert_eq!(server_system(Some("darwin")), "macos");
        assert_eq!(server_system(Some("linux")), "linux");
        assert_eq!(server_system(None), APP_SYSTEM);
    }
}
