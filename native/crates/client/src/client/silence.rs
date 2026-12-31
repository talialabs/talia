//! Whether the other end of the socket is still there. A line that was cut says nothing: the socket
//! stays open and silent. Upstream: the pings of `rpc/session.ts`, and in `connection/supervisor.ts`
//! `requestUnanswered`, `awaitSilentSocket` and `connectReplacement`.
//!
//! At rest a ping goes out after ten seconds without a frame, and the socket has ended after fifteen.
//! After a request that nothing follows, and after a wake, that is not waited for: another connection
//! (the spare) is opened beside the socket, and takes its place if that is still silent by then. A
//! live socket on a slow line is safe from it: opening one takes several turns over the same line,
//! an answer takes one.
//!
//! Upstream asks the host for its description and then connects anew. Here the spare itself is the
//! question, so the new connection is open before the old one ends.

use std::pin::Pin;

use futures_util::FutureExt as _;
use tokio_tungstenite::tungstenite::Bytes;

use super::*;
use crate::routes::Plan;

/// The web app's: a `Ping` after this long without a frame…
const PING_AFTER: Duration = Duration::from_secs(10);
/// …and the end of the socket after this long without one (`PING_TIMEOUT`)…
pub(super) const SILENT_AFTER: Duration = Duration::from_secs(15);
/// …but an answer to the ping has this long (`MAX_PING_REPLY_GRACE_NANOS`).
const PING_GRACE: Duration = Duration::from_secs(5);
/// A request that no frame has followed for this long is a reason to look
/// (`UNANSWERED_REQUEST_CHECK_NANOS`, which upstream looks at once a second: it takes one to two).
const UNANSWERED: Duration = Duration::from_secs(1);
/// So long after the ping the spare is begun (`SILENT_SOCKET_CHECK_AFTER`)…
const SPARE_AFTER: Duration = Duration::from_millis(500);
/// …and after a sleep, from which few sockets come back (`RESUME_REPLACEMENT_AFTER`).
const SPARE_AFTER_SLEEP: Duration = Duration::from_millis(150);
/// Beyond the network at home one lost packet can hold up a live socket for a second
/// (`REMOTE_SILENT_SOCKET_AFTER`).
const FAR_SILENT: Duration = Duration::from_millis(2_500);
/// A spare that needed longer than [`SPARE_AFTER`] says that the server was held up, not only the
/// line: what it was sent before may be answered in the same moment. The socket has this long for it,
/// or what was asked on it would be lost to a server that is back. Upstream does not wait here.
const CAUGHT_UP: Duration = Duration::from_secs(2);
/// A shorter hold-up does not show: the socket always has as long as the spare took to open, and at
/// least this.
const LAST_WORD: Duration = Duration::from_millis(250);
/// A spare that did not open is tried again after this long (`SILENT_SOCKET_RECHECK_EVERY`), and
/// then after twice that and so on: where upstream only asks the host who it is, this may ask the
/// account service.
const SPARE_AGAIN: Duration = Duration::from_secs(1);
/// One that is open for longer may be dead itself.
const SPARE_KEPT: Duration = Duration::from_secs(10);
/// A server that takes connections and then says nothing on them is not given one after the other.
const SPARE_EVERY: Duration = Duration::from_secs(30);

pub(super) type Dialed = (Result<Landed, Unopened>, Tried);
type Dialing = Pin<Box<dyn Future<Output = Dialed> + Send>>;

/// Something was asked and nothing has come since.
pub(super) struct Doubt {
    /// The socket has ended if nothing comes until then.
    by: Instant,
    /// It is from a [`Wake`]: the next attempt waits for nothing.
    woken: bool,
    /// From the machine's sleep.
    slept: bool,
    /// When a spare is begun.
    spare_at: Option<Instant>,
    /// An open spare takes over from then on. None: there is to be none.
    sure_at: Option<Instant>,
    /// What comes before that may have waited on this machine since before the wake, a server's own
    /// `Pong` too. Only the answer to this wake's ping counts, by its bytes.
    old_until: Option<(Instant, [u8; 8])>,
    /// How many spares did not open.
    failed: u32,
    /// When the first of them was begun.
    dialed: Option<Instant>,
}

impl Doubt {
    fn new(by: Instant) -> Self {
        Self {
            by,
            woken: false,
            slept: false,
            spare_at: None,
            sure_at: None,
            old_until: None,
            failed: 0,
            dialed: None,
        }
    }
}

enum Spare {
    Dialing(Dialing),
    Open(Box<Landed>, Tried, Instant),
}

/// The connection that is opened beside one that may be dead.
#[derive(Default)]
pub(super) struct Spares {
    now: Option<Spare>,
    /// When one took over after a request.
    took_over: Option<Instant>,
    /// What a test opens in place of a connection.
    #[cfg(test)]
    pub(super) made_up: Option<Box<dyn FnMut() -> Dialing + Send>>,
}

