//! The addresses that a server told itself which was paired by its address or is reached over SSH, and
//! what this device was given for each (`client/learned.rs`): bound to this device's key, so that it opens
//! nothing without that. They go with the saved way that they came over. Beside the saved servers,
//! so that nothing here can harm those, and an app from before leaves it alone.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::direct::written;
use super::{Session, Sessions, Store, Token, beside, bytes_of, remove, write_private};
use crate::connect::{GivenOver, LIVES_FOR};
use crate::routes::Found;
use crate::ssh::over_ssh;
use crate::time::Millis;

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
    /// When the server gave or renewed it last, as far as is known, to the day. It ends unused
    /// ([`LIVES_FOR`]).
    pub(crate) last: Millis,
    /// The first one: the server renews it for that, as it does the one of the pairing.
    #[serde(serialize_with = "written")]
    pub(crate) token: Token,
    /// How it is ended, for one that was given over SSH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) given: Option<GivenBy>,
}

/// What the server calls a session that it gave over SSH. No secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GivenBy {
    pub(crate) session: String,
    /// The one inside of SSH, with which it ends.
    pub(crate) by: String,
}

/// So many sessions are asked for at most, of one server, in the time that one lives unused there: the
/// server has them all in its list of this person's devices, and none is ended from here.
const MOST_MADE: usize = 32;

/// Of one server.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Of {
    ways: Vec<Learned>,
    /// When a session was asked for.
    made: Vec<Millis>,
    #[serde(flatten)]
    put_away: PutAway,
}

/// What the person took away of what a server gives over SSH.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PutAway {
    /// The addresses, for which no session is asked again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) removed: Vec<String>,
    /// The sessions that the server is still to be told of that they are over.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) ends: Vec<ToEnd>,
}

/// Only with the pairing that it came of: after another one it is over, or another device's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ToEnd {
    /// What the server calls it.
    pub(crate) session: String,
    pub(crate) own: String,
    pub(crate) pairing: String,
}

impl Learned {
    /// None for one that was not given over SSH, which is not ended from here.
    pub(crate) fn to_end(&self) -> Option<ToEnd> {
        let given = self.given.as_ref()?;
        Some(ToEnd {
            session: given.session.clone(),
            own: self.own.clone(),
            pairing: self.pairing.clone(),
        })
    }
}

/// What there is of an address after a person ended its session at the server
/// ([`Store::put_ended_away`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AfterEnd {
    /// It is taken away.
    Removed,
    /// Another running app has this one for it since.
    Another(Box<Learned>),
    /// Another running app took it away and has it back, with no session so far.
    Nothing,
}

type All = BTreeMap<String, Of>;

fn is_with(all: &Sessions, environment_id: &str, own: &str) -> bool {
    let known = all.of(environment_id);
    known.is_some_and(|known| known.origins().iter().any(|way| way == own))
}

