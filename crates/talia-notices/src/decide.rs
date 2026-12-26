//! When how a thread stands becomes a notice: what `publishThreadUnsafe` in
//! T3's `AgentAwarenessRelay.ts` publishes, and which of that calls the person
//! (`shouldAlertForActivity`). A service stands between the two there; here it
//! is one step.

use std::time::Duration;

use crate::awareness::{Phase, View};

/// A run can end a moment before the next one starts, so an end has to last.
pub(crate) const LASTS: Duration = Duration::from_secs(5);
/// Nobody is called for something that ended longer ago
/// (`TERMINAL_NOTIFICATION_FRESHNESS_MS`).
pub(crate) const FRESH: i64 = 2 * 60 * 1000;

/// One thing to tell, by a name that is the same whenever it is looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct News {
    pub phase: Phase,
    pub name: String,
}

impl News {
    fn of(phase: Phase, id: Option<&str>) -> Self {
        let word = match phase {
            Phase::Approval => "approval",
            Phase::Input => "input",
            Phase::Finished => "finished",
            Phase::Failed => "failed",
            Phase::Working => "",
        };
        Self {
            phase,
            name: format!("{word}:{}", id.unwrap_or_default()),
        }
    }

    /// A wait that has no id. It is told once, and again when it came back
    /// after it was gone.
    pub(crate) fn is_nameless(name: &str) -> bool {
        name.ends_with(':')
    }
}

/// How a thread stood when it was looked at last.
#[derive(Clone, Debug, Default)]
pub(crate) struct Course {
    last: Option<(Phase, Option<String>)>,
    /// When an end, or that there is nothing to tell any more, counts.
    counts_at: Option<i64>,
    /// What may still turn out to have finished, also when the person puts the
    /// thread away in that time.
    held: bool,
    /// When it was to be looked at or told first, if that could not be done yet.
    asked_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Step {
    pub news: Option<News>,
    /// Look again then, whatever happens.
    pub again_at: Option<i64>,
}

impl Course {
    /// What it waits for now, as it was seen last.
    pub(crate) fn wait(&self) -> Option<News> {
        let (phase, id) = self.last.as_ref()?;
        phase.is_wait().then(|| News::of(*phase, id.as_deref()))
    }

    /// Nothing is known of it any more that a later look needs.
    pub(crate) fn is_over(&self) -> bool {
        self.last.is_none() && self.counts_at.is_none() && !self.held && self.asked_at.is_none()
    }

    /// It could not be looked at, or its news not be told: what was news `now` still
    /// is at the next look, however long that takes.
    pub(crate) fn is_asked_again(&mut self, now: i64) {
        self.asked_at.get_or_insert(now);
    }

    /// Whether `view`, the first that is known of its thread, shows something from
    /// long ago. It was here before anybody looked, or an import brought it with a
    /// thread that has an open question or ended elsewhere. An unrelated change of
    /// the thread makes it no news.
    fn is_old(&self, view: &View, now: i64) -> bool {
        let now = self.asked_at.unwrap_or(now);
        let Some(phase) = view.phase.filter(|_| self.last.is_none()) else {
            return false;
        };
        let began = if phase.is_wait() {
            Some(view.waits_since.unwrap_or(view.updated_at))
        } else {
            view.completed_at.filter(|_| phase.is_end())
        };
        // A run that ends is looked at again after a moment.
        began.is_some_and(|began| now - began > FRESH + millis(LASTS))
    }

    /// `since`: what ended before then is not news, unless it was seen to run.
    pub(crate) fn look(&mut self, view: &View, now: i64, since: i64) -> Step {
        let stands = view.phase.map(|phase| (phase, view.id.clone()));
        let ends = view.phase.is_some_and(Phase::is_end);
        if ends && self.last.is_none() && view.completed_at.is_none_or(|at| at <= since) {
            return Step::default();
        }
        if self.is_old(view, now) {
            // It is known now, and only what comes after it is news.
            *self = Self {
                last: stands,
                ..Self::default()
            };
            return Step::default();
        }
        let finished_while_held = stands.is_none() && self.held;
        if self.last == stands && !finished_while_held {
            self.counts_at = None;
            self.held = false;
            self.asked_at = None;
            return Step::default();
        }
        if matches!(view.phase, None | Some(Phase::Finished)) {
            self.held |= view.phase.is_some();
            let counts_at = *self.counts_at.get_or_insert(now + millis(LASTS));
            if now < counts_at {
                return Step {
                    news: None,
                    again_at: Some(counts_at),
                };
            }
        }
        self.counts_at = None;
        // Put away while it was held: that is told, and then it is as good as gone.
        let put_away = finished_while_held && view.finished_and_settled;
        self.held = false;
        self.asked_at = None;
        self.last = stands;
        let phase = if put_away {
            Some(Phase::Finished)
        } else {
            view.phase
        };
        let fresh = |phase: &Phase| !phase.is_end() || now - view.updated_at <= FRESH;
        let phase = phase.filter(|phase| *phase != Phase::Working).filter(fresh);
        Step {
            news: phase.map(|phase| News::of(phase, view.id.as_deref())),
            again_at: None,
        }
    }
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINCE: i64 = 1_000_000;

    fn view(phase: Option<Phase>, id: &str, at: i64) -> View {
        View {
            phase,
            id: Some(id.to_owned()),
            finished_and_settled: false,
            completed_at: phase.filter(|phase| phase.is_end()).map(|_| at),
            waits_since: phase.filter(|phase| phase.is_wait()).map(|_| at),
            updated_at: at,
        }
    }