impl Spares {
    /// For a test in which none is to be opened.
    #[cfg(test)]
    pub(super) fn forbid(&mut self) {
        let opened = || -> Dialing { panic!("a live socket was taken for dead") };
        self.made_up = Some(Box::new(opened));
    }

    pub(super) fn give_up(&mut self) {
        self.now = None;
    }

    /// Waits until the spare is open or is not to be had. Never, while none is under way. Dropped
    /// before that it loses nothing.
    pub(super) async fn came(&mut self) -> Dialed {
        match &mut self.now {
            Some(Spare::Dialing(dialing)) => dialing.as_mut().await,
            _ => std::future::pending().await,
        }
    }

    /// What the next attempt goes on with.
    pub(super) fn adopt(&mut self) -> Option<Dialing> {
        match self.now.take()? {
            Spare::Dialing(dialing) => Some(dialing),
            Spare::Open(landed, tried, _) => {
                Some(Box::pin(std::future::ready((Ok(*landed), tried))))
            }
        }
    }

    fn is_open(&self) -> bool {
        matches!(self.now, Some(Spare::Open(..)))
    }

    fn is_dialing(&self) -> bool {
        matches!(self.now, Some(Spare::Dialing(_)))
    }
}

impl Link {
    /// When the socket has ended if nothing comes, for a ping that goes out now.
    fn silent_at(&self, now: Instant) -> Instant {
        (self.heard + SILENT_AFTER).max(now + PING_GRACE)
    }

    /// When a request has had no answer for too long. Not before the server has said anything: a
    /// cold one with much to read takes its time. While a long message goes out the request behind
    /// it has not left.
    fn unanswered_at(&self) -> Option<Instant> {
        let looked_after = (self.doubt.as_ref()).is_some_and(|doubt| doubt.sure_at.is_some());
        let asked = self.asked.filter(|_| self.proven && !looked_after)?;
        Some((asked + UNANSWERED).max(self.out.holds()))
    }
}

impl Worker {
    /// When [`Worker::mind_silence`] has something to do.
    pub(super) fn silence(&self, link: &Link) -> Instant {
        let last = { link.doubt.as_ref() }.map_or(link.heard + PING_AFTER, |doubt| doubt.by);
        let doubt = link.doubt.as_ref();
        let sure = doubt.and_then(|doubt| doubt.sure_at);
        [
            link.unanswered_at(),
            doubt.and_then(|doubt| doubt.spare_at),
            sure.filter(|_| self.spares.is_open()),
        ]
        .into_iter()
        .flatten()
        .fold(last, Instant::min)
    }

    /// The time has come to ask, to open a spare, to go over to it or to give the socket up.
    pub(super) async fn mind_silence(&mut self, link: &mut Link) -> Result<(), Ended> {
        // What has arrived meanwhile counts first.
        if let Some(frame) = link.socket.next().now_or_never() {
            return self.hear(link, frame).await;
        }
        let now = Instant::now();
        // A ping behind a long message that still moves cannot be answered.
        let held = Some(link.out.holds()).filter(|held| *held > now);
        if link.unanswered_at().is_some_and(|at| at <= now) {
            return self.doubt_unanswered(link, now).await;
        }
        let limit = link.silent_at(now);
        let Some(doubt) = &mut link.doubt else {
            if link.heard + PING_AFTER <= now {
                link.doubt = Some(Doubt::new(limit));
                return link.send(Conversation::ping()).await;
            }
            return Ok(());
        };
        if self.spares.is_open() && doubt.sure_at.is_some_and(|at| at <= now) {
            if held.is_some() {
                doubt.sure_at = held;
                return Ok(());
            }
            if let Some(ended) = self.take_over(now) {
                // A wake is not something that repeats itself.
                if doubt.old_until.is_none() {
                    self.spares.took_over = Some(now);
                }
                return Err(ended);
            }
            doubt.spare_at = Some(now);
        }
        if doubt.by <= now {
            if let Some(held) = held {
                doubt.by = held;
                return Ok(());
            }
            link.fell_silent = true;
            return Err(if doubt.woken {
                Ended::Stale
            } else {
                Ended::Lost("The server stopped answering.".to_owned())
            });
        }
        if doubt.spare_at.is_some_and(|at| at <= now) {
            doubt.spare_at = held;
            if held.is_none() {
                doubt.dialed.get_or_insert(now);
                self.spares.now = Some(Spare::Dialing(self.dial_spare()));
            }
        }
        Ok(())
    }

    async fn doubt_unanswered(&mut self, link: &mut Link, now: Instant) -> Result<(), Ended> {
        link.asked = None;
        let near = self.gate.active().is_near();
        let limit = link.silent_at(now);
        let is_asked = link.doubt.is_some();
        let doubt = link.doubt.get_or_insert_with(|| Doubt::new(limit));
        let last = self.spares.took_over;
        if last.is_none_or(|last| now.duration_since(last) >= SPARE_EVERY) {
            doubt.spare_at = Some(now + SPARE_AFTER);
            doubt.sure_at = Some(now + if near { SPARE_AFTER } else { FAR_SILENT });
        }
        if is_asked {
            return Ok(());
        }
        link.send(Conversation::ping()).await
    }

