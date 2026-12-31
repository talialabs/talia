//! The account's machines and how each one is, for a view. Upstream:
//! `client-runtime/src/relay/discovery.ts`.
//!
//! Nothing asks by itself: the app does when somebody has signed in, when a page about it is opened,
//! and with [`Account::look_again`] when something happened that may have changed it.

use std::sync::Arc;

use super::account::{Account, Inner, SignIn, lock};
use super::refusal::Refusal;
use super::service::{Linked, Status};
use crate::failure::Cause;
use crate::http::PROTOCOL;
use crate::time::Millis;

/// After an answer without a failure nothing is asked again for this long unless a person asks
/// (`RELAY_DISCOVERY_REFRESH_COOLDOWN_MS`).
const COOL: Millis = 30_000;

/// How a machine is, as the service says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// It has not been asked about yet.
    Checking,
    Online,
    Offline {
        why: Option<String>,
    },
    /// The service did not say.
    Unknown {
        why: String,
    },
}

/// A machine of the account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub linked: Linked,
    pub reach: Reach,
    /// What it calls itself now.
    pub named: Option<String>,
    /// It speaks another version of the protocol than this app: [`Cause::Outdated`] or
    /// [`Cause::Newer`].
    pub other_version: Option<Cause>,
}

impl Listed {
    fn new(linked: Linked) -> Self {
        Self {
            linked,
            reach: Reach::Checking,
            named: None,
            other_version: None,
        }
    }

    fn hears(&mut self, said: Result<Status, Refusal>) {
        self.reach = match said {
            Ok(status) => {
                self.named = status.label.or(self.named.take());
                if let Some(protocol) = status.protocol {
                    let is_other = protocol != PROTOCOL;
                    self.other_version = is_other.then(|| Cause::between(protocol, PROTOCOL));
                }
                if status.online {
                    Reach::Online
                } else {
                    Reach::Offline { why: status.why }
                }
            }
            Err(refusal) => Reach::Unknown {
                why: refusal.to_string(),
            },
        };
    }

    /// For people to read.
    #[must_use]
    pub fn label(&self) -> &str {
        self.named.as_deref().unwrap_or(&self.linked.label)
    }
}

/// The account's apps, as far as this one has use for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Apps {
    /// The service knows from the browser that the person signed this app in. One that was signed in
    /// before there was such a thing has to be signed in anew once another app is signed out.
    pub confirmed: bool,
    /// The keys of the apps that were signed out from another device. No machine should know them.
    pub ended: Vec<String>,
}

/// What is known of the account's machines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Roster {
    /// Of which sign-in ([`SignIn::In`]'s `id`). None before the first answer.
    pub sign_in: Option<String>,
    pub machines: Vec<Listed>,
    /// The ids of those whose address this app does not use. They are in the account all the same.
    pub unusable: Vec<String>,
    /// How many tunnels the account may have. None until the service has said so.
    pub tunnels: Option<usize>,
    /// None until the service has said so, and with one that does not know.
    pub apps: Option<Apps>,
    pub asking: bool,
    /// Why the last question for the list failed. The machines are then those of before.
    pub problem: Option<Refusal>,
}

#[derive(Default)]
pub(super) struct Kept {
    shown: Arc<Roster>,
    /// When everything was last answered without a failure.
    clean_at: Option<Millis>,
}

impl Account {
    /// The account's machines as last heard.
    #[must_use]
    pub fn roster(&self) -> Arc<Roster> {
        Arc::clone(&lock(&self.inner().roster).shown)
    }

    /// Asks for the machines and how each is, unless that is under way or nobody is signed in.
    pub fn refresh(&self) {
        let inner = Arc::clone(self.inner());
        let turn = inner.turn();
        let SignIn::In { id, .. } = self.sign_in_state() else {
            return;
        };
        if !inner.tells(turn, |kept| {
            let asks = !kept.shown.asking;
            Arc::make_mut(&mut kept.shown).asking = true;
            asks
        }) {
            return;
        }
        let account = self.clone();
        self.beside(async move { account.look_over(turn, id).await });
    }

