//! A tunnel that another part of the server has from somebody else: Talia
//! Connect gets one from its account service. It is held open like the user's
//! own, by the same connector and with the same check of where it leads. The
//! user's own goes first: there is one at a time.

use tokio::sync::watch;

use crate::connector::{Program, State};
use crate::setting::Setting;

/// A tunnel to hold open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loan {
    pub setting: Setting,
    /// Tells it from another one of the same name, whose token is new.
    pub id: String,
}

/// How a lent tunnel is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// Of the [`Loan`].
    pub id: String,
    pub state: State,
    /// What holds it open, while it runs.
    pub program: Option<Program>,
}

/// Where a tunnel is lent to the server. `TunnelFeature` provides it.
pub struct Lent {
    wanted: watch::Sender<Option<Loan>>,
    held: watch::Sender<Option<Held>>,
}

impl Default for Lent {
    fn default() -> Self {
        Self {
            wanted: watch::channel(None).0,
            held: watch::channel(None).0,
        }
    }
}

impl Lent {
    /// Takes the place of the one that was lent.
    pub fn lend(&self, loan: Loan) {
        self.want(Some(loan));
    }

    /// Ends it. [`Self::held`] is empty once its program is gone.
    pub fn end(&self) {
        self.want(None);
    }

    fn want(&self, loan: Option<Loan>) {
        self.wanted.send_if_modified(|now| {
            let changed = *now != loan;
            *now = loan;
            changed
        });
    }

    /// The one that is held open, if one is.
    #[must_use]
    pub fn held(&self) -> watch::Receiver<Option<Held>> {
        self.held.subscribe()
    }

    /// For who holds it open: what is lent now.
    #[must_use]
    pub fn wanted(&self) -> watch::Receiver<Option<Loan>> {
        self.wanted.subscribe()
    }

    /// For who holds it open: how it is, and nothing once the program is gone.
    pub fn tell(&self, held: Option<Held>) {
        self.held.send_replace(held);
    }
}
