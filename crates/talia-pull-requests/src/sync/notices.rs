//! What the rest of the server reads of pull requests, as far as the sync has
//! to know: one that shows another state than before is read again at once.

use std::sync::{Arc, Mutex, OnceLock, Weak};

use indexmap::IndexMap;
use serde_json::Value;
use talia_fold::{PullRequestKey, change_request_key};

use super::reactor::Syncer;
use crate::github::HeadPullRequest;
use crate::list::lock;
use crate::summary::supersedes;

/// How many pull requests the states are remembered of.
const CAPACITY: usize = 2_048;

/// The states last read (`noteDetailReading`, `PullRequestService.ts`;
/// `noteLookupState`, `GitManager.ts`), and whom to tell.
#[derive(Default)]
pub(crate) struct Notices {
    syncer: OnceLock<Weak<Syncer>>,
    details: Mutex<IndexMap<String, Value>>,
    lookups: Mutex<IndexMap<String, (&'static str, bool)>>,
}

fn remember<V>(states: &mut IndexMap<String, V>, key: String, value: V) -> Option<V> {
    let previous = states.shift_remove(&key);
    if states.len() >= CAPACITY {
        states.shift_remove_index(0);
    }
    states.insert(key, value);
    previous
}

impl Notices {
    pub(crate) fn tell(&self, syncer: &Arc<Syncer>) {
        // Set once, when the server starts.
        let _ = self.syncer.set(Arc::downgrade(syncer));
    }

    pub(crate) fn request(&self, key: PullRequestKey) {
        if let Some(syncer) = self.syncer.get().and_then(Weak::upgrade) {
            syncer.request([key]);
        }
    }

    /// The pull request `reference` names, which may leave out the host.
    pub(crate) fn request_reference(&self, reference: &Value, host: Option<&str>) {
        let host = reference["host"].as_str().or(host);
        let repository = reference["repository"].as_str();
        let (Some(host), Some(repository), Some(number)) =
            (host, repository, reference["number"].as_u64())
        else {
            return;
        };
        self.request(PullRequestKey {
            host: host.to_owned(),
            repository: repository.to_owned(),
            number,
        });
    }

    /// The page of a pull request was read.
    pub(crate) fn detail(&self, reference: &Value, detail: &Value) {
        let text = |name: &str| reference[name].as_str().unwrap_or_default().to_lowercase();
        let key = format!(
            "{} {} {} {}",
            reference["projectId"],
            text("host"),
            text("repository"),
            reference["number"]
        );
        let reading = serde_json::json!({
            "state": detail["state"],
            "isDraft": detail["isDraft"],
            "updatedAt": detail["updatedAt"],
        });
        let previous = {
            let mut details = lock(&self.details);
            if !supersedes(details.get(&key), &reading) {
                return;
            }
            remember(&mut details, key, reading.clone())
        };
        let same = previous.is_some_and(|previous| {
            previous["state"] == reading["state"] && previous["isDraft"] == reading["isDraft"]
        });
        if !same {
            self.request_reference(reference, None);
        }
    }

    /// The pull request of a branch was looked up.
    pub(crate) fn lookup(&self, found: &HeadPullRequest) {
        let key = change_request_key(&found.url)
            .filter(|key| i64::try_from(key.number).is_ok_and(|number| number == found.number));
        let Some(key) = key else {
            return;
        };
        let state = (found.state.text(), found.is_draft);
        let id = format!("{}/{}#{}", key.host, key.repository, key.number);
        let previous = remember(&mut lock(&self.lookups), id, state);
        if previous.unwrap_or(("open", false)) != state {
            self.request(key);
        }
    }
}
