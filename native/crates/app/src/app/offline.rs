//! The local copy of the list and the last threads, and why there is no connection: what the banner
//! over the message field needs to know beside the connection itself.

use std::time::{Duration, Instant};

use rune::Tx;
use talia_native_client::View;
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::failure::{Cause, Class, Failure, Hop, OverSsh, Stop};
use talia_native_client::glance::Link;
use talia_native_client::offline::details::{Around, advice, copied};
use talia_native_client::offline::{awaiting, countdown, headline, in_short, meanwhile};
use talia_native_client::time::Millis;
use talia_native_client::updates;

use super::first_run::Trouble;
use super::notices::Notice;
use super::ssh::again::Told;
use super::{App, Main, Screen, Server};

/// How long the app that closes waits for the copy to be written.
const LAST_WRITE: Duration = Duration::from_millis(500);

/// A reconnect that is quicker than this is not spoken of (`ENVIRONMENT_RECONNECT_WARNING_GRACE_MS`).
const GRACE: Millis = 2_000;

/// How long a server is away before it can be switched off from the banner (`DISCONNECT_DELAY_MS`).
const AWAY_LONG: Millis = 20_000;

#[derive(Default)]
pub struct State {
    /// The connection as of the last look.
    seen: Option<Connection>,
    /// Since when it has been connecting or waiting without a break.
    since: Option<Millis>,
    /// Since when it has not been connected, whatever became of the attempts.
    away: Option<Millis>,
    /// It was connected before that, and has not been given up.
    was_connected: bool,
    /// When the next attempt comes.
    retry_at: Option<Millis>,
    /// Not reached for more than a moment: a second attempt failed too, or none helps. Until it is
    /// connected, as each look at the window begins the attempts anew.
    lost: bool,
    /// Why the last attempt failed, for while the next one is under way.
    reason: Option<Failure>,
    /// The same, or that nothing can be tried, where this computer's own network explains it.
    here: Option<Failure>,
    /// That was so at some time since it was last connected or given up.
    blamed: bool,
    /// It was given up, and somebody has it tried again: what was wrong may be over.
    anew: bool,
    /// "Details" of it stand open, here and in the row of the server.
    details: bool,
    /// The connection changed, and the next tick says when: to the next attempt from then.
    changed: Option<Millis>,
    now: Millis,
    /// The thread that was opened from the list of the copy, and not by the user.
    picked: Option<String>,
    /// Why the server on this computer does not run, when that is this one.
    pub(crate) trouble: Option<Trouble>,
    /// How it is with the connection over SSH, where that is the only way and is not there.
    over_ssh: Option<Told>,
}

/// What the banner says.
pub struct Banner {
    pub title: String,
    /// "Trying again in 4s", while an attempt is waited for.
    pub countdown: Option<String>,
    pub headline: Option<String>,
    /// Beside the title: why in a few words, for the closed notice only, or how the device is approved.
    pub reason: Option<String>,
    /// What to try first.
    pub advice: Option<String>,
    /// The server has to be asked again by hand: nothing happens by itself.
    pub blocked: bool,
    /// Somebody has to approve this device on the machine, and nothing is wrong.
    pub awaits: bool,
    /// "Pair again" is a way out.
    pub pair: bool,
    /// Signing in to Talia Connect is a way out.
    pub sign_in: bool,
    /// Nothing has failed yet, so there is nothing to hurry.
    pub first: bool,
    pub trouble: Option<Trouble>,
    /// It has been away for a while, and the person may want to be left alone with it. Not for this
    /// computer's own server, which is not switched off so.
    pub disconnects: bool,
}

/// The code first: the closed notice has room for no more than a few words.
fn approval(why: &Failure) -> String {
    match &why.code {
        Some(code) => format!("The code is {}. {}", code.as_str(), why.words),
        None => why.words.clone(),
    }
}

impl App {
    /// "Details" of the connection to a server, shown or not.
    pub(crate) fn toggle_connection_details(&mut self, id: &str, _: &mut Tx) {
        if let Some(main) = self.server_mut(id) {
            main.toggle_details();
        }
    }

    /// "Copy diagnostics": onto the clipboard and nowhere else.
    pub(crate) fn copy_diagnostics(&mut self, id: &str, tx: &mut Tx) {
        let Some(main) = self.server_mut(id) else {
            return;
        };
        let Some(why) = main.why_unconnected() else {
            return;
        };
        tx.copy(copied(&main.environment, why, &main.around()));
        if let Some(main) = self.main_mut() {
            main.notify(Notice::success("Diagnostics copied"));
        }
    }

