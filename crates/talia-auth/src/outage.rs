//! Devices of Talia Connect while its account service is out: talia's own, not upstream's.
//!
//! A device that the service vouched for gets a session of an hour, and asks the service for the
//! next one. While the service cannot be reached, this server gives the next one itself, to a
//! device that comes with its last session and the key of that, for a day after the last yes of the
//! service at most.
//!
//! **What this gives access to.** Nothing that the session before it did not: it is that session,
//! which ends later. Each time all of this has to hold:
//!
//! - the proof is by the key of the session, and new;
//! - the service vouched for that session less than [`MOST`] ago, for the link this server has now;
//! - neither the session nor the device was revoked here;
//! - this server itself finds the service out ([`ConnectOutage`]). What the device says does not
//!   count. Whoever can keep this machine's line full can still make it look so.
//!
//! **What it does not give access to.** A session that goes on so
//!
//! - makes no code, approves nobody and is given no more rights ([`Core::may_let_in`],
//!   [`GoingOn`]): what it would leave behind would last longer than it. It can still take access
//!   away;
//! - makes or changes no webhook and turns no scheduled task on (`scopes::lets_in`).
//!
//! The day is the end of the session. The signed addresses of files (about an hour) and of uploads (ten
//! minutes) ask for no session: one that was made just before the end works until its own time is
//! over, as ever.
//!
//! **The public tunnel.** All of it holds there as at any other address, so what comes that way has
//! neither more nor less. Whoever is at the other end of the internet can send requests: without the
//! key of a session that this server signed none of them is worth a look at the data or a question
//! to the service ([`Core::of_device`]), and none changes anything for the device that has it.
//!
//! **Where T3 Code is stricter.** Its machine also asks for a token of the sign-in service (Clerk)
//! that shows that the device is still signed in there. Ours cannot: that service does not know when
//! an app of ours was signed out, only the account service does, and the app's own token there opens
//! the whole account, so it must not be sent to a machine. So a device that was signed out in the
//! account stays in until the day is over, from anywhere, unless it is revoked here.
//!
//! **What is not held back.** With a terminal, an agent or a scheduled task a person can leave behind
//! on the machine whatever they like, as with any session, and the list of the tasks shows the
//! addresses of the webhooks that are there.
//!
//! The time of the yes is never moved: only the service gives another one, with another session.
//!
//! **The clock.** The day is counted on a clock that does not go back ([`Steady`]): the one of the
//! machine, and what it has gone back by in small steps. When it goes back by more than [`SLACK`]
//! nobody can say how much time passed, while the machine slept or was off, so every yes from
//! before is forgotten then.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use rusqlite::{Connection, Row, params};
use talia_prims::DateTimeUtc;
use talia_store::{FromRow, Query, WriteTx};

use crate::connect::CONNECT_SUBJECT;
use crate::core::{Core, Issued, MINUTE, later, live};
use crate::dpop;
use crate::error::{AuthError, Ended, Result};
use crate::rows::{self, Session};

/// How long a yes of the service is good for, whatever happens.
const MOST: i64 = 24 * 60 * MINUTE;
/// Two clocks that are read within this were read at one moment.
const AT_ONCE: Duration = Duration::from_secs(1);
/// How long a session lasts from each renewal: so soon the service is looked for again.
const LASTS: i64 = 10 * MINUTE;
/// A clock may be put right by this much.
const SLACK: i64 = 2 * MINUTE;
/// How often the time is written down while devices ask for things.
const NOTE_EVERY: Duration = Duration::from_mins(5);

/// Whether the account service is out. `talia-connect` provides it.
#[async_trait]
pub trait ConnectOutage: Send + Sync {
    /// The link this server has with an account now, by a name that no other link has: the one that
    /// [`crate::ConnectDevice::link`] gives. None without one, or when the service no longer knows
    /// it.
    async fn link(&self) -> Option<String>;

    /// Asks the service of the link, now: true only when there is no answer, also not to a second
    /// question, or one that says that the service itself is broken.
    async fn is_out(&self) -> bool;
}

