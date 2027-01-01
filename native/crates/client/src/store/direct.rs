//! The addresses of machines of the account that this device was paired with directly
//! ([`crate::connect::Machine::pairs`]): what each was given, which is bound to this device's key and
//! opens nothing without it. They came over the person's account and go with the way over it, also
//! when the next sign-in is the same person's. Beside the saved servers, so that nothing here can
//! harm those, and an app from before leaves it alone.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize, Serializer};

use super::{Sessions, Store, Token, beside, bytes_of, remove, write_private};
use crate::routes::Found;
use crate::time::Millis;

/// One such address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Direct {
    #[serde(flatten)]
    pub(crate) found: Found,
    /// Which pairing it was, as the machine names it. No secret.
    pub(crate) link: String,
    #[serde(serialize_with = "written")]
    pub(crate) token: Token,
    pub(crate) expires_at: Millis,
    /// The machine told the address over a connection that nobody in between can change. An app from
    /// before does not write it.
    #[serde(default)]
    pub(crate) sure: bool,
}

impl Direct {
    /// Whether it is still used. Of what an app from before paired only the plain ones at home are:
    /// the person pairs the others once more.
    fn is_used(&self) -> bool {
        self.sure || self.found.stays_from_before()
    }

    /// The machine told these over the account. Whether this one is used further.
    pub(crate) fn check(&mut self, told: &[String]) -> bool {
        self.sure |= told.contains(&self.found.origin);
        self.sure
    }
}

/// Only here, so that a token is not had by writing anything else out.
pub(super) fn written<S: Serializer>(token: &Token, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&token.0)
}

/// Those of one machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DirectWays {
    /// The saved way over the account that they came over.
    pub(crate) account: String,
    pub(crate) ways: Vec<Direct>,
}

type All = BTreeMap<String, DirectWays>;

fn is_of_account(all: &Sessions, environment_id: &str, account: &str) -> bool {
    let known = all.of(environment_id);
    known.and_then(super::ways::Entry::over_account) == Some(account)
}

impl Store {
    fn direct_file(&self) -> PathBuf {
        self.folder.join("direct.json")
    }

    /// Content that is not ours counts as empty, and the next write replaces it: the person pairs
    /// once more. So it is with the file of a later version, after going back to this one. It is not
    /// set aside, as `sessions.json` is: that would be a token that outlives the sign-out.
    ///
    /// # Errors
    /// When there is a file and the system does not give its content: nothing is known of it then,
    /// and nothing may be written in its place.
    fn all_direct(&self) -> io::Result<All> {
        let mut all = self.in_direct_file()?;
        for one in all.values_mut() {
            one.ways.retain(Direct::is_used);
        }
        Ok(all)
    }

    /// With those that are not used any more.
    fn in_direct_file(&self) -> io::Result<All> {
        let bytes = bytes_of(&self.direct_file())?;
        let all = bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Ok(all.unwrap_or_default())
    }

    /// Takes those that are not used any more from the disk too. Called with the lock held.
    pub(super) fn settle_direct(&self) -> io::Result<()> {
        let there = self.in_direct_file()?;
        if { there.values() }.all(|one| one.ways.iter().all(Direct::is_used)) {
            return Ok(());
        }
        self.write_direct(&mut self.all_direct()?)
    }

    fn write_direct(&self, all: &mut All) -> io::Result<()> {
        all.retain(|_, one| !one.ways.is_empty());
        let file = self.direct_file();
        let new = beside(&file, "new");
        // What an interrupted write left.
        remove(&new)?;
        if all.is_empty() {
            return remove(&file);
        }
        write_private(&new, &serde_json::to_value(all)?)?;
        std::fs::rename(new, file)
    }

    /// The addresses of this machine that were paired directly. None once the way over the account
    /// is another one, and none in this run when the file cannot be read.
    pub(crate) fn direct_ways(&self, environment_id: &str) -> DirectWays {
        let mut all = self.all_direct().unwrap_or_default();
        let one = all.remove(environment_id).unwrap_or_default();
        let good =
            { self.read() }.is_ok_and(|saved| is_of_account(&saved, environment_id, &one.account));
        if good { one } else { DirectWays::default() }
    }

    /// Keeps what an address was given, in the place of what it had. False when the machine is not
    /// saved over this account any more.
    pub(crate) fn keep_direct(
        &self,
        environment_id: &str,
        account: &str,
        way: &Direct,
    ) -> io::Result<bool> {
        let _lock = self.lock()?;
        if !is_of_account(&self.read()?, environment_id, account) {
            return Ok(false);
        }
        let mut all = self.all_direct()?;
        let one = all.entry(environment_id.to_owned()).or_default();
        if one.account != account {
            *one = DirectWays {
                account: account.to_owned(),
                ways: Vec::new(),
            };
        }
        let origin = &way.found.origin;
        match one.ways.iter_mut().find(|one| one.found.origin == *origin) {
            Some(known) => known.clone_from(way),
            None => one.ways.push(way.clone()),
        }
        self.write_direct(&mut all)?;
        Ok(true)
    }

