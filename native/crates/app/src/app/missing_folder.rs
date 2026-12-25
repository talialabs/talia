//! The open thread's folder is gone, so no run can begin in it: what the web app's `ChatView.tsx`
//! keeps as `missingWorkspace`. Its latest run says so, and the server is asked whether the folder
//! has come back since. A thread that goes on elsewhere ends it too: the run then speaks of a
//! folder that is no longer the thread's.

use std::collections::HashMap;

use serde_json::json;
use talia_native_client::connection::State as Connection;
use talia_native_client::missing_folder::path_of;
use talia_native_client::thread::panel::LatestRun;
use talia_native_client::{Call, Refusal};

use super::Main;

/// Why nothing is sent meanwhile, and what the banner is called.
pub const MISSING: &str = "Workspace folder missing";

/// What was asked, by the thread.
#[derive(Default)]
pub struct State {
    asked: HashMap<String, Asked>,
}

struct Asked {
    path: String,
    /// The run that said it. Another one's failure is asked about anew.
    run: LatestRun,
    going: bool,
    found: Found,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Unknown,
    Gone,
    There,
    /// It could not be asked, as on a connection that may not read files: that holds nothing back.
    Unasked,
}

/// The folder that the open thread needs and that is gone.
pub struct Missing {
    pub path: String,
    /// The server is being asked again.
    pub checking: bool,
}

impl Main {
    /// None as soon as the folder is back. Until the first answer the run's own word counts.
    #[must_use]
    pub fn missing_folder(&self) -> Option<Missing> {
        let (thread, path, run) = self.said_to_be_gone()?;
        let asked = { self.missing.asked.get(thread) }.filter(|one| one.is_about(path, run));
        if asked.is_some_and(|one| matches!(one.found, Found::There | Found::Unasked)) {
            return None;
        }
        Some(Missing {
            path: path.to_owned(),
            checking: asked.is_none_or(|one| one.going),
        })
    }

    /// The open thread, the folder its latest run did not find, and that run. An error about a
    /// folder that the thread has left since says nothing.
    fn said_to_be_gone(&self) -> Option<(&str, &str, LatestRun)> {
        let row = self.thread_row()?;
        let path = path_of(row.error.as_deref()?)?;
        (path == row.cwd).then_some((&row.id, path, row.run))
    }

    /// Asks once for every failure, and once more on a new connection.
    pub(super) fn follow_missing_folder(&mut self, reconnected: bool) {
        let Some((thread, path, run)) = self.said_to_be_gone() else {
            return;
        };
        let known = { self.missing.asked.get(thread) }.is_some_and(|one| one.is_about(path, run));
        if !known || reconnected {
            self.check_folder();
            // Whether the thread may be moved elsewhere.
            self.ask_what_is_allowed();
        }
    }

    /// "Check again". What was found before stands until the answer.
    pub fn check_folder(&mut self) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        let Some((thread, path, run)) = self.said_to_be_gone() else {
            return;
        };
        let (thread, path) = (thread.to_owned(), path.to_owned());
        let before = { self.missing.asked.get(&thread) }.filter(|one| one.is_about(&path, run));
        let asked = Asked {
            path: path.clone(),
            run,
            going: true,
            found: before.map_or(Found::Unknown, |one| one.found),
        };
        self.missing.asked.insert(thread.clone(), asked);
        let call = Call::read("filesystem.getMetadata", json!({ "paths": [path] }));
        self.call(call, move |main, answer| {
            let Some(asked) = main.missing.asked.get_mut(&thread) else {
                return;
            };
            if !asked.is_about(&path, run) {
                return;
            }
            asked.going = false;
            asked.found = found(&answer);
        });
    }
}

impl Asked {
    fn is_about(&self, path: &str, run: LatestRun) -> bool {
        self.path == path && self.run == run
    }
}

fn found(answer: &Result<serde_json::Value, Refusal>) -> Found {
    match answer {
        Err(_) => Found::Unasked,
        Ok(answer) if answer["entries"][0]["kind"] == "directory" => Found::There,
        Ok(_) => Found::Gone,
    }
}