    /// The app closes: what each server's copy waits to write goes to the disk now, and what was
    /// last asked of each server leaves.
    pub(crate) fn keep_before_quit(&mut self) {
        let mut mains: Vec<&mut Main> = self.machines.every_parked().collect();
        if let Screen::Main(main) = &mut self.screen {
            mains.push(main);
        }
        mains.iter_mut().for_each(|main| main.keep_page_heights());
        let written: Vec<_> = { mains.into_iter() }
            .filter_map(|main| match &mut main.server {
                Server::Live(client) => Some(client.keep_now()),
                Server::Scripted(_) => None,
            })
            .collect();
        let end = Instant::now() + LAST_WRITE;
        for written in written {
            // A copy that is not written in time is one start older.
            let left = || end.saturating_duration_since(Instant::now());
            while written.recv_timeout(left()).is_ok() {}
        }
    }
}

impl Main {
    /// The thread to open now that the list says something: the first one, when none is open. A
    /// choice made from the kept list is made again from the server's, unless the user has done
    /// something with it: another thread may be newest, or this one gone.
    pub(super) fn thread_to_open(&mut self) -> Option<String> {
        let shell = &self.view.shell;
        let again = !shell.copied
            && shell.loaded
            && self.offline.picked.take().is_some_and(|picked| {
                self.selected.as_ref() == Some(&picked)
                    && self.draft.text.is_empty()
                    && self.pictures().is_empty()
                    && self.files().is_empty()
            });
        // Where nothing is open now, the user closed it.
        if !again && (self.selected.is_some() || self.has_tabs()) {
            return None;
        }
        let first = self.first_to_open()?;
        if self.view.shell.copied {
            self.offline.picked = Some(first.clone());
        }
        (self.selected.as_ref() != Some(&first)).then_some(first)
    }

    /// The user has chosen a thread.
    pub(super) fn chose_thread(&mut self, thread: &str) {
        self.offline.picked = None;
        self.close_background_work();
        self.close_native_work();
        self.arrived();
        self.thread_chosen(thread);
    }

    /// Before another view is drawn.
    pub(crate) fn connection_changes(&mut self, view: &View) {
        let was_connected = self.is_connected();
        let offline = &mut self.offline;
        if offline.seen.as_ref() == Some(&view.connection) {
            return;
        }
        offline.was_connected |= was_connected;
        offline.seen = Some(view.connection.clone());
        offline.retry_at = None;
        offline.changed = Some(Millis::try_from(view.retry_in.as_millis()).unwrap_or(0));
        match &view.connection {
            Connection::Connected { .. } => {
                offline.since = None;
                offline.away = None;
                offline.blamed = false;
                offline.reason = None;
                offline.anew = false;
                offline.changed = None;
                offline.lost = false;
                offline.details = false;
            }
            Connection::Waiting { reason, failures } => {
                offline.reason = Some(reason.clone());
                offline.anew = false;
                offline.lost |= *failures > 1;
            }
            Connection::Connecting { .. } => {}
            Connection::Blocked { reason, .. } => {
                offline.reason = Some(reason.clone());
                offline.anew = true;
                offline.blamed = false;
                offline.lost = true;
                offline.was_connected = false;
            }
        }
    }

    /// Up to when the time of what works is told. Without a connection nobody knows whether it still
    /// works, and so it stands where it was when the line went.
    #[must_use]
    pub fn counted_at(&self, now: Millis) -> Millis {
        let went = self.offline.away.filter(|_| !self.is_connected());
        went.map_or(now, |went| went.min(now))
    }

    /// For a scene: it is away since then.
    pub(crate) fn away_since(&mut self, since: Millis) {
        self.offline.away = Some(since);
    }

    /// How it is with SSH under this server's connection. True when that is something new.
    pub(crate) fn told_of_ssh(&mut self, told: Option<Told>) -> bool {
        let is_new = self.offline.over_ssh != told;
        self.offline.over_ssh = told;
        is_new
    }

    /// What SSH is waited for, while there is no more to say of the server behind it.
    fn ssh_instead(&self) -> Option<&Told> {
        let waits = matches!(
            self.view.connection,
            Connection::Connecting { .. } | Connection::Waiting { .. }
        );
        self.offline.over_ssh.as_ref().filter(|_| waits)
    }

    pub(crate) fn waits_for_ssh(&self) -> bool {
        self.ssh_instead().is_some()
    }

    /// How the server's connection stands. The client of one over SSH goes on trying the door on this
    /// computer, which says nothing of whether anybody tries to get to the machine.
    pub(crate) fn standing(&self) -> &Connection {
        match self.ssh_instead() {
            Some(told) => &told.state,
            None => &self.view.connection,
        }
    }

