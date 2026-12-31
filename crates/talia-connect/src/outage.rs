//! Whether the account service is out, for devices that this server let in before
//! (`talia_auth::ConnectOutage`, which says what they get). Not upstream's.
//!
//! "Out" is what this machine finds itself, by a question that needs no sign-in: no answer, or one
//! that says that the service is broken (5xx). Any other answer is one: a no too, a redirect, and
//! the page of a hotel's network, which has no certificate for the service's name. A proxy that
//! refuses the way is no silence either, whatever its reason is.
//!
//! **Silence is asked twice.** Whoever has a session here can fill the line of this machine, with
//! downloads through its tunnel too, and an answer that comes late is all that shows then. So silence
//! counts only after a second question, over another connection, was not answered either. Until then
//! the first clear answer to either decides: also a refused connection or a 5xx to the second, though the
//! first might still be answered. A line that is kept full for all that time, seven seconds, still looks
//! like an outage: nothing here can tell the two apart.

use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use hyper::StatusCode;
use sha2::{Digest as _, Sha256};
use talia_auth::ConnectOutage;
use talia_prims::{Clock, timeout};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::feature::Shared;
use crate::files::{FileError, Files, Link};
use crate::web::{NoAnswer, Web};

/// That this server can do it, for the app: at its own addresses, and through the tunnel too. One
/// that has only the first is from before the second.
pub(crate) const CAPABILITIES: [&str; 2] = ["connectOutageRenewal", "connectOutageTunnel"];
/// After this long without an answer the service is asked a second time.
///
/// A device waits for this and [`SECOND`] in one request, which the app gives ten seconds with the way
/// there and back (`PATIENCE` in `native/crates/client/src/connect/web.rs`, also in apps that are
/// installed). So their sum has to stay well under that: else nobody gets in while the service is
/// silent. A test of the app reads both numbers here (`connect/tests/outage.rs`).
const FIRST: Duration = Duration::from_secs(3);
/// How long both questions are waited for then.
const SECOND: Duration = Duration::from_secs(4);
/// An answer is as good as a new one for this long: a device that asks again and again, also from the
/// internet, does not have this machine ask as often.
const FRESH: Duration = Duration::from_secs(5);

/// What `talia-auth` calls the link: another one, also with the same account, has another name.
pub(crate) fn name_of(link: &Link) -> String {
    let parts = [&link.service, &link.issuer, &link.user, &link.wish];
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.len().to_be_bytes());
        hash.update(part);
    }
    let hash = hash.finalize();
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The link that counts: wanted, and not taken out of the account.
fn current(files: &Files) -> Result<Option<Link>, FileError> {
    if files.wish()?.is_none() {
        return Ok(None);
    }
    Ok(files.link()?.filter(|link| !link.revoked))
}

fn says_out(answer: &Result<StatusCode, NoAnswer>) -> bool {
    match answer {
        Ok(status) => status.is_server_error(),
        Err(why) => match why {
            NoAnswer::Unreachable(_)
            | NoAnswer::NoSuchName
            | NoAnswer::NoLookup
            | NoAnswer::Late
            | NoAnswer::NoNetwork => true,
            // All but the last are faults of this machine, and say nothing of the service.
            NoAnswer::NoCertificates
            | NoAnswer::Request
            | NoAnswer::Exhausted(_)
            | NoAnswer::Stranger(_) => false,
        },
    }
}

/// Nothing was heard, neither of the service nor of what is on the way to it.
fn is_silence(answer: &Result<StatusCode, NoAnswer>) -> bool {
    matches!(answer, Err(NoAnswer::Late | NoAnswer::NoLookup))
}

/// Asks, and once more when there is silence. The first answer to either that is not silence decides.
async fn finds_out<F>(clock: &dyn Clock, ask: impl Fn() -> F) -> bool
where
    F: Future<Output = Result<StatusCode, NoAnswer>>,
{
    let mut first = pin!(ask());
    let early = timeout(clock, FIRST, &mut first).await;
    if let Some(answer) = early.as_ref().filter(|answer| !is_silence(answer)) {
        return says_out(answer);
    }
    let both = async {
        let mut second = pin!(ask());
        if early.is_some() {
            return second.await;
        }
        tokio::select! {
            answer = &mut first => if is_silence(&answer) { second.await } else { answer },
            answer = &mut second => if is_silence(&answer) { first.await } else { answer },
        }
    };
    let answer = timeout(clock, SECOND, both).await;
    says_out(&answer.unwrap_or(Err(NoAnswer::Late)))
}

/// A moment, by both clocks: one stands still while the machine sleeps, and the other can be set.
#[derive(Clone, Copy)]
struct Moment {
    since: Duration,
    wall: i64,
}

impl Moment {
    fn now(clock: &dyn Clock) -> Self {
        Self {
            since: clock.monotonic(),
            wall: clock.now_millis(),
        }
    }

    /// Whether less than [`FRESH`] passed until `now`, by both.
    fn is_fresh(self, now: Self) -> bool {
        let wall = u64::try_from(now.wall.saturating_sub(self.wall)).map(Duration::from_millis);
        now.since.saturating_sub(self.since) < FRESH && wall.is_ok_and(|wall| wall < FRESH)
    }
}

/// Whether it is out, and when that was found.
type Found = Option<(bool, Moment)>;

/// The last question. Whoever asks while it is under way, or soon after its answer, gets that answer,
/// so that many devices, or one that asks again and again, are few requests.
#[derive(Default)]
pub(crate) struct Question(Mutex<Option<(String, watch::Receiver<Found>)>>);

impl Question {
    async fn is_out(&self, web: &Web, clock: &Arc<dyn Clock>, address: String) -> bool {
        let mut said = self.last(web, clock, address);
        let said = said.wait_for(Option::is_some).await;
        said.is_ok_and(|found| found.is_some_and(|(is_out, _)| is_out))
    }

