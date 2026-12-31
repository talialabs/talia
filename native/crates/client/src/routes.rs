//! The ways to one machine: what each is called, where a new one goes among them, and which one is
//! tried when. Upstream: `connection/routes.ts` and `connectOverRoutes` in `connection/driver.ts`;
//! `tests/upstream/routes.mjs` runs both and `expected/routes.json` is what they say.
//!
//! A way is known by the address it is saved under. That of a way over Talia Connect names the
//! sign-in ([`crate::connect::over_connect`]), so there is one for each machine at most, and one of
//! a sign-in that is over is another way than that of the next.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::time::Sleep;
use url::Url;

use crate::connect::over_connect;
use crate::machines_map::way;
use crate::ssh::over_ssh;

mod found;
pub use found::{Beside, Found, FoundWays};
pub(crate) use found::{MOST as MOST_FOUND, tells_any};
pub(crate) use found::{read as read_told, read_in_doubt, read_over_ssh};

/// How a machine is reached, the nearest first (`ROUTE_KIND_RANK`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Loopback,
    Lan,
    Tailnet,
    Vpn,
    Public,
    Ssh,
    Connect,
}

impl Kind {
    /// Of a saved address.
    #[must_use]
    pub fn of(saved: &str) -> Self {
        if over_connect(saved) {
            return Self::Connect;
        }
        if over_ssh(saved) {
            return Self::Ssh;
        }
        match way(saved) {
            "This device" => Self::Loopback,
            "LAN" => Self::Lan,
            "Tailscale" => Self::Tailnet,
            "VPN" => Self::Vpn,
            _ => Self::Public,
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Loopback => 0,
            Self::Lan => 1,
            Self::Tailnet | Self::Vpn => 2,
            Self::Public => 3,
            Self::Ssh => 4,
            Self::Connect => 5,
        }
    }
}

/// What it means that nothing encrypts the way to a machine.
pub const RISK: &str = "Others in this network could read along and give commands.";

/// What a way is called (`connectionRouteLabelText`). One over SSH is named by whoever knows its
/// host.
#[must_use]
pub fn label(saved: &str) -> String {
    label_as(saved, Kind::of(saved))
}

/// [`label`] of an address that is known to be of this kind.
#[must_use]
pub fn label_as(saved: &str, kind: Kind) -> String {
    match kind {
        Kind::Connect => "Talia Connect".to_owned(),
        Kind::Loopback => "This device".to_owned(),
        Kind::Lan => "LAN".to_owned(),
        // Tailscale Serve answers on the machine's name; its plain address is another way.
        Kind::Tailnet if saved.starts_with("https:") => "Tailscale HTTPS".to_owned(),
        Kind::Tailnet => "Tailscale".to_owned(),
        Kind::Vpn => "VPN".to_owned(),
        Kind::Ssh => "SSH".to_owned(),
        Kind::Public => {
            let host = Url::parse(saved).ok();
            let host = host.as_ref().and_then(Url::host_str).map(str::to_owned);
            host.unwrap_or_else(|| "Remote link".to_owned())
        }
    }
}

/// Where a way that was just added goes among the others: before those that are farther, and first
/// among its own kind, so that what was just paired is what connects (`upsertRoute`).
#[must_use]
pub fn place<'a>(saved: impl IntoIterator<Item = &'a str>, new: &str) -> usize {
    let kind = Kind::of(new);
    let mut count = 0;
    for one in saved {
        let one = Kind::of(one);
        if one.rank() > kind.rank() || one == kind {
            return count;
        }
        count += 1;
    }
    count
}

/// Whether two ways are saved for one address.
#[must_use]
pub fn same_address(one: &str, other: &str) -> bool {
    one.trim_end_matches('/') == other.trim_end_matches('/')
}

/// Which of a machine's ways gives its place to one that was just paired or given by the account:
/// that at the same address, else the one that was `meant`. Where nobody meant one, it is that of
/// its sort: the account's, the one over SSH, or the first of the machine's own. None: it is one
/// more.
#[must_use]
pub fn gives_way<'a>(ways: &'a [String], new: &str, meant: Option<&str>) -> Option<&'a str> {
    let find = |good: &dyn Fn(&str) -> bool| {
        let mut ways = ways.iter().map(String::as_str);
        ways.find(|way| good(way))
    };
    if let Some(same) = find(&|way| way == new) {
        return Some(same);
    }
    if let Some(meant) = meant {
        return find(&|way| way == meant && over_connect(way) == over_connect(new));
    }
    if over_connect(new) {
        return find(&over_connect);
    }
    find(&|way| over_ssh(new) && over_ssh(way)).or_else(|| find(&|way| !over_connect(way)))
}

/// How long a way has to say that the machine is there.
pub(crate) const CHECK: Duration = Duration::from_millis(2_500);
/// The ways before the last have this long between them, so that a connection over the account does
/// not wait for a network the device has left.
const HEAD_START: Duration = Duration::from_millis(500);
/// A home address that is there answers about as soon as a farther one. So once a farther one has
/// answered, those at home have only this long, also the one that worked last: if it answers after
/// all, the look for a better way goes back to it (`NEARBY_ROUTE_GRACE_MS`, newer than the pin).
const GRACE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Check {
    Answered,
    Silent,
    /// There is nothing to ask before the way is tried.
    Unchecked,
}

