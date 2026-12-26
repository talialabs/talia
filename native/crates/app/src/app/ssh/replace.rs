//! Servers that this app started over SSH, while another version takes their place.
//!
//! One that is too old to do that when it is asked is replaced by its machine, which this app asks
//! over the connection it has (`Link::update`). That goes on there without this app, so the
//! machine is asked how it is until its new server says so itself.
//!
//! While any server behind a connection of this app is away for its update, the machine is asked
//! for its port again: the new server may have another one, and the door leads to the old. The same
//! after a failure, until the version before is connected.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use talia_native_client::client::random_uuid;
use talia_native_client::connection::State as Connection;
use talia_native_client::ssh::{Link, Saved, SshError, Updating};
use talia_native_client::time::Millis;

use super::super::App;
use super::super::updates::OverSsh;

/// How long a machine may take to take an update on. It begins nothing twice, so until then it is
/// asked again after a break.
const TAKES: Millis = 3 * 60 * 1000;
/// How often it is asked.
const AGAIN: Millis = 3_000;
/// How long a server is away before its machine is asked where the new one is.
const AWAY: Millis = 5_000;

enum Answer {
    Begun(Result<(), SshError>),
    Is(Result<Updating, SshError>),
    Port(Arc<Link>, Result<u16, SshError>),
}

/// What there is to one machine meanwhile.
pub(super) struct Replaced {
    /// The press that it is of.
    number: u64,
    /// By which the machine knows this update.
    id: String,
    begun: Millis,
    asks: Option<Receiver<Answer>>,
    due: Millis,
    /// Since when its server is not connected.
    away: Option<Millis>,
    /// Why the last question had no answer.
    trouble: Option<SshError>,
}

impl Replaced {
    fn new(number: u64, id: String, now: Millis) -> Self {
        Self {
            number,
            id,
            begun: now,
            asks: None,
            due: now,
            away: None,
            trouble: None,
        }
    }

    /// The answer to the last question. A thread that ended without one gives none.
    fn heard(&mut self) -> Option<Answer> {
        match self.asks.as_ref()?.try_recv() {
            Ok(answer) => {
                self.asks = None;
                Some(answer)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.asks = None;
                None
            }
        }
    }
}

impl App {
    /// Whether this app has started the server there and is connected to its machine.
    pub(in crate::app) fn owns_over_ssh(&self, server: &str) -> bool {
        let link = self
            .ssh
            .held
            .get(server)
            .and_then(|held| held.link.as_ref());
        let ours = link.is_some_and(|link| link.alive() && link.owns());
        ours || self.ssh.assumed_ours.contains(server)
    }

    /// Asks the machines whose servers are replaced now, and hears them. Answers when to look
    /// again, and whether there is something new to draw.
    pub(in crate::app) fn replace_servers(&mut self, now: Millis) -> (Option<Millis>, bool) {
        let mut servers: Vec<String> = Vec::new();
        if let Some(main) = self.main() {
            let updating = { self.every_screen(main) }.filter(|(_, main)| main.server_updating());
            servers.extend(updating.map(|(server, _)| server.to_owned()));
        }
        // On the pairing page none is shown.
        let parked = self.machines.every_parked_by_id();
        for (server, _) in parked.filter(|(_, main)| main.server_updating()) {
            if !servers.iter().any(|one| one == server) {
                servers.push(server.to_owned());
            }
        }
        let failed = { self.ssh.replaced.iter() }.filter(|(_, one)| one.away.is_some());
        for (server, _) in failed {
            if !servers.contains(server) {
                servers.push(server.clone());
            }
        }
        self.ssh
            .replaced
            .retain(|server, _| servers.contains(server));
        let (mut due, mut changed) = (None::<Millis>, false);
        for server in servers {
            let (next, new) = self.replace_server(&server, now);
            due = due.into_iter().chain(next).min();
            changed |= new;
        }
        (due, changed)
    }

