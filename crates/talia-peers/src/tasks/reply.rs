//! What a run there came to: its last reply, read whole however long it is
//! (`lastReply`).

use serde_json::{Value, json};
use talia_kernel::AgentToolFailure;
use talia_rules::with_model_note;

use super::{Parent, RUNS, RemoteChild, Tasks};

const PAGE: i64 = 100;
const CHARS: u64 = 20_000;

/// The last reply, and the model that gave it.
pub(super) struct Reply {
    pub text: Option<String>,
    pub model: Option<String>,
}

/// The run whose reply is wanted.
#[derive(Clone, Copy)]
pub(super) struct Wanted<'a> {
    /// `None` takes the last reply of any run.
    pub run: Option<&'a str>,
    /// A failed run prefers its error over an earlier reply.
    pub failed: bool,
    /// The last page has the answer of a run that completed, most likely.
    pub probe_end: bool,
}

impl Wanted<'_> {
    fn last(&self, page: &Value, kind: &str) -> Option<Value> {
        let items = page["items"].as_array()?;
        let is_it =
            |item: &&Value| item["type"] == kind && self.run.is_none_or(|run| item["runId"] == run);
        items.iter().rev().find(is_it).cloned()
    }
}

/// Where the text goes on, if it was cut.
fn rest_of(item: &Value) -> Option<u64> {
    let is_cut = item["textTruncated"] == true;
    item["nextTextOffset"].as_u64().filter(|_| is_cut)
}

impl Tasks {
    async fn read_there(
        &self,
        parent: &Parent<'_>,
        remote: &RemoteChild,
        mut arguments: Value,
    ) -> Result<Value, AgentToolFailure> {
        arguments["threadId"] = json!(remote.thread_id);
        self.call(parent, remote, "t3_thread_read", arguments, None)
            .await
    }

    pub(super) async fn last_reply(
        &self,
        parent: &Parent<'_>,
        remote: &RemoteChild,
        wanted: Wanted<'_>,
    ) -> Result<Reply, AgentToolFailure> {
        let (mut reply, mut error, mut run) = (None, None, None);
        // A linked environment reads newest first without a position, so this
        // goes forward, from after the message that began the thread. No reply
        // comes before it, and older ones refuse -1.
        let mut after = 0;
        let mut remaining = 0;
        let mut may_probe = wanted.probe_end && !wanted.failed;
        loop {
            // The first page of a failed run and the last one, most likely, are
            // read whole. A result in between takes another read.
            let is_between = wanted.failed && remaining > PAGE;
            let page = json!({
                "view": if wanted.failed { "activity" } else { "messages" },
                "limit": PAGE,
                "runLimit": RUNS,
                "maxCharsPerItem": if is_between { 1 } else { CHARS },
                "afterPosition": after,
            });
            let page = self.read_there(parent, remote, page).await?;
            if run.is_none() {
                let runs = page["recentRuns"].as_array();
                let is_it = |row: &&Value| wanted.run.is_some_and(|run| row["runId"] == run);
                run = runs.and_then(|runs| runs.iter().find(is_it).cloned());
            }
            reply = wanted.last(&page, "assistant_message").or(reply);
            if wanted.failed {
                error = wanted.last(&page, "error").or(error);
            }
            let next = page["nextPosition"].as_i64();
            let Some(next) = next.filter(|_| page["hasMore"] == true) else {
                break;
            };
            let count = page["thread"]["itemCount"].as_i64().unwrap_or(0);
            if std::mem::take(&mut may_probe) {
                let end = (count - 1).div_euclid(PAGE) * PAGE - 1;
                if end > next {
                    let page = json!({
                        "view": "messages",
                        "limit": PAGE,
                        "maxCharsPerItem": CHARS,
                        "afterPosition": end,
                    });
                    let page = self.read_there(parent, remote, page).await?;
                    let last = wanted.last(&page, "assistant_message");
                    if page["hasMore"] != true && last.is_some() {
                        reply = last;
                        break;
                    }
                }
            }
            after = next;
            remaining = count - after - 1;
        }
        let model = run.as_ref().and_then(|run| run["executedModel"].as_str());
        let model = model.map(str::to_owned);
        let Some(reply) = error.or(reply) else {
            return Ok(Reply { text: None, model });
        };
        let mut text = reply["text"].as_str().unwrap_or_default().to_owned();
        let mut offset = rest_of(&reply);
        while let Some(from) = offset {
            let rest = json!({
                "itemId": reply["itemId"],
                "textOffset": from,
                "maxCharsPerItem": CHARS,
                "runLimit": 1,
            });
            let rest = self.read_there(parent, remote, rest).await?;
            let Some(part) = rest["items"].get(0) else {
                break;
            };
            text.push_str(part["text"].as_str().unwrap_or_default());
            offset = rest_of(part);
        }
        if let Some(run) = &run {
            let asked = run["model"].as_str().unwrap_or_default();
            text = with_model_note(text, asked, model.as_deref());
        }
        Ok(Reply {
            text: Some(text),
            model,
        })
    }
}