/// What a failure of one way says about the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    /// It may work later.
    Later,
    /// The machine, or whoever answers there, refuses.
    Refused,
    /// The same, and it refuses this device's sign-in.
    NotTaken,
    /// The account refuses, or whoever answers at an address that the machine told itself. Neither
    /// can explain why the machine itself was not reached.
    ByAccount,
    /// The same, and the machine does not take the session any more that it gave for this address.
    Ended,
    /// The machine is of another version, on every way.
    Unsupported,
}

pub(crate) trait Dial {
    type Up;
    type Error;
    /// Runs beside what is tried meanwhile. It sends nothing of the session.
    fn check(&self, at: usize) -> impl Future<Output = Check> + Send + 'static;
    fn connect(&self, at: usize) -> impl Future<Output = Result<Self::Up, Self::Error>>;
    fn class(&self, at: usize, error: &Self::Error) -> Class;
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Plan {
    /// Tried only when no other one works.
    pub(crate) cooled: HashSet<usize>,
    /// Tried before the others, and not together with those of its kind: the one that worked last.
    pub(crate) first: Option<usize>,
    /// How many attempts there were before: each begins with another one of the silent ways.
    pub(crate) offset: usize,
    /// Beside a connection that may still be alive: what goes on there keeps the session it has.
    pub(crate) beside: bool,
}

/// What came of an attempt over all ways, beside the connection or why there is none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tried {
    /// Those that do not take this device's sign-in.
    pub(crate) not_taken: Vec<usize>,
}

/// Tries the ways, given by their kinds, in their order until one connects. The error is the one that says most.
pub(crate) async fn connect<D: Dial>(
    dial: &D,
    kinds: &[Kind],
    plan: &Plan,
) -> (Result<(usize, D::Up), Option<D::Error>>, Tried) {
    let mut attempt = Attempt {
        dial,
        kinds,
        plan,
        tried: Tried::default(),
        errors: Vec::new(),
        later: None,
        first_later: None,
        refused: None,
        by_account: None,
    };
    let first = plan.first.filter(|at| !plan.cooled.contains(at));
    let others = (0..kinds.len()).filter(|at| Some(*at) != first);
    let all: Vec<usize> = first.into_iter().chain(others).collect();
    let (ready, cooled): (Vec<usize>, Vec<usize>) =
        all.iter().partition(|at| !plan.cooled.contains(at));
    let tiers = if ready.is_empty() || cooled.is_empty() {
        vec![all]
    } else {
        vec![ready, cooled]
    };
    let mut landed = None;
    for tier in &tiers {
        match attempt.tier(tier).await {
            Next::Up(at, up) => landed = Some(Ok((at, up))),
            Next::End(error) => landed = Some(Err(error)),
            Next::On => {}
        }
        if landed.is_some() {
            break;
        }
    }
    let landed = landed.unwrap_or_else(|| {
        Err(attempt
            .later
            .or(attempt.refused)
            .or(attempt.first_later)
            .or(attempt.by_account)
            .unwrap_or_default())
    });
    let landed = landed.map_err(|at| {
        let mut errors = attempt.errors.into_iter();
        errors.nth(at)
    });
    (landed, attempt.tried)
}

enum Next<U> {
    Up(usize, U),
    /// No other way is tried: the error with this number is why.
    End(usize),
    On,
}

/// Errors are numbers of [`Attempt::errors`].
struct Attempt<'a, D: Dial> {
    dial: &'a D,
    kinds: &'a [Kind],
    plan: &'a Plan,
    tried: Tried,
    errors: Vec<D::Error>,
    later: Option<usize>,
    /// Stays when `later` is set aside, so that a refusal of the account never ends the tries.
    first_later: Option<usize>,
    refused: Option<usize>,
    by_account: Option<usize>,
}

