//! What `git.runStackedAction` tells while it runs (`applyVcsActionProgressEvent`), and how long
//! that has been.

use serde_json::Value;

use super::{Stacked, refusal_words};
use crate::rpc::Refusal;
use crate::time::Millis;

/// What an action that succeeded says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub title: String,
    pub description: Option<String>,
    /// A commit was made.
    pub committed: bool,
    /// The branch the action made and moved to.
    pub branch: Option<String>,
    /// A pull request was opened.
    pub opened_request: bool,
    /// What the server offers to do next (`toast.cta`).
    pub next: Option<Next>,
}

/// The button of a result: its words and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    OpenRequest { label: String, url: String },
    Run { label: String, action: Stacked },
}

fn next(cta: &Value) -> Option<Next> {
    let label = cta["label"].as_str()?.to_owned();
    match cta["kind"].as_str()? {
        "open_pr" => {
            let url = cta["url"].as_str()?.to_owned();
            Some(Next::OpenRequest { label, url })
        }
        "run_action" => {
            let action = Stacked::read(cta["action"]["kind"].as_str()?)?;
            Some(Next::Run { label, action })
        }
        _ => None,
    }
}

/// How far a running action is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Of the phase that runs, as the server words it.
    phase: Option<String>,
    hook: Option<String>,
    /// The last line a hook printed.
    pub output: Option<String>,
    /// When the phase or the hook began. None until [`Progress::stamp`].
    pub since: Option<Millis>,
    /// The result, once the server has said it.
    pub done: Option<Done>,
    /// What the server said failed.
    failed: Option<String>,
    /// A branch was made before something failed.
    pub created_branch: Option<String>,
}

impl Progress {
    /// What the row says.
    #[must_use]
    pub fn status(&self) -> String {
        match (&self.hook, &self.phase) {
            (Some(hook), _) => format!("Running {hook}..."),
            (None, Some(phase)) => phase.clone(),
            (None, None) => "Starting source control action...".to_owned(),
        }
    }

    pub fn hear(&mut self, event: &Value) {
        let text = |name: &str| event[name].as_str().map(str::to_owned);
        match event["kind"].as_str() {
            Some("phase_started") => {
                self.phase = text("label");
                self.hook = None;
                self.output = None;
                self.since = None;
                self.created_branch = text("createdBranch").or(self.created_branch.take());
            }
            Some("hook_started") => {
                self.hook = text("hookName");
                self.output = None;
                self.since = None;
            }
            Some("hook_output") => self.output = text("text"),
            Some("hook_finished") => {
                self.hook = None;
                self.output = None;
                self.since = None;
            }
            Some("action_failed") => {
                self.failed = text("message");
                self.created_branch = text("createdBranch").or(self.created_branch.take());
            }
            Some("action_finished") => {
                let result = &event["result"];
                let words = |value: &Value| value.as_str().map(str::to_owned);
                let branch = &result["branch"];
                self.done = Some(Done {
                    title: words(&result["toast"]["title"]).unwrap_or_else(|| "Done".to_owned()),
                    description: words(&result["toast"]["description"]),
                    committed: result["commit"]["status"] == "created",
                    branch: (branch["status"] == "created")
                        .then(|| words(&branch["name"]))
                        .flatten(),
                    opened_request: result["pr"]["status"] == "created",
                    next: next(&result["toast"]["cta"]),
                });
            }
            _ => {}
        }
    }

    /// Notes when what the row says began.
    pub fn stamp(&mut self, now: Millis) {
        self.since.get_or_insert(now);
    }
}

/// What the notice says of an action that did not finish. `refusal` is what the stream ended with.
#[must_use]
pub fn failure_words(progress: &Progress, refusal: Option<&Refusal>) -> String {
    match refusal {
        // Git's own words are shorter than the server's sentence about them.
        Some(refusal) if refusal.tag == "GitCommandError" => refusal_words(refusal),
        _ => match (&progress.failed, refusal) {
            (Some(message), _) => message.clone(),
            (None, Some(refusal)) => refusal_words(refusal),
            (None, None) => "Source control action ended without a terminal result.".to_owned(),
        },
    }
}

/// `12s`, `2m 5s` (`formatGitActionElapsed`).
#[must_use]
pub fn elapsed(since: Millis, now: Millis) -> String {
    let seconds = (now - since).max(0) / 1_000;
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {}s", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_events_say_what_runs() {
        let mut progress = Progress::default();
        assert_eq!(progress.status(), "Starting source control action...");
        progress.hear(&json!({"kind": "action_started", "phases": ["commit"]}));
        progress
            .hear(&json!({"kind": "phase_started", "phase": "commit", "label": "Committing..."}));
        progress.stamp(5_000);
        progress.stamp(9_000);
        assert_eq!(
            (progress.status().as_str(), progress.since),
            ("Committing...", Some(5_000))
        );
        progress.hear(&json!({"kind": "hook_started", "hookName": "pre-commit"}));
        progress.hear(&json!({"kind": "hook_output", "hookName": "pre-commit", "text": "ok 3"}));
        assert_eq!(progress.status(), "Running pre-commit...");
        assert_eq!(progress.output.as_deref(), Some("ok 3"));
        assert_eq!(progress.since, None);
        progress.hear(&json!({"kind": "hook_finished", "hookName": "pre-commit"}));
        assert_eq!(
            (progress.status().as_str(), progress.output.clone()),
            ("Committing...", None)
        );
        progress.hear(&json!({"kind": "action_finished", "result": {
            "commit": {"status": "created"}, "branch": {"status": "skipped_not_requested"},
            "toast": {"title": "Committed abc1234", "description": "Light the lamp", "cta": {"kind": "none"}},
        }}));
        let done = progress.done.unwrap();
        assert_eq!(done.next, None);
        let push = json!({"kind": "run_action", "label": "Push", "action": {"kind": "push"}});
        assert_eq!(
            next(&push),
            Some(Next::Run {
                label: "Push".into(),
                action: Stacked::Push
            })
        );
        let open = json!({"kind": "open_pr", "label": "View PR", "url": "https://x.test/1"});
        assert_eq!(
            next(&open),
            Some(Next::OpenRequest {
                label: "View PR".into(),
                url: "https://x.test/1".into()
            })
        );
        assert_eq!(done.title, "Committed abc1234");
        assert!(done.committed && done.branch.is_none());
    }

    #[test]
    fn a_failure_says_what_the_server_said() {
        let mut progress = Progress::default();
        progress.hear(&json!({"kind": "action_failed", "phase": "commit", "message": "Git manager failed in x: no."}));
        let manager = Refusal {
            tag: "GitManagerError".into(),
            text: "{}".into(),
        };
        assert_eq!(
            failure_words(&progress, Some(&manager)),
            "Git manager failed in x: no."
        );
        let git = Refusal {
            tag: "GitCommandError".into(),
            text: r#"{"detail":"A hook said no."}"#.into(),
        };
        assert_eq!(failure_words(&progress, Some(&git)), "A hook said no.");
        let lost = Refusal {
            tag: crate::NOT_REACHED.into(),
            text: "The connection broke before the server answered.".into(),
        };
        assert_eq!(failure_words(&Progress::default(), Some(&lost)), lost.text);
        assert_eq!(elapsed(0, 999), "0s");
        assert_eq!(elapsed(1_000, 126_000), "2m 5s");
    }
}
