//! The addresses that a server told itself which was paired by its address, and what this device was
//! given for each ([`crate::connect::ByKey::learns`]): bound to this device's key, so that it opens
//! nothing without that. They go with the saved way that they came over. Beside the saved servers,
//! so that nothing here can harm those, and an app from before leaves it alone.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::direct::written;
use super::{Sessions, Store, Token, beside, bytes_of, remove, write_private};
use crate::routes::Found;

/// One such address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Learned {
    #[serde(flatten)]
    pub(crate) found: Found,
    /// The saved way that it came over.
    pub(crate) own: String,
    /// With which pairing at that way ([`crate::connect::ByKey::pairing`]). No secret. Whoever reads
    /// this looks whether it is still that one: the saved servers may have their tokens elsewhere.
    pub(crate) pairing: String,
    /// How the server calls the session. No secret.
    #[serde(default)]
    pub(crate) session: Option<String>,
    /// The first one: the server renews it for that, as it does the one of the pairing.
    #[serde(serialize_with = "written")]
    pub(crate) token: Token,
}

type All = BTreeMap<String, Vec<Learned>>;

fn is_with(all: &Sessions, environment_id: &str, own: &str) -> bool {
    let known = all.of(environment_id);
    known.is_some_and(|known| known.origins().iter().any(|way| way == own))
}

impl Store {
    fn learned_file(&self) -> PathBuf {
        self.folder.join("learned.json")
    }

    /// Content that is not ours counts as empty, and the next write replaces it: they are learned
    /// once more.
    ///
    /// # Errors
    /// When there is a file and the system does not give its content.
    fn all_learned(&self) -> io::Result<All> {
        let bytes = bytes_of(&self.learned_file())?;
        let all = bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Ok(all.unwrap_or_default())
    }

    fn write_learned(&self, all: &mut All) -> io::Result<()> {
        all.retain(|_, ways| !ways.is_empty());
        let file = self.learned_file();
        let new = beside(&file, "new");
        // What an interrupted write left.
        remove(&new)?;
        if all.is_empty() {
            return remove(&file);
        }
        write_private(&new, &serde_json::to_value(all)?)?;
        std::fs::rename(new, file)
    }

    /// The addresses of this server that this device has a session for. None whose way is not saved
    /// any more, and none in this run when a file cannot be read.
    pub(crate) fn learned_ways(&self, environment_id: &str) -> Vec<Learned> {
        let (Ok(saved), Ok(mut all)) = (self.read(), self.all_learned()) else {
            return Vec::new();
        };
        let mut ways = all.remove(environment_id).unwrap_or_default();
        ways.retain(|one| one.found.is_used() && is_with(&saved, environment_id, &one.own));
        ways
    }

    /// Keeps what an address was given, in the place of what it had. False when the way that it came
    /// over is not saved any more.
    pub(crate) fn keep_learned(&self, environment_id: &str, way: &Learned) -> io::Result<bool> {
        let _lock = self.lock()?;
        if !is_with(&self.read()?, environment_id, &way.own) {
            return Ok(false);
        }
        let mut all = self.all_learned()?;
        let ways = all.entry(environment_id.to_owned()).or_default();
        ways.retain(|one| one.found.origin != way.found.origin);
        ways.push(way.clone());
        self.write_learned(&mut all)?;
        Ok(true)
    }