    /// Asks after a wake, with an answer due `within`.
    pub(super) async fn doubt_woken(
        &mut self,
        link: &mut Link,
        wake: Wake,
        within: Duration,
    ) -> Result<(), Ended> {
        let now = Instant::now();
        let limit = link.silent_at(now).min(now + within);
        let slept = wake == Wake::Slept;
        // A ping from before the machine slept may never have left it.
        let ask = link.doubt.is_none() || slept;
        let near = self.gate.active().is_near();
        let is_new = wake != Wake::Seen;
        if is_new {
            link.wakes += 1;
        }
        let mark = link.wakes.to_be_bytes();
        let doubt = link.doubt.get_or_insert_with(|| Doubt::new(limit));
        doubt.by = doubt.by.min(limit);
        doubt.woken = true;
        // The system and the clocks may both tell of one sleep: what was begun goes on.
        if is_new && !(slept && doubt.slept) {
            let (spare, sure) = match (slept, near) {
                (true, _) => (SPARE_AFTER_SLEEP, SPARE_AFTER_SLEEP),
                (false, true) => (SPARE_AFTER, SPARE_AFTER),
                (false, false) => (SPARE_AFTER, FAR_SILENT),
            };
            doubt.slept = slept;
            doubt.spare_at = Some(now + spare);
            doubt.sure_at = Some(now + sure);
            doubt.old_until = Some((now + SPARE_AFTER, mark));
            doubt.failed = 0;
            doubt.dialed = None;
            link.out.ping(Bytes::copy_from_slice(&mark));
            // One that was begun before may be stuck as well.
            self.spares.give_up();
        }
        if ask {
            link.send(Conversation::ping()).await?;
        }
        Ok(())
    }

    /// Something has come: the socket lives, unless it may be from before the wake. `answers`: the
    /// bytes of the ping that it is the answer to.
    pub(super) fn settle_doubt(&mut self, link: &mut Link, answers: Option<&[u8]>) {
        self.signs.add();
        let now = Instant::now();
        link.heard = now;
        link.asked = None;
        link.proven = true;
        let old = { link.doubt.as_ref() }
            .and_then(|doubt| doubt.old_until)
            .is_some_and(|(until, mark)| now < until && answers != Some(&mark[..]));
        if !old {
            link.doubt = None;
            self.spares.give_up();
        }
    }

    /// The socket has ended by itself. Where a spare is open or under way after a wake, nothing is
    /// waited for.
    pub(super) fn broke(&mut self, link: &Link, reason: String) -> Ended {
        if let Some(ended) = self.take_over(Instant::now()) {
            return ended;
        }
        let woken = link.doubt.as_ref().is_some_and(|doubt| doubt.woken);
        if woken && self.spares.is_dialing() {
            return Ended::Stale;
        }
        Ended::Lost(reason)
    }

    /// The open spare, if it is one that can still be used.
    fn take_over(&mut self, now: Instant) -> Option<Ended> {
        if !self.spares.is_open() {
            return None;
        }
        let Some(Spare::Open(landed, tried, since)) = self.spares.now.take() else {
            return None;
        };
        // Its way may have been taken away since.
        let good = now.duration_since(since) < SPARE_KEPT && self.gate.has(&landed.route);
        good.then_some(Ended::Replaced(landed, tried))
    }

    pub(super) fn take_spare(&mut self, link: &mut Link, (landed, tried): Dialed) {
        self.spares.now = None;
        let now = Instant::now();
        match (landed, &mut link.doubt) {
            (Ok(landed), Some(doubt)) => {
                // After a sleep or on another network it is the network that was not up yet.
                if doubt.old_until.is_none() {
                    let took = { doubt.dialed }.map_or(Duration::ZERO, |at| now - at);
                    let caught_up = now
                        + match took > SPARE_AFTER {
                            true => CAUGHT_UP,
                            false => took.max(LAST_WORD),
                        };
                    doubt.sure_at = doubt.sure_at.map(|at| at.max(caught_up));
                    doubt.by = doubt.by.max(caught_up);
                }
                self.spares.now = Some(Spare::Open(Box::new(landed), tried, now));
            }
            // The network may still be coming up.
            (Err(Unopened::Failed(_)), Some(doubt)) => {
                doubt.spare_at = Some(now + SPARE_AGAIN * 2_u32.saturating_pow(doubt.failed));
                doubt.failed += 1;
            }
            // A refusal decides nothing here: the socket's own answer does.
            _ => {}
        }
    }

    fn dial_spare(&mut self) -> Dialing {
        #[cfg(test)]
        if let Some(made_up) = &mut self.spares.made_up {
            return made_up();
        }
        let plan = Plan {
            beside: true,
            ..self.ways.plan(&self.gate, 0)
        };
        Box::pin(self.gate.connect(plan))
    }
}

#[cfg(test)]
mod tests;