impl<D: Dial> Attempt<'_, D> {
    /// One way. `later` is set when it may work later.
    async fn one(&mut self, at: usize, later: &mut bool) -> Next<D::Up> {
        let error = match self.dial.connect(at).await {
            Ok(up) => return Next::Up(at, up),
            Err(error) => error,
        };
        let class = self.dial.class(at, &error);
        let number = self.errors.len();
        self.errors.push(error);
        match class {
            Class::Later => {
                self.later.get_or_insert(number);
                self.first_later.get_or_insert(number);
                *later = true;
            }
            Class::ByAccount | Class::Ended => {
                self.by_account.get_or_insert(number);
            }
            Class::Refused | Class::NotTaken => {
                self.refused.get_or_insert(number);
            }
            Class::Unsupported => return Next::End(number),
        }
        if matches!(class, Class::NotTaken | Class::Ended) {
            self.tried.not_taken.push(at);
        }
        Next::On
    }

    fn was_refused(&self) -> bool {
        self.refused.is_some() || self.by_account.is_some()
    }

    async fn tier(&mut self, ways: &[usize]) -> Next<D::Up> {
        let mut later = false;
        if let [only] = ways
            && (!self.was_refused() || self.later.is_some())
        {
            return self.one(*only, &mut later).await;
        }
        let mut checks: Vec<Checking> = { ways.iter() }
            .map(|at| Checking::Runs(tokio::spawn(self.dial.check(*at))))
            .collect();
        let kinds = self.kinds;
        let near = |at: usize| matches!(kinds[at], Kind::Loopback | Kind::Lan);
        let mut patience = Patience {
            head_start: Box::pin(tokio::time::sleep(HEAD_START)),
            farther: (0..ways.len()).filter(|at| !near(ways[*at])).collect(),
            grace: None,
        };
        let mut silent = Vec::new();
        let mut still = Vec::new();
        let mut start = 0;
        while start < ways.len() {
            let mut end = start + 1;
            let alone = self.plan.first == Some(ways[start]);
            while !alone && end < ways.len() && self.kinds[ways[end]] == self.kinds[ways[start]] {
                end += 1;
            }
            // Those of one kind race, so that the one that is there does not wait for the other.
            let mut pending: Vec<usize> = (start..end).collect();
            let is_near = near(ways[start]);
            while !pending.is_empty() {
                let answered = patience.first(&mut checks, &pending, is_near).await;
                let Some((position, check)) = answered else {
                    silent.append(&mut pending);
                    break;
                };
                let index = pending.remove(position);
                if check == Check::Silent {
                    silent.push(index);
                    continue;
                }
                match self.one(ways[index], &mut later).await {
                    Next::On => {}
                    ended => return ended,
                }
            }
            start = end;
        }
        while !silent.is_empty() {
            let (position, check) = first(&mut checks, &silent).await;
            let index = silent.remove(position);
            if check == Check::Silent {
                still.push(index);
                continue;
            }
            match self.one(ways[index], &mut later).await {
                Next::On => {}
                ended => return ended,
            }
        }
        still.sort_unstable();
        if !still.is_empty() {
            let offset = self.plan.offset % still.len();
            still.rotate_left(offset);
        }
        for index in still {
            // The next attempt comes to it sooner than this one would.
            if later {
                break;
            }
            let had_later = self.later.is_some();
            match self.one(ways[index], &mut later).await {
                Next::On => {}
                ended => return ended,
            }
            // One that never answered cannot explain why one that answered refused.
            if !had_later && self.was_refused() {
                self.later = None;
            }
            if !had_later && self.refused.is_some() {
                later = false;
            }
        }
        Next::On
    }
}

/// A check that runs by itself, and is given up when nobody waits for it any more.
enum Checking {
    Runs(tokio::task::JoinHandle<Check>),
    Done(Check),
}

impl Checking {
    fn poll(&mut self, context: &mut Context<'_>) -> Poll<Check> {
        if let Self::Runs(task) = self {
            let Poll::Ready(check) = Pin::new(task).poll(context) else {
                return Poll::Pending;
            };
            *self = Self::Done(check.unwrap_or(Check::Silent));
        }
        match self {
            Self::Done(check) => Poll::Ready(*check),
            Self::Runs(_) => Poll::Pending,
        }
    }
}

impl Drop for Checking {
    fn drop(&mut self) {
        if let Self::Runs(task) = self {
            task.abort();
        }
    }
}

/// The first of these checks that is over, by its place in `of`.
async fn first(checks: &mut [Checking], of: &[usize]) -> (usize, Check) {
    std::future::poll_fn(|context| poll_first(checks, of, context)).await
}

fn poll_first(
    checks: &mut [Checking],
    of: &[usize],
    context: &mut Context<'_>,
) -> Poll<(usize, Check)> {
    for (position, index) in of.iter().enumerate() {
        if let Poll::Ready(check) = checks[*index].poll(context) {
            return Poll::Ready((position, check));
        }
    }
    Poll::Pending
}

/// How long the ways of an attempt are waited for before the next one's turn.
struct Patience {
    head_start: Pin<Box<Sleep>>,
    /// The checks of the ways that are not at home.
    farther: Vec<usize>,
    /// Runs once one of those has answered.
    grace: Option<Pin<Box<Sleep>>>,
}

impl Patience {
    /// [`first`], or none once those of these ways have had their time.
    async fn first(
        &mut self,
        checks: &mut [Checking],
        of: &[usize],
        is_near: bool,
    ) -> Option<(usize, Check)> {
        std::future::poll_fn(|context| {
            if let Poll::Ready(answered) = poll_first(checks, of, context) {
                return Poll::Ready(Some(answered));
            }
            if self.head_start.as_mut().poll(context).is_ready() {
                return Poll::Ready(None);
            }
            if !is_near {
                return Poll::Pending;
            }
            // Each is asked, so that whichever answers first wakes this.
            for at in &self.farther {
                let answered = checks[*at].poll(context) == Poll::Ready(Check::Answered);
                if answered && self.grace.is_none() {
                    self.grace = Some(Box::pin(tokio::time::sleep(GRACE)));
                }
            }
            match &mut self.grace {
                Some(grace) => grace.as_mut().poll(context).map(|()| None),
                None => Poll::Pending,
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests;
