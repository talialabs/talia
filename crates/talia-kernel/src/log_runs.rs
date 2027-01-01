//! Which log a client's place in it is of (`eventLogId`, upstream's 7d8f43233, newer than the pin).

use std::collections::HashMap;
use std::sync::OnceLock;

/// The runs of the server that this database knows of.
///
/// A place in the log is a number, and a database that was put back from a backup gives out the same
/// numbers again, for other events. So each run of the server has a name, which its clients keep beside
/// the number. The database has the names, and how long the log was when each run began: a run that it
/// does not know, or a number that came after what it has of one, is of a log that is gone.
///
/// `talia-log` fills it at the start. If that fails there is no name to give or to compare with: then
/// each client goes by its number alone, as with a server that knows no names.
#[derive(Debug, Default)]
pub struct LogRuns(OnceLock<Runs>);

#[derive(Debug)]
struct Runs {
    now: String,
    /// The head of the log when the next run began.
    ends: HashMap<String, i64>,
}

impl LogRuns {
    /// `earlier` are the runs before this one in their order, each with the head of the log when it
    /// began, and `now` is this one. Only the first call counts.
    pub fn begin(&self, earlier: Vec<(String, i64)>, now: (String, i64)) {
        let next: Vec<i64> = { earlier.iter().skip(1) }
            .map(|(_, began)| *began)
            .chain([now.1])
            .collect();
        let earlier = earlier.into_iter().map(|(name, _)| name);
        let mut ends: HashMap<String, i64> = earlier.zip(next).collect();
        ends.insert(now.0.clone(), i64::MAX);
        let _ = self.0.set(Runs { now: now.0, ends });
    }

    /// The name of this run.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.0.get().map(|runs| runs.now.as_str())
    }

    /// Whether this log has what a client saw that is at `sequence`, which `run` told it. One that names
    /// no run is an older client's and is believed, as is each while this run has no name.
    #[must_use]
    pub fn holds(&self, sequence: i64, run: Option<&str>) -> bool {
        let (Some(runs), Some(run)) = (self.0.get(), run) else {
            return true;
        };
        runs.ends.get(run).is_some_and(|end| sequence <= *end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_counts_up_to_where_the_next_run_began() {
        let runs = LogRuns::default();
        assert_eq!(runs.name(), None);
        assert!(runs.holds(7, None) && runs.holds(7, Some("one")));
        let earlier = vec![("one".to_owned(), 0), ("two".to_owned(), 5)];
        runs.begin(earlier, ("three".to_owned(), 9));
        assert_eq!(runs.name(), Some("three"));
        for (run, sequence, is_held) in [
            (Some("one"), 5, true),
            (Some("one"), 6, false),
            (Some("two"), 9, true),
            (Some("two"), 10, false),
            (Some("three"), 10, true),
            (Some("of another log"), 1, false),
            (None, 10, true),
        ] {
            assert_eq!(runs.holds(sequence, run), is_held, "{run:?} {sequence}");
        }
    }
}