/// The last look at the clock.
#[derive(Clone, Copy)]
struct Looked {
    /// What [`Core::look`] said.
    steady: i64,
    /// Since the start of this process.
    since: Duration,
}

#[derive(Default)]
struct Seen {
    last: Option<Looked>,
    noted: Option<Duration>,
}

/// A clock that does not go back, also over a restart.
#[derive(Default)]
pub(crate) struct Steady(Mutex<Seen>);

/// The sessions that go on without the service, and those before them of the same devices: a socket
/// goes by the name of the one it was opened with. In memory, because a socket's calls are looked at
/// without the database. A server that starts has no sockets, and each new one is noted.
#[derive(Default)]
pub(crate) struct GoingOn(Mutex<HashSet<String>>);

impl GoingOn {
    pub(crate) fn has(&self, session: &str) -> bool {
        self.sessions().contains(session)
    }

    pub(crate) fn note(&self, session: &str) {
        self.sessions().insert(session.to_owned());
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Time {
    steady: i64,
    /// By how much it is ahead of the machine's clock.
    ahead: i64,
    /// The machine's clock went back so far that `steady` may be too early.
    went_back: bool,
}

struct Noted {
    seen: i64,
    ahead: i64,
}

impl FromRow for Noted {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            seen: row.get(0)?,
            ahead: row.get(1)?,
        })
    }
}

/// What the service said of a session.
struct Yes {
    link: String,
    said_at: i64,
    ends_at: Option<i64>,
}

impl FromRow for Yes {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            link: row.get(0)?,
            said_at: row.get(1)?,
            ends_at: row.get(2)?,
        })
    }
}

struct Text(String);

impl FromRow for Text {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// Makes the tables, which only talia has.
///
/// `talia_connect_yes`: when the service vouched for a code, and then for the session that was got
/// with it, on the steady clock, and for which link. `ends_at` is set once that session goes on
/// without the service, and is where it ends, on the same clock.
pub(crate) fn prepare(tx: &WriteTx<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS talia_connect_yes (id TEXT NOT NULL PRIMARY KEY, \
         link TEXT NOT NULL, said_at INTEGER NOT NULL, ends_at INTEGER); \
         CREATE TABLE IF NOT EXISTS talia_connect_clock (one INTEGER NOT NULL PRIMARY KEY \
         CHECK (one = 1), seen INTEGER NOT NULL, ahead INTEGER NOT NULL);",
    )?;
    Ok(())
}

/// False in data that only an older talia or upstream's server has written to.
fn is_prepared(conn: &Connection) -> Result<bool> {
    let row: Option<Text> = conn.first(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'talia_connect_yes'",
        [],
    )?;
    Ok(row.is_some())
}

/// The sessions that the device with `key` had from the service.
fn sessions_of(conn: &Connection, key: &str) -> Result<Vec<String>> {
    let found: Vec<Text> = conn.all(
        "SELECT session_id FROM auth_sessions WHERE proof_key_thumbprint = ?1 AND subject = ?2",
        [key, CONNECT_SUBJECT],
    )?;
    Ok(found.into_iter().map(|Text(id)| id).collect())
}

fn yes_of(conn: &Connection, id: &str) -> Result<Option<Yes>> {
    Ok(conn.first(
        "SELECT link, said_at, ends_at FROM talia_connect_yes WHERE id = ?1",
        [id],
    )?)
}

impl Core {
    /// What both clocks say at one moment. When this process stood still between the two, one would
    /// seem to have gone back.
    fn both_clocks(&self) -> (i64, Duration) {
        let clock = &self.env.clock;
        let mut before = clock.monotonic();
        loop {
            let wall = self.now().millis();
            let after = clock.monotonic();
            if after.saturating_sub(before) < AT_ONCE {
                return (wall, after);
            }
            before = after;
        }
    }

