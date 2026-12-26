//! Pairing this device directly with an address that a machine of the account told itself, over the
//! connection that is up ([`crate::connect::Machine::pairs`]). From then on it is reached there
//! without the account service.

use tokio::task::JoinHandle;

use super::*;
use crate::routes::Found;
use crate::store::Direct;

/// As upstream says it.
const NOT_PAIRED: &str = "Could not pair directly";

/// One that is under way. The machine may have taken the code already, so it is not given up with the
/// connection.
pub(super) struct Pairing {
    /// The saved way over the account that it is for.
    account: String,
    origin: Arc<str>,
    task: JoinHandle<Result<Direct, String>>,
}

/// What came of one, and over which saved way.
pub(super) type Paired = (String, Result<Direct, String>);

impl ways::Ways {
    /// Waits until this device was paired with an address, or was not. Never, while it is not being.
    pub(super) async fn paired(&mut self) -> Paired {
        let Some(pairing) = &mut self.pairing else {
            return std::future::pending().await;
        };
        let done = (&mut pairing.task).await;
        let account = std::mem::take(&mut pairing.account);
        self.pairing = None;
        (account, done.unwrap_or_else(|error| Err(error.to_string())))
    }

    pub(super) fn pairs_with(&self) -> Option<Arc<str>> {
        { self.pairing.as_ref() }.map(|pairing| Arc::clone(&pairing.origin))
    }
}

impl Worker {
    /// Pairs with the address, one at a time.
    pub(super) fn pair_directly(&mut self, origin: &str) {
        if self.ways.pairing.is_some() {
            return;
        }
        let found = self.ways.told.all().find(|one| one.origin == origin);
        let waits = |found: &Found| found.asks() && !self.ways.unencrypted.allowed;
        // The person said no meanwhile, or it is not told any more.
        let Some(found) = found.filter(|found| !waits(found)).cloned() else {
            return;
        };
        let mut routes = self.gate.routes().iter();
        let account = routes.find_map(|way| Some((way.saved().to_owned(), way.account()?.clone())));
        let is_up = matches!(self.state, State::Connected { .. });
        let up = self.ways.pairs && is_up && self.gate.active().is_opened_by_account();
        let Some((account, machine)) = account.filter(|_| up) else {
            return self.tell(Event::FailedAt {
                title: NOT_PAIRED,
                reason: "Connect to this machine through Talia Connect before pairing directly."
                    .to_owned(),
            });
        };
        let (keys, yes) = (self.gate.keys().pinned(), self.ways.yes.clone());
        let over = account.clone();
        let task = async move {
            let paired = machine.pairs(&keys, &found, &yes, &over).await;
            paired.map_err(|refusal| refusal.to_string())
        };
        self.ways.pairing = Some(Pairing {
            account,
            origin: origin.into(),
            task: tokio::spawn(task),
        });
        self.publish_told();
    }

    /// Whether that changes what an attempt does.
    pub(super) fn take_paired(&mut self, (account, paired): Paired) -> bool {
        let direct = match paired {
            Ok(direct) => direct,
            Err(reason) => {
                self.publish_told();
                self.tell(Event::FailedAt {
                    title: NOT_PAIRED,
                    reason,
                });
                return false;
            }
        };
        // The way over the account is another one since, or none: it is not used.
        if self.account_way() != Some(&*account) {
            self.publish_told();
            return false;
        }
        let origin = &direct.found.origin;
        let known = { self.ways.direct.iter_mut() }.find(|one| one.found.origin == *origin);
        match known {
            Some(known) => *known = direct,
            None => self.ways.direct.push(direct),
        }
        self.change_direct()
    }

    /// The pairing with this address goes. Whether that changes what an attempt does.
    pub(super) fn unpair(&mut self, origin: &str) -> bool {
        self.ways.direct.retain(|one| one.found.origin != origin);
        if let Some(kept) = &self.kept {
            let forget = kept.forget_direct(origin.to_owned());
            let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
            tokio::task::spawn_blocking(move || {
                if let Err(error) = forget() {
                    let reason = format!(
                        "Could not remove the route. It is back at the next start: {error}"
                    );
                    // Nobody listens when the app is closing.
                    let _ = events.send(Event::Failed { reason });
                    wake();
                }
            });
        }
        self.change_direct()
    }

    /// The way over the account went, and with it those that were paired over it. The store has let
    /// go of them as well.
    pub(super) fn forget_paired(&mut self) {
        if !self.ways.direct.is_empty() {
            self.ways.direct.clear();
            Arc::make_mut(&mut self.ways.told).paired.clear();
            self.publish_told();
        }
    }

    /// Others are paired directly now.
    fn change_direct(&mut self) -> bool {
        Arc::make_mut(&mut self.ways.told).paired = { self.ways.direct.iter() }
            .map(|one| one.found.clone())
            .collect();
        self.publish_told();
        self.change_ways(self.own_ways())
    }
}
