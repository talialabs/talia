//! Pairing this device directly with an address that a machine of the account told itself, over the
//! connection that is up ([`crate::connect::Machine::pairs`]). From then on it is reached there
//! without the account service.

use futures_util::FutureExt as _;
use futures_util::future::Shared;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::*;
use crate::connect::Unwanted;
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
    unwanted: Unwanted,
}

/// Over once the pairing that was taken away last is not on the disk any more, or cannot be removed.
pub(super) type Removed = Shared<oneshot::Receiver<()>>;

/// What came of one, and over which saved way.
pub(super) type Paired = (String, Result<Direct, String>);

/// Waits until one that is under way is over, and lets go of it then. Never, while there is none.
pub(super) async fn paired(pairing: &mut Option<Pairing>) -> Paired {
    let Some(under_way) = pairing else {
        return std::future::pending().await;
    };
    let done = (&mut under_way.task).await;
    let account = std::mem::take(&mut under_way.account);
    *pairing = None;
    let done = done.unwrap_or_else(|error| Err(error.to_string()));
    (account, done)
}

impl ways::Ways {
    /// Nobody waits for the one that is under way any more, and nothing of it is kept: it gives
    /// back itself a code that it did not use ([`crate::connect::Machine::pairs`]). Whether there was one.
    fn give_up_pairing(&mut self) -> bool {
        let pairing = self.pairing.take();
        if let Some(pairing) = &pairing {
            pairing.unwanted.set();
        }
        pairing.is_some()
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
        // The person said no meanwhile, or it is not told any more, or for the account alone.
        let takes_paired = !self.ways.told.is_account_only(origin);
        let found = found.filter(|found| takes_paired && !waits(found));
        let Some(found) = found.cloned() else {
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
        // What the person presses says nothing of whose address it is: the machine's next list does.
        let sure = !self.ways.is_in_doubt(origin);
        let (over, unwanted) = (account.clone(), Unwanted::default());
        let end = unwanted.clone();
        let removed = self.ways.removed.clone();
        let task = async move {
            // What was taken away goes from the disk by its address, and would take this one along.
            if let Some(removed) = removed {
                let _ = removed.await;
            }
            let paired = machine.pairs(&keys, (&found, sure), &yes, &over, &end);
            let paired = paired.await;
            paired.map_err(|refusal| refusal.to_string())
        };
        self.ways.pairing = Some(Pairing {
            account,
            origin: origin.into(),
            task: tokio::spawn(task),
            unwanted,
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
        // Before it goes on the disk: what is written there until then is taken away with the rest.
        if self.ways.pairs_with().as_deref() == Some(origin) {
            self.ways.give_up_pairing();
        }
        self.ways.direct.retain(|one| one.found.origin != origin);
        if let Some(kept) = &self.kept {
            let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
            let (gone, removed) = oneshot::channel();
            kept.forget_direct(origin.to_owned(), move |done| {
                if let Err(error) = done {
                    let reason = format!(
                        "Could not remove the route. It is back at the next start: {error}"
                    );
                    // Nobody listens when the app is closing.
                    let _ = events.send(Event::Failed { reason });
                    wake();
                }
                let _ = gone.send(());
            });
            self.ways.removed = Some(removed.shared());
        }
        self.change_direct()
    }

    /// The way over the account went, and with it those that were paired over it. The store has let
    /// go of them as well.
    pub(super) fn forget_paired(&mut self) {
        let gave_up = self.ways.give_up_pairing();
        if gave_up || !self.ways.direct.is_empty() {
            self.ways.direct.clear();
            Arc::make_mut(&mut self.ways.told).paired.clear();
            self.publish_told();
        }
    }

    /// The machine told its addresses over the account. Those that an app from before paired stay if
    /// they are among them; the person pairs the others once more.
    pub(super) fn check_direct(&mut self, told: &mut FoundWays) {
        if self.ways.direct.iter().all(|one| one.sure) {
            return;
        }
        let origins: Vec<String> = told.found.iter().map(|one| one.origin.clone()).collect();
        // Those that came over another account are not among the paired ones any more.
        { &mut self.ways.direct }
            .retain_mut(|one| told.is_paired(&one.found.origin) && one.check(&origins));
        told.paired = { self.ways.direct.iter() }
            .map(|one| one.found.clone())
            .collect();
        if let Some(kept) = &self.kept {
            // What is not written now is looked at again at the next start.
            tokio::task::spawn_blocking(kept.check_direct(origins));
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