    fn look(&self, conn: &Connection) -> Result<Time> {
        let noted: Option<Noted> = conn.first(
            "SELECT seen, ahead FROM talia_connect_clock WHERE one = 1",
            [],
        )?;
        // In turns, so that nobody comes with an earlier time after a later one was seen.
        let mut seen = self.steady.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (wall, since) = self.both_clocks();
        let ahead = noted.as_ref().map_or(0, |noted| noted.ahead);
        let shown = wall.saturating_add(ahead);
        let ran = seen.last.map(|last| {
            let ran = since.saturating_sub(last.since).as_millis();
            let ran = i64::try_from(ran).unwrap_or(i64::MAX);
            last.steady.saturating_add(ran)
        });
        let least = noted.map(|noted| noted.seen).max(ran).unwrap_or(shown);
        let went_back = shown.saturating_add(SLACK) < least;
        let steady = shown.max(least);
        // Not when it went back: that has to be found again until it is written down.
        if !went_back {
            seen.last = Some(Looked { steady, since });
        }
        Ok(Time {
            steady,
            ahead: steady.saturating_sub(wall),
            went_back,
        })
    }

    /// The time, which is written down with `tx`. If the clock went back too far, what the service
    /// said before is gone and what went by it ends.
    fn note_time(self: &Arc<Self>, tx: &mut WriteTx<'_>) -> Result<Time> {
        let time = self.look(tx)?;
        if time.went_back {
            tracing::warn!(
                "the clock of this machine went back: devices of Talia Connect are not let in \
                 without its account service until that has vouched for them again"
            );
            self.end_outlasting(tx, None)?;
        }
        tx.run(
            "INSERT INTO talia_connect_clock (one, seen, ahead) VALUES (1, ?1, ?2) \
             ON CONFLICT (one) DO UPDATE SET seen = excluded.seen, ahead = excluded.ahead",
            params![time.steady, time.ahead],
        )?;
        Ok(time)
    }

    /// Whether it is time to write down the time, which a device that asks for something is the
    /// occasion for. True once for each time.
    pub(crate) fn time_is_due(&self) -> bool {
        let now = self.env.clock.monotonic();
        let mut seen = self.steady.0.lock().unwrap_or_else(PoisonError::into_inner);
        let is_due = { seen.noted }.is_none_or(|then| now.saturating_sub(then) >= NOTE_EVERY);
        if is_due {
            seen.noted = Some(now);
        }
        is_due
    }

    /// Writes down the time, if anything goes by it.
    pub(crate) fn keep_time(self: &Arc<Self>, tx: &mut WriteTx<'_>) -> Result<()> {
        let any: Option<Text> = tx.first("SELECT id FROM talia_connect_yes LIMIT 1", [])?;
        if any.is_some() {
            self.note_time(tx)?;
        }
        Ok(())
    }

    /// The service vouches for the device that gets the code `code`, now.
    pub(crate) fn note_yes(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        code: &str,
        link: &str,
    ) -> Result<()> {
        let time = self.note_time(tx)?;
        // Not as soon as they are good for nothing: `ends_at` still ends a session.
        tx.run(
            "DELETE FROM talia_connect_yes WHERE said_at <= ?1",
            [time.steady.saturating_sub(2 * MOST)],
        )?;
        tx.run(
            "INSERT OR REPLACE INTO talia_connect_yes (id, link, said_at) VALUES (?1, ?2, ?3)",
            params![code, link, time.steady],
        )?;
        Ok(())
    }

    /// The device with `key` got `session` for `code`. The time stays that of the service's yes.
    /// What the device has by other addresses is no longer shown as going on without the service.
    pub(crate) fn yes_is_of(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        code: &str,
        session: &str,
        key: &str,
    ) -> Result<()> {
        tx.run(
            "UPDATE talia_connect_yes SET id = ?2 WHERE id = ?1",
            params![code, session],
        )?;
        tx.run(
            "UPDATE talia_connect_yes SET ends_at = NULL WHERE id <> ?1 AND id IN \
             (SELECT session_id FROM auth_sessions WHERE proof_key_thumbprint = ?2)",
            params![session, key],
        )?;
        let (core, sessions) = (Arc::clone(self), sessions_of(tx, key)?);
        tx.after_commit(move || {
            let mut going_on = core.going_on.sessions();
            for id in &sessions {
                going_on.remove(id);
            }
        });
        Ok(())
    }