    fn retry_at(&self) -> Option<Millis> {
        match self.ssh_instead() {
            Some(told) => told.at,
            None => self.offline.retry_at,
        }
    }

    /// An attempt to connect has failed and none has succeeded since. The first attempt after the
    /// start of the app and after a wake does not count: it mostly succeeds at once.
    pub(crate) fn is_away(&self) -> bool {
        !self.is_connected() && self.why_unconnected().is_some()
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.offline.lost
    }

    /// The line is gone for no longer than a moment, in which nothing is said of it.
    pub(super) fn was_just_connected(&self, now: Millis) -> bool {
        let State {
            was_connected,
            away,
            ..
        } = self.offline;
        was_connected && away.is_none_or(|since| now - since < GRACE)
    }

    /// The time, for the grace and the countdown.
    pub(crate) fn offline_tick(&mut self, now: Millis) {
        let offline = &mut self.offline;
        offline.now = now;
        let Some(retry_in) = offline.changed.take() else {
            return;
        };
        offline.away.get_or_insert(now);
        match offline.seen {
            Some(Connection::Blocked { .. }) => offline.since = None,
            Some(Connection::Waiting { .. }) => {
                offline.since.get_or_insert(now);
                offline.retry_at = Some(now + retry_in);
            }
            _ => {
                offline.since.get_or_insert(now);
            }
        }
    }

    /// When the banner says something else by itself.
    pub(crate) fn offline_changes_at(&self, now: Millis) -> Option<Millis> {
        let grace = self.offline.since.map(|since| since + GRACE);
        let long = self.offline.away.map(|since| since + AWAY_LONG);
        let second =
            { self.retry_at().filter(|at| *at > now) }.map(|at| now + (at - now - 1) % 1_000 + 1);
        let [grace, long] = [grace, long].map(|end| end.filter(|end| *end > now));
        [grace, long, second].into_iter().flatten().min()
    }

    /// Why there is no connection. While the next attempt is under way it is why the last one failed.
    pub(crate) fn why_unconnected(&self) -> Option<&Failure> {
        match self.standing() {
            Connection::Waiting { .. } | Connection::Connecting { .. } => {
                self.offline.here.as_ref().or_else(|| self.why_of_it())
            }
            Connection::Blocked { .. } | Connection::Connected { .. } => self.why_of_it(),
        }
    }

    /// The same as the connection says it, which knows nothing of the others.
    fn why_of_it(&self) -> Option<&Failure> {
        match self.standing() {
            Connection::Waiting { reason, .. } | Connection::Blocked { reason, .. } => Some(reason),
            Connection::Connecting { .. } => match self.ssh_instead() {
                Some(told) => told.why.as_ref(),
                None => self.offline.reason.as_ref(),
            },
            Connection::Connected { .. } => None,
        }
    }

    /// Whether this computer's own network is why it is not reached.
    pub(crate) fn lacks_network(&self) -> bool {
        let tries = matches!(
            self.standing(),
            Connection::Connecting { .. } | Connection::Waiting { .. }
        );
        tries && self.offline.here.is_some()
    }

    /// `cause`: what is known of this computer's own network, where the server is reached over it.
    /// True when that changes what is said.
    pub(super) fn network_explains(&mut self, cause: Option<Cause>) -> bool {
        let here = cause.and_then(|cause| match self.why_of_it() {
            // SSH says it itself.
            Some(why) if why.stop.cause == Some(Cause::Ssh(OverSsh::NoNetwork)) => {
                Some(why.clone())
            }
            Some(why) => why.of_the_network(cause),
            // Nothing failed yet, and without a network nothing else can come of it.
            None if cause == Cause::NoNetwork => {
                let stop = Stop::at(Hop::Device).class(Class::Unreachable);
                Failure::new("This device has no network.", stop).of_the_network(cause)
            }
            None => None,
        });
        let is_new = self.offline.here != here;
        self.offline.here = here;
        self.offline.blamed |= self.lacks_network();
        is_new
    }

    /// This computer's network was why the last attempt failed. That is over, and the next one begins.
    pub(super) fn tries_anew(&mut self) {
        self.offline.reason = None;
        self.offline.blamed = false;
    }

    /// Whether this computer's network was why, at some time in this outage, and is not now.
    pub(super) fn was_cut_off(&self) -> bool {
        self.offline.blamed && !self.lacks_network()
    }

    /// Why it is not reached, for a line that has the machine's name already.
    pub(crate) fn why_in_short(&self) -> Option<String> {
        let host = self.environment.as_str();
        let why = self.why_unconnected()?;
        match self.standing() {
            _ if why.awaits_approval() => None,
            Connection::Blocked { way_out, .. } => Some(in_short(host, why, *way_out)),
            Connection::Connecting { .. } if self.offline.anew && !self.lacks_network() => None,
            _ => Some(meanwhile(host, why)),
        }
    }