    /// The token of a pairing was renewed. Nothing, when that pairing is not kept any more.
    pub(crate) fn renew_direct(&self, environment_id: &str, way: &Direct) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_direct()?;
        let ways = all.get_mut(environment_id).map(|one| &mut one.ways);
        let known = ways.into_iter().flatten().find(|one| {
            // Another running app may have renewed it since.
            one.found.origin == way.found.origin
                && one.link == way.link
                && one.expires_at < way.expires_at
        });
        let Some(known) = known else {
            return Ok(());
        };
        let sure = known.sure || way.sure;
        known.clone_from(way);
        known.sure = sure;
        self.write_direct(&mut all)
    }

    /// See [`Direct::check`].
    pub(crate) fn check_direct(&self, environment_id: &str, told: &[String]) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_direct()?;
        if let Some(one) = all.get_mut(environment_id) {
            one.ways.retain_mut(|one| one.check(told));
        }
        self.write_direct(&mut all)
    }

    /// The person takes the pairing with one address away: `link` alone, or whichever there is.
    pub(crate) fn forget_direct(
        &self,
        environment_id: &str,
        origin: &str,
        link: Option<&str>,
    ) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_direct()?;
        if let Some(one) = all.get_mut(environment_id) {
            let goes = |one: &Direct| link.is_none_or(|link| one.link == link);
            one.ways
                .retain(|one| one.found.origin != origin || !goes(one));
        }
        self.write_direct(&mut all)
    }

    /// The saved servers are these now: what came over an account that is not among them goes.
    /// Called with the lock held.
    pub(super) fn tidy_direct(&self, saved: &Sessions) -> io::Result<()> {
        // What an interrupted write left has tokens too, whatever becomes of the rest.
        remove(&beside(&self.direct_file(), "new"))?;
        if { saved.sessions.iter() }.all(|one| one.over_account().is_none()) {
            // Nothing of it is of use to anybody, so it goes also where it cannot be read: after a
            // sign-out nothing comes by here again.
            return remove(&self.direct_file());
        }
        let mut all = self.all_direct()?;
        all.retain(|id, one| is_of_account(saved, id, &one.account));
        self.write_direct(&mut all)
    }

    /// [`Store::has_direct`] for whoever is about to say that the machine goes: also where that is
    /// not known.
    #[must_use]
    pub fn may_have_direct(&self, environment_id: &str, account: &str) -> bool {
        self.has_direct(environment_id, account).unwrap_or(true)
    }

    /// Whether the machine was paired directly over this account.
    pub(super) fn has_direct(&self, environment_id: &str, account: &str) -> io::Result<bool> {
        let all = self.all_direct()?;
        let one = all.get(environment_id);
        Ok(one.is_some_and(|one| one.account == account && !one.ways.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Left, Session};

    const ACCOUNT: &str = "https://0123456789abcdef.connect.invalid";
    const NEXT: &str = "https://fedcba9876543210.connect.invalid";

    fn session(id: &str, origin: &str) -> Session {
        Session {
            origin: origin.to_owned(),
            environment_id: id.to_owned(),
            label: "Workshop".to_owned(),
            token: "made-up".into(),
        }
    }

    fn way(origin: &str, link: &str, expires_at: Millis) -> Direct {
        Direct {
            found: Found {
                origin: origin.to_owned(),
                tailscale: false,
                held: false,
                sure: false,
                account_only: false,
            },
            link: link.to_owned(),
            token: format!("made-up token {expires_at}").as_str().into(),
            expires_at,
            sure: true,
        }
    }

    fn at(store: &Store, id: &str) -> Vec<Direct> {
        store.direct_ways(id).ways
    }

    #[test]
    fn a_pairing_is_kept_renewed_and_forgotten() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        for id in ["a", "b"] {
            store.save(&session(id, ACCOUNT)).expect("saved");
        }
        let servers = std::fs::read(store.file()).expect("the saved servers");
        let (near, far) = ("http://192.168.7.2:3773", "https://studio.example");
        let keep = |id, way: &Direct| store.keep_direct(id, ACCOUNT, way).expect("written");
        assert!(keep("a", &way(near, "one", 1)) && keep("a", &way(far, "two", 1)));
        assert!(keep("b", &way(near, "three", 1)));
        assert!(!keep("c", &way(near, "four", 1)), "it is not saved");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.direct_file()).expect("the file");
            assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        }

        // Renewed. What is older, and what is of another pairing, changes nothing.
        store
            .renew_direct("a", &way(near, "one", 5))
            .expect("written");
        store
            .renew_direct("a", &way(near, "one", 4))
            .expect("written");
        store
            .renew_direct("a", &way(near, "of before", 9))
            .expect("written");
        let next = Store::new(folder.path().join("app"));
        assert_eq!(at(&next, "a"), [way(near, "one", 5), way(far, "two", 1)]);
        assert_eq!(at(&next, "b"), [way(near, "three", 1)]);

        // Paired once more.
        assert!(keep("a", &way(near, "five", 2)));
        assert_eq!(at(&store, "a")[0], way(near, "five", 2));
        store.forget_direct("a", near, None).expect("written");
        assert_eq!(at(&store, "a"), [way(far, "two", 1)]);
        store.forget_direct("a", far, None).expect("written");
        store.forget_direct("b", near, None).expect("written");
        assert!(!store.direct_file().exists());
        assert_eq!(
            std::fs::read(store.file()).expect("the saved servers"),
            servers
        );
    }

    #[test]
    fn it_goes_with_the_way_over_the_account() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let (own, near) = ("http://127.0.0.1:1", "http://192.168.7.2:3773");
        let begin = || {
            for id in ["a", "b"] {
                store.save(&session(id, ACCOUNT)).expect("saved");
                store.save(&session(id, own)).expect("saved");
                let kept = store.keep_direct(id, ACCOUNT, &way(near, "one", 1));
                assert!(kept.expect("written"));
            }
        };
        begin();
        // The way over the account alone.
        assert!(store.remove_way("a", ACCOUNT).expect("written"));
        assert_eq!((at(&store, "a").len(), at(&store, "b").len()), (0, 1));
        // The machine.
        store.remove("b").expect("removed");
        assert!(!store.direct_file().exists());

        // Another sign-in, also when it is the same person's.
        begin();
        store.save(&session("a", NEXT)).expect("saved");
        assert_eq!((at(&store, "a").len(), at(&store, "b").len()), (0, 1));
        assert!(
            !store
                .keep_direct("a", ACCOUNT, &way(near, "one", 1))
                .expect("read")
        );

        // The machine is not in the account any more: the way stays that they came over, and with it
        // what works.
        let left = store.leave_account("b", ACCOUNT).expect("read");
        assert_eq!((left, at(&store, "b").len()), (Left::Nothing, 1));
        store.forget_direct("b", near, None).expect("written");
        let left = store.leave_account("b", ACCOUNT).expect("written");
        assert_eq!(left, Left::Way);
    }

    #[test]
    fn what_cannot_be_read_is_paired_once_more() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.save(&session("a", ACCOUNT)).expect("saved");
        let near = way("http://192.168.7.2:3773", "one", 1);
        assert!(store.keep_direct("a", ACCOUNT, &near).expect("written"));
        std::fs::write(store.direct_file(), "{\"a\":").expect("written");
        assert_eq!(at(&store, "a"), []);
        assert!(store.keep_direct("a", ACCOUNT, &near).expect("written"));
        assert_eq!(at(&store, "a"), [near]);
        assert!(!format!("{:?}", at(&store, "a")).contains("made-up token"));
    }

    /// The system may not give the content for a moment. Then nothing is written in its place.
    #[test]
    fn a_file_whose_content_is_not_given_stays_as_it_is() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.save(&session("a", ACCOUNT)).expect("saved");
        // A folder in its place cannot be read as a file, whoever runs this.
        std::fs::create_dir(store.direct_file()).expect("a folder");
        let (origin, one) = ("http://192.168.7.2:3773", 1);
        let near = way(origin, "one", one);
        assert!(store.keep_direct("a", ACCOUNT, &near).is_err());
        assert!(store.renew_direct("a", &near).is_err());
        assert!(store.forget_direct("a", origin, None).is_err());
        // The way over the account stays while it is not known whether something needs it.
        assert!(store.leave_account("a", ACCOUNT).is_err());
        assert_eq!(at(&store, "a"), []);
        assert!(store.direct_file().is_dir());
        // The saved servers are written all the same.
        store.save(&session("b", ACCOUNT)).expect("saved");
        assert_eq!(store.machines().len(), 2);
    }

    /// To whoever may read every file (root) this one is as any other, and the same has to come of it.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_goes_with_the_last_way_over_the_account() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let near = way("http://192.168.7.2:3773", "one", 1);
        for id in ["a", "b"] {
            store.save(&session(id, ACCOUNT)).expect("saved");
            store
                .save(&session(id, "http://127.0.0.1:1"))
                .expect("saved");
            assert!(store.keep_direct(id, ACCOUNT, &near).expect("written"));
        }
        let may = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(store.direct_file(), mode).expect("the file");
        };
        // The other machine is still reached over the account, and keeps what it was given.
        may(0o000);
        assert!(store.remove_way("a", ACCOUNT).expect("written"));
        may(0o600);
        assert_eq!((at(&store, "a"), at(&store, "b")), (vec![], vec![near]));
        may(0o000);
        assert!(store.remove_way("b", ACCOUNT).expect("written"));
        assert!(!store.direct_file().exists());
    }

    #[test]
    fn what_an_interrupted_write_left_goes_with_the_sign_out() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let own = "http://127.0.0.1:1";
        store.save(&session("a", ACCOUNT)).expect("saved");
        store.save(&session("a", own)).expect("saved");
        let left = beside(&store.direct_file(), "new");
        // The first write of all was interrupted: there is nothing else yet.
        std::fs::write(&left, "made-up token").expect("written");
        assert!(store.remove_way("a", ACCOUNT).expect("written"));
        assert!(!left.exists() && !store.direct_file().exists());
    }

    /// The first start after an app from before, which did not write how an address was told.
    #[test]
    fn of_those_from_before_only_the_plain_ones_at_home_stay() {
        const OWN: &str = "https://mine.example";
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let others = [
            "https://studio.example",
            "https://desk.tail1234.ts.net",
            "https://192.168.7.2",
            "http://100.80.1.2:3773",
            "http://desk.tail1234.ts.net:3773",
        ];
        let others = others.map(|origin| {
            let mut other = way(origin, "other", 1);
            other.found.tailscale = !origin.contains("studio");
            other
        });
        let stay = ["http://192.168.7.2:3773", "http://desk.lan:3773"];
        let stay = stay.map(|origin| Direct {
            sure: false,
            ..way(origin, "one", 1)
        });
        for id in ["a", "b"] {
            store.save(&session(id, ACCOUNT)).expect("saved");
            store.save(&session(id, OWN)).expect("saved");
        }
        let keep = |id, way: &Direct| store.keep_direct(id, ACCOUNT, way).expect("written");
        assert!(stay.iter().chain(&others).all(|way| keep("a", way)));
        assert!(keep("b", &others[0]));
        let text = std::fs::read_to_string(store.direct_file()).expect("the file");
        let mut all: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        for one in all.as_object_mut().expect("an object").values_mut() {
            for way in one["ways"].as_array_mut().expect("a list") {
                way.as_object_mut().expect("an object").remove("sure");
            }
        }
        std::fs::write(store.direct_file(), all.to_string()).expect("written");
        let servers = std::fs::read(store.file()).expect("the saved servers");

        // They are not used, also before they are off the disk.
        assert_eq!((at(&store, "a"), at(&store, "b")), (stay.to_vec(), vec![]));
        store.settle().expect("written");
        let text = std::fs::read_to_string(store.direct_file()).expect("the file");
        assert!(
            !others.iter().any(|one| text.contains(&one.found.origin)) && !text.contains("\"b\""),
            "{text}"
        );
        assert_eq!(at(&store, "a"), stay);
        let now = std::fs::read(store.file()).expect("the saved servers");
        assert_eq!(now, servers);

        // Paired once more it stays.
        assert!(others.iter().all(|way| keep("b", way)));
        store.settle().expect("written");
        assert_eq!(at(&store, "b"), others);
    }

    /// The machine tells its addresses over the account for the first time since. Later on one stays
    /// also where the machine does not tell it.
    #[test]
    fn one_at_home_from_before_stays_when_the_machine_tells_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.save(&session("a", ACCOUNT)).expect("saved");
        let (near, more) = ("http://192.168.7.2:3773", "http://192.168.7.3:3773");
        let before = |origin| Direct {
            sure: false,
            ..way(origin, "one", 1)
        };
        let new = way("http://192.168.7.4:3773", "one", 1);
        for one in [&before(near), &before(more), &new] {
            assert!(store.keep_direct("a", ACCOUNT, one).expect("written"));
        }
        assert_eq!(at(&store, "a").len(), 3);
        let told = [near.to_owned()];
        store.check_direct("a", &told).expect("written");
        assert_eq!(at(&store, "a"), [way(near, "one", 1), new.clone()]);
        // A running client renews it by what it had.
        let next = Direct {
            sure: false,
            ..way(near, "one", 5)
        };
        store.renew_direct("a", &next).expect("written");
        store.check_direct("a", &[]).expect("written");
        assert_eq!(at(&store, "a"), [way(near, "one", 5), new]);
    }
}