    /// Whether session `id` went on without the service and is over by the steady clock, or by a
    /// clock that cannot be trusted. The session's row goes by the clock of the machine alone.
    pub(crate) fn is_outlasted(&self, conn: &Connection, id: &str) -> Result<bool> {
        let Some(ends_at) = yes_of(conn, id)?.and_then(|yes| yes.ends_at) else {
            return Ok(false);
        };
        let time = self.look(conn)?;
        Ok(time.went_back || ends_at <= time.steady)
    }

    /// Whether `session` goes on without the service. An error when it is over for that.
    pub(crate) fn is_without_service(&self, conn: &Connection, session: &Session) -> Result<bool> {
        if session.subject != CONNECT_SUBJECT {
            return Ok(false);
        }
        if self.is_outlasted(conn, &session.id)? {
            return Err(AuthError::Ended(Ended::Expired));
        }
        Ok(yes_of(conn, &session.id)?.is_some_and(|yes| yes.ends_at.is_some()))
    }

    /// Whether the service vouched for `session`, which can go on without it then.
    pub(crate) fn can_go_on(&self, conn: &Connection, session: &Session) -> Result<bool> {
        Ok(session.subject == CONNECT_SUBJECT && yes_of(conn, &session.id)?.is_some())
    }

    /// The session `caller`, which is about to give access that can last longer than itself: to
    /// another device, or to its own. It is read again in here: one that was revoked a moment ago
    /// gives nothing, nor does one that goes on without the service.
    pub(crate) fn may_let_in(&self, conn: &Connection, caller: &str) -> Result<Session> {
        let session = live(conn, caller, self.now())?;
        if self.is_without_service(conn, &session)? {
            return Err(AuthError::WithoutService);
        }
        Ok(session)
    }

    /// Until when at most session `id` can go on without the service, if it does now.
    pub(crate) fn goes_on_until(&self, conn: &Connection, id: &str) -> Result<Option<DateTimeUtc>> {
        if !is_prepared(conn)? {
            return Ok(None);
        }
        let Some(yes) = yes_of(conn, id)?.filter(|yes| yes.ends_at.is_some()) else {
            return Ok(None);
        };
        let time = self.look(conn)?;
        let is_over = time.went_back || yes.ends_at.is_some_and(|end| end <= time.steady);
        let end = yes.said_at.saturating_add(MOST).saturating_sub(time.ahead);
        Ok(DateTimeUtc::from_millis(end).filter(|_| !is_over))
    }

    /// Which session `token` is of, when this server signed it for the key of `proof` and for a
    /// device of Talia Connect. It takes no look at the data.
    pub(crate) fn of_device(&self, token: &str, proof: &dpop::Proof) -> Result<String> {
        let claims = self.signer.session(token)?;
        if claims.sub != CONNECT_SUBJECT || claims.jkt.as_ref() != Some(&proof.thumbprint) {
            let why = "not a session of this device of Talia Connect";
            return Err(AuthError::Invalid(why));
        }
        Ok(claims.sid.as_str().to_owned())
    }

    /// The session of `token`, when the device with the key of `proof` had it from the service and
    /// is still let in here.
    fn session_of_device(
        &self,
        tx: &WriteTx<'_>,
        token: &str,
        proof: &dpop::Proof,
    ) -> Result<Session> {
        let id = self.of_device(token, proof)?;
        let refused = |why| Err(AuthError::Invalid(why));
        let Some(row) = rows::session(tx, &id)? else {
            return refused("unknown session");
        };
        if row.revoked_at.is_some() {
            return Err(AuthError::Ended(Ended::Revoked));
        }
        if row.subject != CONNECT_SUBJECT || !rows::is_trusted(tx, &proof.thumbprint)? {
            return refused("a device that is not let in here");
        }
        Ok(row)
    }

