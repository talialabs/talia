//! What is done with a thread's messages and runs: the state, and what changes it.

use std::collections::HashSet;

use talia_native_client::retry::{self, Failed};
use talia_native_client::{Call, commands};

use super::Main;

#[derive(Default)]
pub struct State {
    /// Failures put away, by thread and words.
    dismissed: HashSet<(String, String)>,
    /// The run that was sent again. It stays so until the server says how it goes on, so that a
    /// slow one gives no second press.
    retrying: Option<String>,
}

/// The strip over the message field that says why the last run failed.
#[derive(Debug)]
pub struct Failure {
    pub words: String,
    /// What a retry would send, if the failed run can be run again.
    pub retry: Option<Failed>,
    pub retrying: bool,
}

impl Main {
    #[must_use]
    pub fn failure(&self) -> Option<Failure> {
        let row = self.thread_row()?;
        let error = row.error.as_ref()?;
        let put_away = (row.id.clone(), error.clone());
        if self.conversation.dismissed.contains(&put_away) {
            return None;
        }
        // Another thread's rows are on screen for a moment after a switch.
        let thread = self.thread().filter(|thread| thread.id == row.id);
        let retry = thread.and_then(retry::failed);
        let under_way = self.conversation.retrying.as_ref();
        Some(Failure {
            words: retry::readable(error),
            retrying: under_way.is_some_and(|run| retry.as_ref().is_some_and(|it| it.run == *run)),
            retry,
        })
    }

    /// Sends the failed run's message again, with the model and access the field stands at.
    pub fn retry_failed(&mut self) {
        let Some(failure) = self.failure().filter(|failure| !failure.retrying) else {
            return;
        };
        let (Some(failed), Some(row)) = (failure.retry, self.thread_row().cloned()) else {
            return;
        };
        let (model, access) = self.field.changes(Some(&row));
        if let Some(access) = access {
            let id = self.new_id("command");
            let set = commands::access(&id, &row.id, access);
            self.call(Call::command(set), |main, answer| {
                if let Err(refusal) = answer {
                    main.notice = Some(refusal.text);
                }
            });
        }
        let id = self.new_id("command");
        let message = retry::payload(&id, &row.id, &failed, model.as_ref());
        self.notice = None;
        self.conversation.retrying = Some(failed.run);
        self.call(Call::command(message), |main, answer| {
            if let Err(refusal) = answer {
                main.conversation.retrying = None;
                main.notice = Some(format!("Not sent. {}", refusal.text));
            }
        });
    }

    pub fn dismiss_failure(&mut self) {
        let row = self.thread_row();
        if let Some((thread, Some(error))) = row.map(|row| (row.id.clone(), row.error.clone())) {
            self.conversation.dismissed.insert((thread, error));
        }
    }
}
