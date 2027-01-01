//! The notices in the pill: one at a time, what stopped the thread before what only warns of
//! something (refurnish's `composerPillFace`). The others stand in the opened pill.

use talia_native_client::places::clones::Phase;
use talia_native_client::sign_in::Sign;
use talia_native_client::time::Millis;

use super::Main;
use super::feedback::Status;
use super::pill::{About, Face};

/// A notice about the thread or its machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// The accounts of `/usage-limits`, which the user asked for.
    Accounts,
    /// A usage limit that ended the turn.
    Limit,
    /// The machine is away.
    Away,
    /// The run failed.
    Failed,
    /// The repository is being cloned, or could not be.
    Clone,
    /// The thread moves to another machine, or came from one.
    Move,
    /// The provider cannot be used.
    Provider,
    /// Another branch is checked out.
    Branch,
    /// Whether to switch to the thread's branch with changes that are not committed.
    Switch,
    /// A Stop that was not obeyed yet.
    Stop,
    /// The next message starts a fresh session.
    Fresh,
    /// What became of `/feedback`.
    Feedback,
}

/// What stands in front, the first first. Those of one rank keep the order they are looked at in.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// The user has just asked for it, or is asked about it.
    Asked,
    Limit,
    Error,
    Warning,
    /// Something that is under way.
    Live,
    /// It needs nothing: it does not take the pill from the turn.
    Told,
}

impl Main {
    fn ranked(&self, now: Millis) -> Vec<(Rank, Over)> {
        if !self.has_pill() {
            return Vec::new();
        }
        let failed_or = |failed: bool, rank| if failed { Rank::Error } else { rank };
        let away = self
            .connection_banner()
            .map(|said| failed_or(said.blocked, Rank::Warning));
        let clone = self
            .open_clone()
            .map(|clone| failed_or(clone.phase == Phase::Failed, Rank::Live));
        let moves = if self.asking_to_move().is_some() {
            Some(Rank::Live)
        } else if self.adoptable().is_some() {
            Some(Rank::Warning)
        } else {
            self.open_handoff()
                .map(|one| failed_or(one.state == "failed", Rank::Live))
        };
        let provider = self.provider_notice().map(|notice| match notice.sign {
            Sign::Error => Rank::Error,
            Sign::Setup => Rank::Live,
            _ => Rank::Warning,
        });
        let branch = self.branch_changed().map(|branches| branches.confirm);
        let stop = self.pending_stop().map(|stop| match stop.unresponsive {
            true => Rank::Error,
            false => Rank::Live,
        });
        let feedback = self.feedback_notice().map(|one| match one.status {
            Status::Uploading => Rank::Live,
            Status::Sent(_) => Rank::Asked,
            Status::Failed(_) | Status::Unsure => Rank::Error,
        });
        let is = |there: bool, rank| there.then_some(rank);
        // The turn that failed is the one before, once the next was begun here: also until the list
        // has it, which can be later than the conversation.
        let next = self.is_connected() && { self.thread_id() }
            .is_some_and(|thread| self.begun_here(thread).is_some());
        let all = [
            (is(branch == Some(true), Rank::Asked), Over::Switch),
            (
                is(self.limits_panel(now).is_some(), Rank::Asked),
                Over::Accounts,
            ),
            (is(self.limit_line(now).is_some(), Rank::Limit), Over::Limit),
            (away, Over::Away),
            (stop, Over::Stop),
            (
                is(!next && self.failure().is_some(), Rank::Error),
                Over::Failed,
            ),
            (clone, Over::Clone),
            (moves, Over::Move),
            (provider, Over::Provider),
            (is(branch == Some(false), Rank::Warning), Over::Branch),
            (is(self.fresh_armed(), Rank::Told), Over::Fresh),
            (feedback, Over::Feedback),
        ];
        let mut all: Vec<(Rank, Over)> = { all.into_iter() }
            .filter_map(|(rank, over)| Some((rank?, over)))
            .collect();
        all.sort_by_key(|(rank, _)| *rank);
        all
    }

    /// All there are now, the most important first.
    #[must_use]
    pub fn over_notices(&self, now: Millis) -> Vec<Over> {
        { self.ranked(now).into_iter() }
            .map(|(_, over)| over)
            .collect()
    }

    /// The one that takes the pill from the turn, and with `told` one that does not.
    pub(super) fn notice_face(&self, now: Millis, told: bool) -> Option<Face> {
        let (_, over) =
            { self.ranked(now).into_iter() }.find(|(rank, _)| (*rank == Rank::Told) == told)?;
        Some(Face {
            about: About::Notice(over),
            // The view has its words: they are drawn with its buttons.
            words: String::new(),
            detail: None,
            beside: 0,
            since: match over {
                Over::Stop => self.pending_stop().and_then(|stop| stop.requested),
                _ => None,
            },
            rests: true,
        })
    }
}