    /// [`Account::refresh`] for when the app is looked at again or the network is back: not when
    /// the last answer was a good one a moment ago.
    pub fn look_again(&self) {
        let now = self.inner().asker.world.now();
        let clean_at = lock(&self.inner().roster).clean_at;
        // Not of one from the future: the clock was set back since.
        if !clean_at.is_some_and(|at| (0..COOL).contains(&(now - at))) {
            self.refresh();
        }
    }

    /// [`Account::deregister`] for whoever cannot wait: `then` is called on another thread. The
    /// machine is gone from the list as soon as the service has said so.
    pub fn deregister_then(
        &self,
        environment_id: String,
        then: impl FnOnce(Result<(), Refusal>) + Send + 'static,
    ) {
        let account = self.clone();
        self.beside(async move {
            let turn = account.inner().turn();
            let done = account.deregister(&environment_id).await;
            if done.is_ok() {
                account.inner().tells(turn, |kept| {
                    Arc::make_mut(&mut kept.shown)
                        .machines
                        .retain(|one| one.linked.environment_id != environment_id);
                    true
                });
            }
            then(done);
            (account.inner().wake)();
        });
    }

    async fn look_over(&self, turn: u64, sign_in: String) {
        let inner = self.inner();
        let (listed, unusable) = match self.listed().await {
            Ok(listed) => listed,
            Err(refusal) => {
                inner.tells(turn, |kept| {
                    kept.clean_at = None;
                    let shown = Arc::make_mut(&mut kept.shown);
                    shown.asking = false;
                    shown.problem = Some(refusal);
                    true
                });
                return;
            }
        };
        // One that is not in the account any more is not opened without the service either.
        let machines = listed.iter().map(|one| one.environment_id.clone());
        inner.has_only(turn, machines.chain(unusable.iter().cloned()).collect());
        inner.tells(turn, |kept| {
            let shown = Arc::make_mut(&mut kept.shown);
            let mut before = std::mem::take(&mut shown.machines);
            shown.machines = { listed.iter() }
                .map(|linked| {
                    let same = |one: &Listed| one.linked.environment_id == linked.environment_id;
                    // It is as it was until it is heard of again.
                    match before.iter().position(same) {
                        Some(at) => Listed {
                            linked: linked.clone(),
                            ..before.swap_remove(at)
                        },
                        None => Listed::new(linked.clone()),
                    }
                })
                .collect();
            shown.unusable = unusable;
            shown.sign_in = Some(sign_in);
            shown.problem = None;
            true
        });
        let asked = listed.iter().map(|linked| async move {
            let said = self.status(linked).await;
            let clean = said.is_ok();
            inner.tells(turn, |kept| {
                let shown = Arc::make_mut(&mut kept.shown);
                let mut all = shown.machines.iter_mut();
                let Some(one) = all.find(|one| one.linked == *linked) else {
                    return false;
                };
                one.hears(said);
                true
            });
            clean
        });
        let limit = async {
            let said = self.tunnels().await;
            let clean = said.is_ok();
            // One that is not said leaves the one there is.
            if let Ok(tunnels) = said {
                inner.tells(turn, |kept| {
                    let known = Arc::make_mut(&mut kept.shown).tunnels.replace(tunnels);
                    known != Some(tunnels)
                });
            }
            clean
        };
        let apps = async {
            // An older service says no to this one: then nothing is known, and all goes on as before.
            if let Ok(apps) = self.apps().await {
                inner.tells(turn, |kept| {
                    let shown = Arc::make_mut(&mut kept.shown);
                    let known = shown.apps.replace(apps);
                    known != shown.apps
                });
            }
        };
        let machines = futures_util::future::join_all(asked);
        let (clean, limit, ()) = futures_util::future::join3(machines, limit, apps).await;
        let clean = limit && clean.iter().all(|clean| *clean);
        let now = inner.asker.world.now();
        inner.tells(turn, |kept| {
            kept.clean_at = clean.then_some(now);
            Arc::make_mut(&mut kept.shown).asking = false;
            true
        });
    }
}

impl Inner {
    /// Changes what is known, unless the sign-in it was asked under is over. `change` says whether
    /// there is something new to see, which is what comes back.
    fn tells(&self, turn: u64, change: impl FnOnce(&mut Kept) -> bool) -> bool {
        // First the number, then the list, as where a sign-in begins or ends.
        let news = self.during(turn, || change(&mut lock(&self.roster)));
        if news {
            (self.wake)();
        }
        news
    }
}