    fn replace_server(&mut self, server: &str, now: Millis) -> (Option<Millis>, bool) {
        let nothing = (None, false);
        let known = self.ssh.replaced.remove(server);
        let linked = self.ssh.linked(server);
        let Some(main) = self.server_mut(server) else {
            return nothing;
        };
        let is_away = !matches!(main.view.connection, Connection::Connected { .. });
        // A new connection to the machine asks for the port itself.
        if !main.server_updating() && !(is_away && linked) {
            return nothing;
        }
        let run = main.updates.run().map(|run| run.number());
        // One that failed may have been put away meanwhile.
        let Some(number) = run.or(known.as_ref().map(|one| one.number)) else {
            return nothing;
        };
        let mut over = main.replaced_over_ssh();
        // Not reached over SSH at all, and nothing to ask there.
        if over.is_none() && !self.ssh.held.contains_key(server) {
            return nothing;
        }
        let known = known.filter(|one| one.number == number);
        let mut one = known.unwrap_or_else(|| {
            let id = match &over {
                Some((_, OverSsh::Goes(id))) => id.clone(),
                _ => random_uuid(),
            };
            Replaced::new(number, id, now)
        });
        one.away = is_away.then(|| one.away.unwrap_or(now));
        let mut changed = false;
        if let Some(answer) = one.heard() {
            changed = true;
            one.due = now + AGAIN;
            let is_over = self.takes_answer(server, &mut one, answer);
            if is_over && !is_away {
                return (None, true);
            }
            over = { self.server_mut(server) }.and_then(|main| main.replaced_over_ssh());
            // Where it is was just asked.
            one.away = one.away.or(is_away.then_some(now));
        }
        if let Some((_, OverSsh::Begins)) = &over
            && now - one.begun >= TAKES
        {
            let why = match &one.trouble {
                Some(error) => error.to_string(),
                None => "Its machine is not connected over SSH.".to_owned(),
            };
            if let Some(main) = self.server_mut(server) {
                main.failed_over_ssh(number, why);
            }
            if !is_away {
                return (None, true);
            }
            changed = true;
            over = None;
        }
        let begins = matches!(over, Some((_, OverSsh::Begins)));
        if one.asks.is_none() && now >= one.due {
            one.due = now + AGAIN;
            one.asks = self.ask_machine(server, &one, over, now);
        }
        // An answer wakes the window itself.
        let next = match one.asks {
            None => Some(one.due),
            Some(_) if begins => Some(one.begun + TAKES),
            Some(_) => None,
        };
        self.ssh.replaced.insert(server.to_owned(), one);
        (next, changed)
    }

    /// What is to be known of the machine now, on a thread of its own.
    fn ask_machine(
        &self,
        server: &str,
        one: &Replaced,
        over: Option<(String, OverSsh)>,
        now: Millis,
    ) -> Option<Receiver<Answer>> {
        let link = Arc::clone(self.ssh.held.get(server)?.link.as_ref()?);
        if !link.alive() {
            return None;
        }
        let launcher = Saved::launcher(&self.store).ok()?;
        let id = one.id.clone();
        let is_away = one.away.is_some_and(|since| now >= since + AWAY);
        let ask: Box<dyn FnOnce() -> Answer + Send> = match over {
            Some((goal, OverSsh::Begins)) => {
                Box::new(move || Answer::Begun(link.update(&launcher, &id, &goal)))
            }
            // First where it is, which another version of the server may have changed.
            _ if is_away => Box::new(move || {
                let port = link.server(&launcher, false);
                Answer::Port(link, port)
            }),
            Some((goal, OverSsh::Goes(id))) => {
                Box::new(move || Answer::Is(link.look(&launcher, &id, &goal)))
            }
            Some((_, OverSsh::Done)) | None => return None,
        };
        let (tell, asks) = channel();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let _ = tell.send(ask());
            if let Some(waker) = waker {
                waker();
            }
        });
        Some(asks)
    }

    /// True when the update is over with it.
    fn takes_answer(&mut self, server: &str, one: &mut Replaced, answer: Answer) -> bool {
        let number = one.number;
        match answer {
            Answer::Port(link, Ok(port)) => {
                if let Some(held) = self.ssh.held.get(server)
                    && { held.link.as_ref() }.is_some_and(|now| Arc::ptr_eq(now, &link))
                {
                    link.lead(&held.door, port);
                    self.connect_now(server);
                }
                // From here on, for the next time.
                one.away = None;
                return false;
            }
            Answer::Port(_, Err(error)) => {
                // Next the machine is asked how the update is.
                one.away = None;
                one.trouble = Some(error);
                return false;
            }
            Answer::Is(Err(error)) => {
                one.trouble = Some(error);
                return false;
            }
            _ => {}
        }
        let id = one.id.clone();
        let Some(main) = self.server_mut(server) else {
            return true;
        };
        match answer {
            Answer::Begun(Ok(())) => main.taken_over_ssh(number, id),
            Answer::Begun(Err(SshError::Refused(why))) | Answer::Is(Ok(Updating::Failed(why))) => {
                let unknown = "Its machine does not say why.".to_owned();
                main.failed_over_ssh(number, if why.is_empty() { unknown } else { why });
                return true;
            }
            // The machine begins nothing twice, so it is asked again.
            Answer::Begun(Err(error)) => one.trouble = Some(error),
            Answer::Is(Ok(Updating::Done)) => main.done_over_ssh(number),
            Answer::Is(Ok(Updating::Lost)) => {
                let why = "What replaces talia on that machine ended before it was done.";
                main.failed_over_ssh(number, why.to_owned());
                return true;
            }
            Answer::Is(Ok(Updating::Runs) | Err(_)) | Answer::Port(..) => {}
        }
        false
    }
}
