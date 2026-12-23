//! The writes of the pages on a TanStack Source pull request: a comment, an
//! answer in a thread and resolving one. Each change is one request that is not
//! sent again, whatever answers it.

use futures_util::future::join;
use serde_json::{Value, json};

use crate::act::Refused;
use crate::hosted::Api;
use crate::list::{Listing, Repository};
use crate::tanstack::{Client, unavailable, unclear};
use crate::tanstack_json::Pull;

/// What TanStack Source can be told to do with a pull request.
pub(crate) const ACTIONS: [&str; 0] = [];

/// What the pages offer for a TanStack Source pull request.
pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": [],
        "updateMethods": [],
        "search": true,
        "stacks": true,
        // A merge lands every layer below it on its own.
        "stackActions": false,
        "reactions": false,
        "labels": false,
        "review": {
            "inlineComment": false,
            "rangeComment": false,
            "reply": true,
            "resolve": true,
            "verdicts": [],
        },
        "reviewers": { "request": false, "listCandidates": false },
        "edit": { "changeRequest": false, "comment": false },
    })
}

/// What the viewer may do.
pub(crate) fn viewer_permissions(pull: &Pull) -> Value {
    json!({
        "actions": ACTIONS,
        "comment": pull.locked != Some(true),
        "resolve": true,
        "verdicts": [],
        "requestReviewers": false,
        "labels": false,
        "editChangeRequest": false,
        "updateMethods": [],
    })
}

/// A thread's id, which goes into an address and a body.
fn thread_number(input: &Value) -> Option<u64> {
    let id = input["threadId"].as_str()?;
    let digits = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| id.parse().ok())?
}

/// The pull request a write is for.
struct Written<'a> {
    client: Client<'a>,
    number: u64,
    operation: &'a str,
}

impl Written<'_> {
    async fn send(&self, method: &'static str, path: String, body: Value) -> Result<(), Refused> {
        let sent = self.client.send(method, &path, &body).await;
        sent.map_err(|mut error| {
            if let Some(said) = unclear(&error) {
                said.clone_into(&mut error.detail);
            }
            Refused(unavailable(&error, self.operation))
        })
    }

    fn thread(&self, input: &Value) -> Result<u64, Refused> {
        thread_number(input).ok_or_else(|| {
            Refused::say(self.operation, "TanStack Source thread ids are numbers.")
        })
    }

    async fn run(&self, input: &Value, pull: &Pull) -> Result<(), Refused> {
        let failed = |error| Refused(unavailable(&error, self.operation));
        let base = self.client.base().map_err(failed)?;
        let number = self.number;
        let locked = pull.locked == Some(true);
        let body = input["body"].as_str().unwrap_or_default();
        match self.operation {
            "comment" if locked => Err(Refused::say(
                self.operation,
                "You need write access on this repository to comment on a change request.",
            )),
            "comment" => {
                let path = format!("{base}/issues/{number}/comments");
                self.send("POST", path, json!({ "body": body })).await
            }
            "replyToThread" if locked => Err(Refused::say(
                self.operation,
                "You need write access on this repository to reply to a review conversation.",
            )),
            "replyToThread" => {
                let thread = self.thread(input)?;
                let path = format!("{base}/pulls/{number}/comments");
                let said = json!({ "replyTo": thread, "body": body });
                self.send("POST", path, said).await
            }
            _ => {
                let thread = self.thread(input)?;
                let path = format!("{base}/pulls/{number}/threads/{thread}");
                let resolved = json!({ "resolved": input["resolved"] == true });
                self.send("PUT", path, resolved).await
            }
        }
    }
}

impl Listing {
    pub(crate) async fn tanstack_act(
        &self,
        method: &str,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let refuse = |detail: String| Err(Refused::say(method, detail).0);
        match method {
            "comment" | "replyToThread" | "setThreadResolution" => {}
            "runAction" => {
                let action = input["action"].as_str().unwrap_or_default();
                return refuse(format!("This host cannot {action} a change request."));
            }
            "setReaction" => return refuse("This host has no reactions.".to_owned()),
            _ => return refuse("This action is not supported.".to_owned()),
        }
        let number = input["number"].as_u64().unwrap_or_default();
        let written = Written {
            client: Client {
                api,
                host: &repository.host,
                repository: &repository.name,
            },
            number,
            operation: method,
        };
        // Whether it may be written to is asked before each write: a pull
        // request can be locked while its page is open.
        let (pull, viewer) = join(
            written.client.pull(number),
            self.tanstack_viewer(api, &repository.host),
        )
        .await;
        let failed = |error| unavailable(&error, method);
        let pull = pull.map_err(failed)?;
        viewer.map_err(failed)?;
        let done = written.run(input, &pull).await;
        done.map_err(|refused| refused.0)
    }
}