fn is_over_ssh(all: &Sessions, environment_id: &str) -> bool {
    let known = all.of(environment_id);
    known.is_some_and(|known| known.origins().iter().any(|way| over_ssh(way)))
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
        all.retain(|_, of| *of != Of::default());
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
        let mut ways = all.remove(environment_id).unwrap_or_default().ways;
        ways.retain(|one| one.found.is_used() && is_with(&saved, environment_id, &one.own));
        ways
    }

    /// What the person took away of this server's.
    pub(crate) fn put_away(&self, environment_id: &str) -> PutAway {
        let all = self.all_learned().ok();
        let of = all.and_then(|mut all| all.remove(environment_id));
        of.unwrap_or_default().put_away
    }

    /// The person takes this address away, which the server told over SSH, or has it back. Its session
    /// is not used from then on, and the server is told that it is over.
    pub(crate) fn put_learned_away(
        &self,
        environment_id: &str,
        origin: &str,
        away: bool,
    ) -> io::Result<()> {
        let _lock = self.lock()?;
        if !is_over_ssh(&self.read()?, environment_id) {
            return Ok(());
        }
        let mut all = self.all_learned()?;
        let of = all.entry(environment_id.to_owned()).or_default();
        of.put_away.removed.retain(|one| one != origin);
        if away {
            of.put_away.removed.push(origin.to_owned());
            let gone = of.ways.extract_if(.., |one| one.found.origin == origin);
            let gone = gone.filter_map(|one| one.to_end());
            of.put_away.ends.extend(gone);
        }
        self.write_learned(&mut all)
    }

    /// A person ended this session at the server, so its address counts as taken away. Unless another
    /// running app has dealt with it since: then it is as that one left it.
    pub(crate) fn put_ended_away(
        &self,
        environment_id: &str,
        ended: &Learned,
    ) -> io::Result<AfterEnd> {
        let _lock = self.lock()?;
        let mut all = self.all_learned()?;
        let of = all.entry(environment_id.to_owned()).or_default();
        let origin = &ended.found.origin;
        let Some(at) = { of.ways.iter() }.position(|one| one.found.origin == *origin) else {
            return Ok(match of.put_away.removed.contains(origin) {
                true => AfterEnd::Removed,
                false => AfterEnd::Nothing,
            });
        };
        if of.ways[at].token != ended.token {
            return Ok(AfterEnd::Another(Box::new(of.ways[at].clone())));
        }
        of.ways.remove(at);
        of.put_away.removed.push(origin.clone());
        self.write_learned(&mut all)?;
        Ok(AfterEnd::Removed)
    }

    /// The server knows that this session is over.
    pub(crate) fn has_ended_learned(&self, environment_id: &str, session: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_learned()?;
        if let Some(of) = all.get_mut(environment_id) {
            of.put_away.ends.retain(|one| one.session != session);
        }
        self.write_learned(&mut all)
    }

    /// The session over SSH and what the server gave with it for its other addresses, before that way or
    /// the whole server goes: then none of it is here any more, and the server is told so
    /// ([`GivenOver::end_blocking`]). None: it is not reached over SSH. Read before that, as it goes
    /// with it.
    #[must_use]
    pub fn given_over_ssh(&self, environment_id: &str) -> Option<GivenOver> {
        let all = self.read().ok()?;
        let origins = all.of(environment_id)?.origins();
        let own = origins.iter().find(|way| over_ssh(way))?;
        let mut ways = self.learned_ways(environment_id);
        ways.retain(|one| one.given.is_some());
        Some(GivenOver {
            environment_id: environment_id.to_owned(),
            // Without it the others are still ended.
            session: self.open_way(environment_id, own),
            ways,
        })
    }

    /// Which pairing the way has now. None: there is none, or its token cannot be read now.
    fn pairing(&self, environment_id: &str, own: &str) -> Option<String> {
        let way = self.open_way(environment_id, own)?;
        Some(way.token.digest())
    }

    /// Whether a session may be asked for over this `pairing` at the way `own`, which counts as made
    /// from then on. Not over one that another took the place of, as another running app may have
    /// it, and not without end.
    pub(crate) fn may_learn(
        &self,
        environment_id: &str,
        own: &str,
        pairing: &str,
        now: Millis,
    ) -> io::Result<bool> {
        let _lock = self.lock()?;
        if self.pairing(environment_id, own).as_deref() != Some(pairing) {
            return Ok(false);
        }
        let mut all = self.all_learned()?;
        let made = &mut all.entry(environment_id.to_owned()).or_default().made;
        // Those from a time to come were written by a clock that was wrong.
        made.retain(|at| (0..LIVES_FOR).contains(&(now - at)));
        if made.len() >= MOST_MADE {
            return Ok(false);
        }
        made.push(now);
        self.write_learned(&mut all)?;
        Ok(true)
    }

    /// None was made after all of the one that [`Store::may_learn`] counted then.
    pub(crate) fn made_none(&self, environment_id: &str, then: Millis) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_learned()?;
        if let Some(of) = all.get_mut(environment_id)
            && let Some(at) = of.made.iter().position(|at| *at == then)
        {
            of.made.remove(at);
        }
        self.write_learned(&mut all)
    }

    /// Keeps what an address was given, in the place of what it had. False when the way that it came
    /// over is not saved any more, or was paired anew since, and when the person took it away.
    pub(crate) fn keep_learned(&self, environment_id: &str, way: &Learned) -> io::Result<bool> {
        let _lock = self.lock()?;
        if self.pairing(environment_id, &way.own).as_ref() != Some(&way.pairing) {
            return Ok(false);
        }
        let mut all = self.all_learned()?;
        let of = all.entry(environment_id.to_owned()).or_default();
        if of.put_away.removed.contains(&way.found.origin) {
            of.put_away.ends.extend(way.to_end());
            self.write_learned(&mut all)?;
            return Ok(false);
        }
        let ways = &mut of.ways;
        ways.retain(|one| one.found.origin != way.found.origin);
        ways.push(way.clone());
        self.write_learned(&mut all)?;
        Ok(true)
    }

    /// The server renewed this one then ([`Learned::last`]).
    pub(crate) fn note_learned(&self, environment_id: &str, way: &Learned) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_learned()?;
        let ways = all.get_mut(environment_id).map(|of| &mut of.ways);
        let its =
            |one: &&mut Learned| one.found.origin == way.found.origin && one.token == way.token;
        let Some(one) = ways.into_iter().flatten().find(its) else {
            return Ok(());
        };
        one.last = way.last;
        self.write_learned(&mut all)
    }

    /// This one is of no use any more. One that took its place since stays.
    pub(crate) fn forget_learned(&self, environment_id: &str, way: &Learned) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.all_learned()?;
        if let Some(of) = all.get_mut(environment_id) {
            { &mut of.ways }
                .retain(|one| one.found.origin != way.found.origin || one.token != way.token);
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
        all.retain(|id, _| saved.of(id).is_some());
        for (id, of) in &mut all {
            of.ways.retain(|one| is_with(saved, id, &one.own));
            if !is_over_ssh(saved, id) {
                of.put_away = PutAway::default();
            }
        }
        self.write_learned(&mut all)
    }

    /// The way of this session was paired anew, or it is a new one: what came over another pairing
    /// there goes. Called with the lock held.
    pub(super) fn leave_learned(&self, session: &Session) -> io::Result<()> {
        let mut all = self.all_learned()?;
        let Some(of) = all.get_mut(&session.environment_id) else {
            return Ok(());
        };
        let count = |of: &Of| of.ways.len() + of.put_away.ends.len();
        let (before, now) = (count(of), session.token.digest());
        { &mut of.ways }.retain(|one| one.own != session.origin || one.pairing == now);
        // The server would take the new one for another device, which ends all that this one has.
        { &mut of.put_away.ends }.retain(|one| one.own != session.origin || one.pairing == now);
        if count(of) == before {
            return Ok(());
        }
        self.write_learned(&mut all)
    }

    /// The same for all after a start: an app from before does not know of them. What cannot be read
    /// now says nothing. Called with the lock held.
    pub(super) fn settle_learned(&self) -> io::Result<()> {
        let mut all = self.all_learned()?;
        let mut known = BTreeMap::new();
        let mut left = false;
        for (id, of) in &mut all {
            let mut is_its = |own: &String, pairing: &String| {
                let way = (id.clone(), own.clone());
                let now = known.entry(way).or_insert_with(|| self.pairing(id, own));
                let is_its = now.as_ref().is_none_or(|now| now == pairing);
                left |= !is_its;
                is_its
            };
            of.ways.retain(|one| is_its(&one.own, &one.pairing));
            { &mut of.put_away.ends }.retain(|one| is_its(&one.own, &one.pairing));
        }
        if left {
            self.write_learned(&mut all)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                held: false,
                sure: false,
                account_only: false,
            },
            own: own.to_owned(),
            pairing: session("", own).token.digest(),
            last: 7,
            token: token.into(),
            given: None,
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
    /// By this app, by another running one that has the pairing of before, and by one that does not
    /// know the file.
    #[test]
    fn what_came_over_a_pairing_of_before_goes_and_does_not_come_back() {
        let (_folder, store) = begin();
        let (near, far) = ("http://100.80.1.2:3773", "http://100.80.1.3:3773");
        let old = way(near, OWN, "made-up 1");
        let beside = way(far, OTHER, "made-up 2");
        for one in [&old, &beside] {
            assert!(store.keep_learned("a", one).expect("written"));
        }
        let anew = |token: &str| Session {
            token: token.into(),
            ..session("a", OWN)
        };
        let over = |token: &str, given: &str| Learned {
            pairing: anew(token).token.digest(),
            ..way(near, OWN, given)
        };
        store.save(&session("a", OWN)).expect("saved");
        assert_eq!(store.learned_ways("a").len(), 2, "it is the same pairing");
        store.save_for(&anew("DPoP second"), None).expect("saved");
        assert_eq!(store.learned_ways("a"), std::slice::from_ref(&beside));

        let new = over("DPoP second", "made-up 3");
        assert!(store.keep_learned("a", &new).expect("written"));
        // Another running app goes by the first one.
        assert!(!store.may_learn("a", OWN, &old.pairing, 7).expect("read"));
        assert!(!store.keep_learned("a", &old).expect("read"));
        store.forget_learned("a", &old).expect("written");
        assert_eq!(store.learned_ways("a"), [beside.clone(), new.clone()]);
        assert!(store.may_learn("a", OWN, &new.pairing, 7).expect("written"));

        assert!(store.renew(&anew("DPoP third")).expect("saved"));
        assert_eq!(store.learned_ways("a"), std::slice::from_ref(&beside));
        let new = over("DPoP third", "made-up 4");
        assert!(store.keep_learned("a", &new).expect("written"));

        let aside = std::fs::read(store.learned_file()).expect("the file");
        store.save(&anew("DPoP fourth")).expect("saved");
        std::fs::write(store.learned_file(), aside).expect("written");
        store.settle().expect("a start");
        assert_eq!(store.learned_ways("a"), [beside]);
    }

    #[test]
    fn so_many_are_asked_for_and_more_only_once_those_have_ended_unused() {
        let (_folder, store) = begin();
        let pairing = session("", OWN).token.digest();
        let may = |id: &str, now| store.may_learn(id, OWN, &pairing, now).expect("written");
        for at in 0..32 {
            assert!(may("a", at));
        }
        assert!(!may("a", 40));
        assert!(may("b", 40), "another server");
        store.made_none("a", 5).expect("written");
        assert!(may("a", 40) && !may("a", 41));
        // The first of them ended.
        assert!(!may("a", LIVES_FOR - 1));
        assert!(may("a", LIVES_FOR) && !may("a", LIVES_FOR));
        // As many as ever, and it stays so when the way is paired anew. It goes with the server.
        store.save(&session("a", OWN)).expect("saved");
        assert!(!may("a", LIVES_FOR));
        store.remove("a").expect("removed");
        store.save(&session("a", OWN)).expect("saved");
        assert!(may("a", LIVES_FOR));
    }

    #[test]
    fn what_was_taken_away_stays_away_and_is_ended() {
        const SSH: &str = "http://0123456789abcdef.ssh.invalid";
        let (_folder, store) = begin();
        store.add_way(&session("a", SSH)).expect("added");
        let near = "https://desk.tail1234.ts.net";
        let one = Learned {
            given: Some(GivenBy {
                session: "given".to_owned(),
                by: "first".to_owned(),
            }),
            ..way(near, SSH, "made-up 1")
        };
        assert_eq!(store.given_over_ssh("a").expect("SSH").ways, []);
        assert!(store.keep_learned("a", &one).expect("written"));
        assert_eq!(store.learned_ways("a"), std::slice::from_ref(&one));
        let given = store.given_over_ssh("a").expect("one");
        assert_eq!(given.ways, std::slice::from_ref(&one));

        store.put_learned_away("a", near, true).expect("written");
        assert_eq!(store.learned_ways("a"), []);
        let mut now = PutAway {
            removed: vec![near.to_owned()],
            ends: vec![one.to_end().expect("over SSH")],
        };
        assert_eq!(store.put_away("a"), now);
        // It was on its way.
        assert!(!store.keep_learned("a", &one).expect("written"));
        assert_eq!(store.learned_ways("a"), []);
        store.has_ended_learned("a", "given").expect("written");
        now.ends.clear();
        assert_eq!(store.put_away("a"), now);

        store.put_learned_away("a", near, false).expect("written");
        assert!(store.keep_learned("a", &one).expect("written"));
        // With the way over SSH all of it goes.
        store.put_learned_away("a", near, true).expect("written");
        assert!(store.remove_way("a", SSH).expect("written"));
        assert_eq!(store.put_away("a"), PutAway::default());
        store.put_learned_away("a", near, true).expect("read");
        assert_eq!(store.put_away("a"), PutAway::default(), "there is none");
        assert!(store.given_over_ssh("a").is_none());
    }

    /// Another running app may have taken it away and had it back meanwhile.
    #[test]
    fn one_that_a_person_ended_is_taken_away_unless_another_app_has_dealt_with_it() {
        const SSH: &str = "http://0123456789abcdef.ssh.invalid";
        let (_folder, store) = begin();
        store.add_way(&session("a", SSH)).expect("added");
        let near = "https://desk.tail1234.ts.net";
        let (old, new) = (way(near, SSH, "made-up 1"), way(near, SSH, "made-up 2"));
        let ends = || store.put_ended_away("a", &old).expect("written");
        assert!(store.keep_learned("a", &old).expect("written"));
        assert_eq!(ends(), AfterEnd::Removed);
        assert_eq!(store.put_away("a").removed, [near]);
        assert_eq!(store.learned_ways("a"), []);
        assert_eq!(ends(), AfterEnd::Removed);
        assert_eq!(store.put_away("a").removed, [near], "once");

        store.put_learned_away("a", near, false).expect("written");
        assert_eq!(ends(), AfterEnd::Nothing);
        assert!(store.keep_learned("a", &new).expect("written"));
        assert_eq!(ends(), AfterEnd::Another(Box::new(new.clone())));
        assert_eq!(store.learned_ways("a"), [new]);
        assert_eq!(store.put_away("a"), PutAway::default());
    }

    #[test]
    fn what_waits_for_its_end_goes_when_the_way_over_ssh_is_paired_anew() {
        const SSH: &str = "http://0123456789abcdef.ssh.invalid";
        let near = "https://desk.tail1234.ts.net";
        // By this app, and by one from before, which is seen at the next start.
        for by_this in [true, false] {
            let (_folder, store) = begin();
            store.add_way(&session("a", SSH)).expect("added");
            let one = Learned {
                given: Some(GivenBy {
                    session: "given".to_owned(),
                    by: "first".to_owned(),
                }),
                ..way(near, SSH, "made-up 1")
            };
            assert!(store.keep_learned("a", &one).expect("written"));
            store.put_learned_away("a", near, true).expect("written");
            // The same one, saved once more.
            store.renew(&session("a", SSH)).expect("written");
            store.settle().expect("settled");
            assert_eq!(store.put_away("a").ends.len(), 1);
            let anew = Session {
                token: "made-up anew".into(),
                ..session("a", SSH)
            };
            if by_this {
                store.renew(&anew).expect("written");
            } else {
                store.renew_held(&anew).expect("written");
                store.settle().expect("settled");
            }
            let now = store.put_away("a");
            assert_eq!(now.ends, []);
            assert_eq!(now.removed, [near], "the person said so");
        }
    }

    #[test]
    fn when_it_was_renewed_is_noted_for_the_same_one_alone() {
        let (_folder, store) = begin();
        let one = way("http://100.80.1.2:3773", OWN, "made-up 1");
        let mut later = Learned {
            last: 9,
            ..one.clone()
        };
        store.note_learned("a", &later).expect("read");
        assert_eq!(store.learned_ways("a"), [], "it is not there");
        assert!(store.keep_learned("a", &one).expect("written"));
        store.note_learned("a", &later).expect("written");
        assert_eq!(store.learned_ways("a"), std::slice::from_ref(&later));
        (later.last, later.token) = (11, "made-up 2".into());
        store.note_learned("a", &later).expect("read");
        assert_eq!(store.learned_ways("a")[0].last, 9);
    }
}