    /// How long the yes for `session` is still good at `time`, for the link `link`.
    fn left(tx: &WriteTx<'_>, session: &Session, link: &str, time: &Time) -> Result<i64> {
        let refused = |why| Err(AuthError::Invalid(why));
        let Some(yes) = yes_of(tx, &session.id)? else {
            return refused("Talia Connect did not vouch for this session");
        };
        if yes.link != link {
            return refused("a session from another link with Talia Connect");
        }
        let left = MOST - time.steady.saturating_sub(yes.said_at);
        if left <= 0 {
            return Err(AuthError::Ended(Ended::Expired));
        }
        Ok(left)
    }

    /// Whether the device may ask for the session of `token` to go on. Its proof is spent, so that
    /// each lets this server ask the service once. False when the clock went back: no error, which
    /// would take back that everything ended by that.
    pub(crate) fn asks_to_outlast(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        token: &str,
        proof: &dpop::Proof,
        link: &str,
    ) -> Result<bool> {
        let session = self.session_of_device(tx, token, proof)?;
        let time = self.note_time(tx)?;
        if time.went_back {
            return Ok(false);
        }
        Self::left(tx, &session, link, &time)?;
        self.use_proof(proof)?;
        Ok(true)
    }

    /// A new token for the session of `token`, which goes on, and the end of the day that it can go
    /// on for. Call it when the service is out and the proof was spent: all else is checked again.
    pub(crate) fn outlast(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        token: &str,
        proof: &dpop::Proof,
        link: &str,
    ) -> Result<(Issued, i64)> {
        let row = self.session_of_device(tx, token, proof)?;
        let time = self.note_time(tx)?;
        let left = Self::left(tx, &row, link, &time)?;
        let (now, lasts) = (self.now(), left.min(LASTS));
        let expires_at = later(now, lasts);
        tx.run(
            "UPDATE talia_connect_yes SET ends_at = ?2 WHERE id = ?1",
            params![row.id, time.steady.saturating_add(lasts)],
        )?;
        if !rows::extend_session(tx, &row.id, expires_at)? {
            return Err(AuthError::Ended(Ended::Revoked));
        }
        let token = self.signed_again(token, now, expires_at)?;
        let change = self.listed(tx, &row.id)?;
        self.announce(tx, change.into_iter().collect());
        let (core, sessions) = (Arc::clone(self), sessions_of(tx, &proof.thumbprint)?);
        tx.after_commit(move || core.going_on.sessions().extend(sessions));
        let issued = Issued {
            token,
            method: row.method,
            scopes: row.scopes,
            expires_at,
        };
        Ok((issued, left))
    }

    /// Ends every session that goes on without the service, but for those of `link`: the service
    /// has said no, or there is another one now.
    pub(crate) fn end_outlasting(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        link: Option<&str>,
    ) -> Result<()> {
        let ended: Vec<Text> = tx.all(
            "SELECT id FROM talia_connect_yes WHERE ends_at IS NOT NULL AND link IS NOT ?1",
            [link],
        )?;
        for Text(id) in ended {
            self.end_session(tx, &id)?;
        }
        tx.run("DELETE FROM talia_connect_yes WHERE link IS NOT ?1", [link])?;
        Ok(())
    }

    /// The names of the devices that are let in without the service now, and until when at most.
    pub(crate) fn outlasting(&self, conn: &Connection) -> Result<Vec<(String, DateTimeUtc)>> {
        if !is_prepared(conn)? {
            return Ok(Vec::new());
        }
        let ids: Vec<Text> = conn.all(
            "SELECT id FROM talia_connect_yes WHERE ends_at IS NOT NULL",
            [],
        )?;
        let mut found = Vec::new();
        for Text(id) in ids {
            let row = rows::session(conn, &id)?.filter(|row| row.revoked_at.is_none());
            let until = self.goes_on_until(conn, &id)?;
            if let Some((row, until)) = row.zip(until) {
                let client = row.client;
                let name = client.os.or(client.label).unwrap_or_default();
                found.push((name, until));
            }
        }
        Ok(found)
    }
}
