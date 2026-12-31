//! Whether the account service is out, for devices that this server let in before
//! (`talia_auth::ConnectOutage`, which says what they get). Not upstream's.
//!
//! "Out" is what this machine finds itself, by a question that needs no sign-in: no answer, or one
//! that says that the service is broken (5xx). Any other answer is one: a no too, a redirect, and
//! the page of a hotel's network, which has no certificate for the service's name. A proxy that
//! refuses the way is no silence either, whatever its reason is.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use hyper::StatusCode;
use sha2::{Digest as _, Sha256};
use talia_auth::ConnectOutage;
use talia_prims::Clock;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::feature::Shared;
use crate::files::{FileError, Files, Link};
use crate::web::{NoAnswer, Web};

/// That this server can do it, for the app: at its own addresses, and through the tunnel too. One
/// that has only the first is from before the second.
pub(crate) const CAPABILITIES: [&str; 2] = ["connectOutageRenewal", "connectOutageTunnel"];
/// A device waits for this, and has waited for the service itself before.
const PATIENCE: Duration = Duration::from_secs(4);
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
            // The first two are faults of this machine, and say nothing of the service.
            NoAnswer::NoCertificates | NoAnswer::Request | NoAnswer::Stranger(_) => false,
        },
    }
}

/// Whether it is out, and when that was found.
type Found = Option<(bool, Duration)>;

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
                Some((_, at)) => clock.monotonic().saturating_sub(at) < FRESH,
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
            // Its first line is enough, whatever becomes of the rest.
            let answer = web.begin(&address, PATIENCE).await;
            let is_out = says_out(&answer.map(|answer| answer.status()));
            says.send_replace(Some((is_out, clock.monotonic())));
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
    use super::*;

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
            NoAnswer::Stranger("invalid peer certificate".to_owned()),
        ] {
            assert!(!says_out(&Err(why.clone())), "{why:?}");
        }
    }
}
