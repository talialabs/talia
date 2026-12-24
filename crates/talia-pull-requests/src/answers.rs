//! Whose a held answer is, so that it can be forgotten alone, and whether
//! something was forgotten while a read was under way (upstream's epochs).

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::list::Repository;

/// Upstream's `REF_EPOCH_CAPACITY`.
const MARKED: usize = 2_048;

/// The pull request an answer is about, and the project it was read for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct About {
    pub project: String,
    pub host: String,
    pub repository: String,
    pub number: u64,
}

impl About {
    pub(crate) fn new(project: &str, host: &str, repository: &str, number: u64) -> Self {
        Self {
            project: project.to_owned(),
            host: host.to_lowercase(),
            repository: repository.to_lowercase(),
            number,
        }
    }

    pub(crate) fn of(repository: &Repository, number: u64) -> Self {
        Self::new(
            &repository.project_id,
            &repository.host,
            &repository.name,
            number,
        )
    }

    /// The same pull request, for whichever project it was read.
    pub(crate) fn same_pull(&self, other: &Self) -> bool {
        self.number == other.number
            && self.host == other.host
            && self.repository == other.repository
    }
}

/// An answer and when it was read.
pub(crate) struct Answered {
    /// When it was kept, which its time to live counts from.
    pub at: i64,
    /// When the host was asked, for an answer that others are built from.
    pub read_at: i64,
    pub value: Value,
    pub about: Option<About>,
}

/// When each pull request, or everything, was last forgotten.
#[derive(Default)]
pub(crate) struct Marks {
    counter: u64,
    all: u64,
    pulls: IndexMap<(String, String, u64), u64>,
}

impl Marks {
    /// What a read takes at its start: it is held only if this still stands.
    pub(crate) fn of(&self, about: &About) -> u64 {
        let key = (about.host.clone(), about.repository.clone(), about.number);
        self.pulls
            .get(&key)
            .copied()
            .unwrap_or_default()
            .max(self.all)
    }

    /// The same for an answer about no single pull request.
    pub(crate) fn of_all(&self) -> u64 {
        self.all
    }

    pub(crate) fn forgot_all(&mut self) {
        self.counter += 1;
        self.all = self.counter;
        self.pulls.clear();
    }

    pub(crate) fn forgot(&mut self, about: &About) {
        self.counter += 1;
        let key = (about.host.clone(), about.repository.clone(), about.number);
        self.pulls.shift_remove(&key);
        if self.pulls.len() >= MARKED
            && let Some((_, mark)) = self.pulls.shift_remove_index(0)
        {
            self.all = self.all.max(mark);
        }
        self.pulls.insert(key, self.counter);
    }
}