    /// This one is of no use any more. One that took its place since stays.
    pub(crate) fn forget_learned(&self, environment_id: &str, way: &Learned) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_learned()?;
        if let Some(ways) = all.get_mut(environment_id) {
            ways.retain(|one| one.found.origin != way.found.origin || one.token != way.token);
        }
        self.write_learned(&mut all)
    }

    /// The saved servers are these now: what came over a way that is not among them goes. Called
    /// with the lock held.
    pub(super) fn tidy_learned(&self, saved: &Sessions) -> io::Result<()> {
        // What an interrupted write left has tokens too, whatever becomes of the rest.
        remove(&beside(&self.learned_file(), "new"))?;
        if saved.sessions.is_empty() {
            // Also where it cannot be read.
            return remove(&self.learned_file());
        }
        let mut all = self.all_learned()?;
        for (id, ways) in &mut all {
            ways.retain(|one| is_with(saved, id, &one.own));
        }
        self.write_learned(&mut all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Session;

    const OWN: &str = "http://192.168.7.2:3773";
    const OTHER: &str = "https://studio.example";

    fn session(id: &str, origin: &str) -> Session {
        Session {
            origin: origin.to_owned(),
            environment_id: id.to_owned(),
            label: "Workshop".to_owned(),
            token: format!("DPoP made-up of {origin}").as_str().into(),
        }
    }

    fn way(origin: &str, own: &str, token: &str) -> Learned {
        Learned {
            found: Found {
                origin: origin.to_owned(),
                tailscale: true,
            },
            own: own.to_owned(),
            pairing: "a digest".to_owned(),
            session: Some("session-1".to_owned()),
            token: token.into(),
        }
    }

    fn begin() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        for id in ["a", "b"] {
            store.save(&session(id, OWN)).expect("saved");
            store.add_way(&session(id, OTHER)).expect("added");
        }
        (folder, store)
    }

    #[test]
    fn it_is_kept_beside_the_saved_servers_and_replaced() {
        let (_folder, store) = begin();
        let servers = std::fs::read(store.file()).expect("the saved servers");
        let (near, far) = ("http://100.80.1.2:3773", "https://desk.tail1234.ts.net");
        let keep = |id, way: &Learned| store.keep_learned(id, way).expect("written");
        let (one, two) = (way(near, OWN, "made-up 1"), way(far, OWN, "made-up 2"));
        assert!(keep("a", &one) && keep("a", &two) && keep("b", &one));
        assert!(!keep("c", &one), "it is not saved");
        let elsewhere = way(near, "https://elsewhere.example", "made-up 3");
        assert!(!keep("a", &elsewhere), "that way is not saved");
        assert_eq!(store.learned_ways("a"), [one.clone(), two.clone()]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.learned_file()).expect("the file");
            assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        }

        let anew = way(near, OWN, "made-up 4");
        assert!(keep("a", &anew));
        // What was there before is not this one.
        store.forget_learned("a", &one).expect("written");
        assert_eq!(store.learned_ways("a"), [two.clone(), anew.clone()]);
        for gone in [&two, &anew] {
            store.forget_learned("a", gone).expect("written");
        }
        store.forget_learned("b", &one).expect("written");
        assert!(!store.learned_file().exists());
        let now = std::fs::read(store.file()).expect("the saved servers");
        assert_eq!(now, servers);
    }

    #[test]
    fn it_goes_with_the_way_that_it_came_over() {
        let (_folder, store) = begin();
        let near = "http://100.80.1.2:3773";
        for id in ["a", "b"] {
            let kept = store.keep_learned(id, &way(near, OWN, "made-up"));
            assert!(kept.expect("written"));
        }
        // Another way, and then that one.
        assert!(store.remove_way("a", OTHER).expect("written"));
        assert_eq!(store.learned_ways("a").len(), 1);
        store.add_way(&session("a", OTHER)).expect("added");
        assert!(store.remove_way("a", OWN).expect("written"));
        assert_eq!(store.learned_ways("a"), []);
        assert_eq!(store.learned_ways("b").len(), 1);
        // The server.
        store.remove("b").expect("removed");
        assert!(!store.learned_file().exists());
    }

    #[test]
    fn nothing_of_it_is_left_or_shown_where_it_cannot_be_read() {
        let (_folder, store) = begin();
        let near = way("http://100.80.1.2:3773", OWN, "made-up token");
        assert!(store.keep_learned("a", &near).expect("written"));
        let shown = format!("{:?}", store.learned_ways("a"));
        assert!(!shown.contains("made-up token"));
        std::fs::write(store.learned_file(), "{\"a\":").expect("written");
        assert_eq!(store.learned_ways("a"), []);
        assert!(store.keep_learned("a", &near).expect("written"));
        assert_eq!(store.learned_ways("a"), [near]);

        std::fs::write(store.learned_file(), "made-up token {").expect("written");
        let left = beside(&store.learned_file(), "new");
        std::fs::write(&left, "made-up token").expect("written");
        for id in ["a", "b"] {
            store.remove(id).expect("removed");
        }
        assert!(!left.exists() && !store.learned_file().exists());
    }
}