    fn last(&self, web: &Web, clock: &Arc<dyn Clock>, address: String) -> watch::Receiver<Found> {
        let mut asked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((of, said)) = &*asked
            && *of == address
        {
            let holds = match *said.borrow() {
                Some((_, at)) => at.is_fresh(Moment::now(clock.as_ref())),
                None => said.has_changed().is_ok(),
            };
            if holds {
                return said.clone();
            }
        }
        let (says, said) = watch::channel(None);
        *asked = Some((address.clone(), said.clone()));
        let (web, clock) = (web.clone(), Arc::clone(clock));
        // By itself: the one who asked first may leave.
        tokio::spawn(async move {
            // The beginning of an answer is enough, whatever becomes of the rest.
            let ask = || async {
                let answer = web.begin(&address, FIRST + SECOND).await;
                answer.map(|answer| answer.status())
            };
            let is_out = finds_out(clock.as_ref(), ask).await;
            says.send_replace(Some((is_out, Moment::now(clock.as_ref()))));
        });
        said
    }
}

async fn read(files: &Files) -> Option<Link> {
    let link = files.aside(current).await;
    link.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read the link with Talia Connect");
        None
    })
}

#[async_trait]
impl ConnectOutage for Shared {
    async fn link(&self) -> Option<String> {
        let link = read(&self.if_started()?.files).await?;
        Some(name_of(&link))
    }

    async fn is_out(&self) -> bool {
        let Some(clients) = self.if_clients() else {
            return false;
        };
        let Some(link) = read(&clients.asked.files).await else {
            return false;
        };
        let address = format!("{}/health", link.service.trim_end_matches('/'));
        let clock = &clients.asked.env.clock;
        clients.outage.is_out(&clients.afresh, clock, address).await
    }
}

/// Tells `talia-auth` of every change of the link, so that what goes on without the service ends as
/// soon as this server hears a no from it, or is linked in another way.
pub(crate) async fn watch(shared: Shared, stop: CancellationToken) {
    let Some(asked) = shared.if_started() else {
        return;
    };
    let mut changes = asked.files.link_changes();
    loop {
        // First, so that a change while it is read is seen.
        changes.borrow_and_update();
        let link = read(&asked.files).await;
        let link = link.as_ref().map(name_of);
        asked.codes.get().linked_by(link.as_deref()).await;
        tokio::select! {
            changed = changes.changed() => if changed.is_err() { return },
            () = stop.cancelled() => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use talia_prims::ManualClock;

    use super::*;

    /// Time does not pass here: what is not answered at once would never be.
    #[tokio::test]
    async fn only_silence_is_asked_about_again() {
        let refused = || Err(NoAnswer::Unreachable("refused".to_owned()));
        let there = Ok(StatusCode::OK);
        for (answers, is_out, left) in [
            (vec![there.clone(), refused()], false, 1),
            (vec![refused(), there.clone()], true, 1),
            (vec![Err(NoAnswer::NoSuchName), there.clone()], true, 1),
            (vec![Err(NoAnswer::NoNetwork), there.clone()], true, 1),
            (vec![Err(NoAnswer::NoLookup), there.clone()], false, 0),
            (vec![Err(NoAnswer::NoLookup), refused(), there], true, 1),
            (
                vec![Err(NoAnswer::NoLookup), Err(NoAnswer::NoLookup)],
                true,
                0,
            ),
        ] {
            let what = format!("{answers:?}");
            let answers = RefCell::new(answers.into_iter());
            let ask = || std::future::ready(answers.borrow_mut().next().unwrap());
            assert_eq!(finds_out(&ManualClock::at(0), ask).await, is_out, "{what}");
            assert_eq!(answers.borrow().len(), left, "{what}");
        }
    }

    #[test]
    fn an_answer_from_before_a_sleep_is_an_old_one() {
        let at = |since, wall| Moment {
            since: Duration::from_millis(since),
            wall,
        };
        let found = at(1_000, 50_000);
        assert!(found.is_fresh(found));
        assert!(found.is_fresh(at(5_999, 54_999)));
        assert!(!found.is_fresh(at(6_000, 54_999)));
        // The machine slept: only one of the two ran on.
        assert!(!found.is_fresh(at(1_001, 55_000)));
        assert!(!found.is_fresh(at(1_001, 9_000_000)));
        // Nobody knows how long it was since.
        assert!(!found.is_fresh(at(1_001, 49_999)));
    }

    #[test]
    fn only_no_answer_and_a_broken_service_are_an_outage() {
        for status in [500, 502, 503, 504, 520, 522, 530] {
            let status = StatusCode::from_u16(status).unwrap();
            assert!(says_out(&Ok(status)), "{status}");
        }
        for status in [
            200, 204, 301, 302, 307, 400, 401, 403, 404, 407, 410, 429, 451,
        ] {
            let status = StatusCode::from_u16(status).unwrap();
            assert!(!says_out(&Ok(status)), "{status}");
        }
        for why in [
            NoAnswer::Unreachable("refused".to_owned()),
            NoAnswer::NoSuchName,
            NoAnswer::NoLookup,
            NoAnswer::Late,
            NoAnswer::NoNetwork,
        ] {
            assert!(says_out(&Err(why.clone())), "{why:?}");
        }
        for why in [
            NoAnswer::NoCertificates,
            NoAnswer::Request,
            NoAnswer::Exhausted("too many open files".to_owned()),
            NoAnswer::Stranger("invalid peer certificate".to_owned()),
        ] {
            assert!(!says_out(&Err(why.clone())), "{why:?}");
        }
    }
}