    /// Whether the machine waits for somebody to approve this device.
    pub(crate) fn awaits_approval(&self) -> bool {
        self.why_unconnected().is_some_and(Failure::awaits_approval)
    }

    /// How the server is reached, where it is not, as the lists of threads and the map say it.
    pub(crate) fn link(&self) -> Option<Link> {
        let link = Link::of(self.standing())?;
        Some(if self.awaits_approval() {
            Link::Unapproved
        } else {
            link
        })
    }

    pub(crate) fn toggle_details(&mut self) {
        self.offline.details = !self.offline.details;
    }

    pub(crate) fn shows_details(&self) -> bool {
        self.offline.details
    }

    /// What "Details" says beside the failure.
    pub(crate) fn around(&self) -> Around {
        Around {
            attempt: match self.standing() {
                Connection::Connecting { failures } if *failures > 0 => Some(failures + 1),
                Connection::Waiting { failures, .. } if *failures > 0 => Some(*failures),
                _ => None,
            },
            retry_at: self.retry_at(),
            server: updates::said(&self.server_config().value()["environment"]),
        }
    }

    #[must_use]
    pub fn connection_banner(&self) -> Option<Banner> {
        let state = self.standing();
        let offline = &self.offline;
        let awaits = self.awaits_approval();
        let quick = !awaits
            && match offline.since {
                Some(since) => offline.now - since < GRACE,
                // At the start nobody has said yet how it stands.
                None => offline.changed.is_some() || offline.seen.is_none(),
            };
        let may_pair = !awaits && !self.over_connect() && !self.waits_for_ssh();
        let (blocked, pair, first) = match state {
            Connection::Connected { .. } => return None,
            Connection::Connecting { .. } | Connection::Waiting { .. } if quick => return None,
            // As while it waits for this attempt: a button that comes and goes with each of them
            // moves the others, which take no press then (`pill_view::once_still`).
            Connection::Connecting { failures } => {
                (false, *failures > 0 && may_pair, *failures == 0)
            }
            Connection::Waiting { .. } => (false, may_pair, false),
            Connection::Blocked { way_out, .. } => (true, *way_out == WayOut::Pair, false),
        };
        let host = self.environment.as_str();
        // An attempt that somebody asked for begins anew.
        let failure = self.why_unconnected().filter(|_| awaits || !first);
        let reason = if awaits {
            failure.map(approval)
        } else {
            // Also while a press or a look at the window has it tried anew: the words stay in their
            // place until something else is known.
            self.why_in_short()
        };
        let advice = { failure.filter(|_| !awaits) }
            .map(|why| advice(host, why, blocked))
            // With a trouble there is no reason beside it, and its own words say this.
            .filter(|advice| offline.trouble.is_none() || reason.as_ref() != Some(advice));
        Some(Banner {
            title: if awaits {
                awaiting(host)
            } else if blocked {
                format!("{host} is offline")
            } else {
                format!("{host} is reconnecting")
            },
            countdown: { self.retry_at().filter(|_| !awaits) }
                .map(|at| countdown(at - offline.now)),
            headline: failure.filter(|_| !awaits).map(|why| headline(host, why)),
            reason,
            advice,
            blocked,
            awaits,
            pair,
            sign_in: matches!(
                state,
                Connection::Blocked {
                    way_out: WayOut::SignIn,
                    ..
                }
            ),
            // There is something to do about a server that was given up.
            first: first && !awaits && offline.trouble.is_none(),
            trouble: offline.trouble.clone(),
            // Only this computer's own has a trouble, also where nobody knows its folder.
            disconnects: !self.is_server_here() && offline.trouble.is_none() && { offline.away }
                .is_some_and(|since| offline.now - since >= AWAY_LONG),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After an update that was cut off the app starts no server and knows no folder of one, but
    /// which machine is this computer's. That one has no switch, so a press would do nothing.
    #[test]
    fn this_computers_server_that_cannot_start_does_not_offer_to_be_disconnected() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.view.connection = Connection::Blocked {
            reason: Failure::sign_in(),
            way_out: WayOut::None,
        };
        main.away_since(0);
        main.offline_tick(AWAY_LONG);
        let disconnects = |main: &Main| main.connection_banner().expect("a banner").disconnects;
        assert!(disconnects(&main));
        main.offline.trouble = Some(Trouble {
            reason: "An update was cut off.".to_owned(),
            lines: Vec::new(),
        });
        assert!(!disconnects(&main));
    }
}
