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
    /// The process of the program to start again.
    restarts: watch::Sender<Option<u32>>,
}

impl Default for Lent {
    fn default() -> Self {
        Self {
            wanted: watch::channel(None).0,
            held: watch::channel(None).0,
            restarts: watch::channel(None).0,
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

    /// Has the program `pid` end and another one start in its place, for the
    /// same tunnel. Whether it holds the lent tunnel now.
    pub fn restart(&self, pid: u32) -> bool {
        let held = self.held.borrow();
        let program = held.as_ref().and_then(|held| held.program.as_ref());
        let is_held = program.is_some_and(|program| program.pid == pid);
        if is_held {
            self.restarts.send_replace(Some(pid));
        }
        is_held
    }

    /// For who holds it open: each time, the process that is to start again.
    #[must_use]
    pub fn restarts(&self) -> watch::Receiver<Option<u32>> {
        self.restarts.subscribe()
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