    fn told(step: &Step) -> Option<&str> {
        step.news.as_ref().map(|news| news.name.as_str())
    }

    #[test]
    fn a_wait_is_told_at_once_and_an_end_when_it_lasts() {
        let mut course = Course::default();
        let now = SINCE + 1;
        let waits = view(Some(Phase::Approval), "one", now);
        assert_eq!(told(&course.look(&waits, now, SINCE)), Some("approval:one"));
        assert_eq!(told(&course.look(&waits, now, SINCE)), None);

        let done = view(Some(Phase::Finished), "run", now);
        let step = course.look(&done, now, SINCE);
        assert_eq!((told(&step), step.again_at), (None, Some(now + 5000)));
        // It went on after all, and ends later.
        course.look(&view(Some(Phase::Working), "", now), now + 100, SINCE);
        let step = course.look(&done, now + 6000, SINCE);
        assert_eq!((told(&step), step.again_at), (None, Some(now + 11_000)));
        let step = course.look(&done, now + 11_000, SINCE);
        assert_eq!(told(&step), Some("finished:run"));
        assert_eq!(told(&course.look(&done, now + 12_000, SINCE)), None);
    }

    #[test]
    fn what_ended_before_or_long_ago_is_not_news() {
        let mut course = Course::default();
        let failed = |at| view(Some(Phase::Failed), "run", at);
        assert_eq!(course.look(&failed(SINCE), SINCE, SINCE), Step::default());
        assert!(course.is_over());
        // One that nobody saw run, but that ended since.
        let step = course.look(&failed(SINCE + 1), SINCE + 1, SINCE);
        assert_eq!(told(&step), Some("failed:run"));
        let mut course = Course::default();
        let step = course.look(&failed(SINCE + 1), SINCE + FRESH + 2, SINCE);
        assert_eq!(told(&step), None);
    }

    /// As a thread that an import brought: something changes in it, and what is
    /// open or ended there is seen for the first time.
    #[test]
    fn what_was_there_long_before_it_was_seen_is_not_news() {
        let now = SINCE + 3 * FRESH;
        for phase in [
            Phase::Approval,
            Phase::Input,
            Phase::Finished,
            Phase::Failed,
        ] {
            let mut course = Course::default();
            let old = View {
                updated_at: now,
                ..view(Some(phase), "old", SINCE + 1)
            };
            assert_eq!(course.look(&old, now, SINCE), Step::default(), "{phase:?}");
            let step = course.look(&old, now + 6000, SINCE);
            assert_eq!(step, Step::default(), "{phase:?}");
            // What comes after it is.
            let next = view(Some(Phase::Approval), "new", now + 7000);
            let step = course.look(&next, now + 7000, SINCE);
            assert_eq!(told(&step), Some("approval:new"));
        }
        // One without a time is as old as its thread.
        let mut course = Course::default();
        let nameless = View {
            waits_since: None,
            ..view(Some(Phase::Input), "", SINCE + 1)
        };
        assert_eq!(course.look(&nameless, now, SINCE), Step::default());
    }

    /// The one before it was answered late, and only now it can be seen.
    #[test]
    fn a_wait_that_stood_behind_another_one_is_told() {
        let mut course = Course::default();
        let begun = SINCE + 1;
        let first = view(Some(Phase::Approval), "one", begun);
        assert!(course.look(&first, begun, SINCE).news.is_some());
        let second = view(Some(Phase::Approval), "two", begun);
        let step = course.look(&second, begun + 3 * FRESH, SINCE);
        assert_eq!(told(&step), Some("approval:two"));
    }

    #[test]
    fn what_could_not_be_told_is_told_later_however_long_it_takes() {
        let waits = view(Some(Phase::Approval), "one", SINCE + 1);
        let asked = |at| {
            let mut course = Course::default();
            course.is_asked_again(at);
            course.is_asked_again(at + FRESH);
            assert!(!course.is_over());
            course
        };
        let mut course = asked(SINCE + 2);
        let step = course.look(&waits, SINCE + 5 * FRESH, SINCE);
        assert_eq!(told(&step), Some("approval:one"));
        // What was old already does not become news by that.
        let step = asked(SINCE + 3 * FRESH).look(&waits, SINCE + 5 * FRESH, SINCE);
        assert_eq!(told(&step), None);
        // Or it is over by then.
        let mut course = asked(SINCE);
        course.look(&view(None, "", SINCE), SINCE + FRESH, SINCE);
        assert!(course.is_over());
    }

    #[test]
    fn what_is_put_away_in_the_moment_it_ends_is_told_all_the_same() {
        let mut course = Course::default();
        let now = SINCE + 1;
        course.look(&view(Some(Phase::Working), "", now), now, SINCE);
        course.look(&view(Some(Phase::Finished), "run", now), now, SINCE);
        let gone = |finished_and_settled| View {
            finished_and_settled,
            ..view(None, "run", now)
        };
        let step = course.look(&gone(true), now + 1000, SINCE);
        assert_eq!(step.again_at, Some(now + 5000));
        let step = course.look(&gone(true), now + 5000, SINCE);
        assert_eq!(told(&step), Some("finished:run"));
        assert_eq!(told(&course.look(&gone(true), now + 6000, SINCE)), None);
        assert!(course.is_over());

        // But not one that somebody stopped, or that went on without a word.
        let mut course = Course::default();
        course.look(&view(Some(Phase::Finished), "run", now), now, SINCE);
        assert_eq!(told(&course.look(&gone(false), now + 5000, SINCE)), None);
    }
}
