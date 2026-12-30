//! Whether the account service is out, for devices that this server let in before
//! (`talia_auth::ConnectOutage`, which says what they get). Not upstream's.
//!
//! "Out" is what this machine finds itself, by a question that needs no sign-in: no answer, or one
//! that says that the service is broken (5xx). Any other answer is one: a no too, a redirect, and
//! the page of a hotel's network, which has no certificate for the service's name.

use std::time::Duration;

use async_trait::async_trait;
use hyper::{Method, StatusCode};
use sha2::{Digest as _, Sha256};
use talia_auth::ConnectOutage;
use tokio_util::sync::CancellationToken;

use crate::feature::Shared;
use crate::files::{FileError, Files, Link};
use crate::web::{Answer, NoAnswer, Sent};

/// That this server can do it, for the app.
pub(crate) const CAPABILITY: &str = "connectOutageRenewal";
/// A device waits for this, and has waited for the service itself before.
const PATIENCE: Duration = Duration::from_secs(4);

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
        let web = &clients.afresh;
        let answer = web.ask(Method::GET, &address, None, Sent::Nothing, PATIENCE);
        let answer = answer.await.map(|answer: Answer| answer.status);
        says_out(&answer)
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
