//! What the open rows have asked for: the output of a command is followed while its row is open,
//! the rest of another item is fetched once, and once more when the item ends.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;
use serde_json::value::RawValue;

use super::{Ended, Link};
use crate::output::{Detail, Frame, Tail};
use crate::rpc::{Refusal, RequestId};
use crate::thread::ThreadFold;
use crate::wire::TurnItem;

pub(super) type Published = Arc<HashMap<String, Arc<Detail>>>;

#[derive(Default)]
struct Wanted {
    /// The request under way on the open socket.
    request: Option<RequestId>,
    /// Which state of the item was asked about.
    asked: Option<String>,
    /// The request follows a command.
    follows: bool,
    /// The command has ended and its output is all there.
    done: bool,
    tail: Tail,
    detail: Arc<Detail>,
}

/// By item.
#[derive(Default)]
pub(super) struct Details {
    wanted: HashMap<String, Wanted>,
}

#[derive(Deserialize)]
struct Answered {
    item: Option<TurnItem>,
}

impl Wanted {
    /// What failed is asked for once more.
    fn forget_failure(&mut self) {
        if self.detail.has_failed() && self.request.is_none() {
            self.asked = None;
            self.done = false;
            self.tail = Tail::default();
        }
    }
}

impl Details {
    pub(super) fn published(&self) -> Published {
        let details = self.wanted.iter();
        Arc::new(
            details
                .map(|(item, wanted)| (item.clone(), Arc::clone(&wanted.detail)))
                .collect(),
        )
    }

    /// Of a row that is open already, what failed is asked for again.
    pub(super) fn open(&mut self, item: String) {
        let wanted = self.wanted.entry(item).or_insert_with(|| Wanted {
            detail: Arc::new(Detail::loading()),
            ..Wanted::default()
        });
        wanted.forget_failure();
    }

    /// Forgets a row and returns the request to end.
    pub(super) fn close(&mut self, item: &str) -> Option<RequestId> {
        let wanted = self.wanted.remove(item)?;
        wanted.request.filter(|_| wanted.follows)
    }

    /// Forgets all of them.
    pub(super) fn clear(&mut self) -> Vec<RequestId> {
        let requests = self
            .wanted
            .drain()
            .filter_map(|(_, wanted)| wanted.request.filter(|_| wanted.follows));
        requests.collect()
    }

    /// The socket is gone, and what was under way on it.
    pub(super) fn forget_requests(&mut self) {
        for wanted in self.wanted.values_mut() {
            if wanted.request.take().is_some() && !wanted.follows {
                wanted.asked = None;
            }
            // The next connection may have an answer, where a second try can have one.
            if wanted.detail.may_come() {
                wanted.forget_failure();
            }
        }
    }

    /// Sends what is not under way and not there yet.
    pub(super) async fn ask(&mut self, link: &mut Link, thread: &ThreadFold) -> Result<(), Ended> {
        for (item, wanted) in &mut self.wanted {
            if wanted.request.is_some() {
                continue;
            }
            let Some(what) = thread.fetchable(item) else {
                continue;
            };
            let input = json!({"threadId": thread.id(), "itemId": item});
            if what.command && link.follows_output {
                if !wanted.done {
                    wanted.follows = true;
                    let method = "orchestration.subscribeCommandOutput";
                    wanted.request = Some(link.request(method, &input).await?);
                    wanted.detail = Detail::asking(Some(&wanted.detail));
                }
            } else if what.omitted && wanted.asked.as_ref() != Some(&what.revision) {
                wanted.follows = false;
                wanted.asked = Some(what.revision);
                let method = "orchestration.getTurnItem";
                wanted.request = Some(link.request(method, &input).await?);
                wanted.detail = Detail::asking(Some(&wanted.detail));
            }
        }
        Ok(())
    }

    fn of(&mut self, request: RequestId) -> Option<&mut Wanted> {
        self.wanted
            .values_mut()
            .find(|wanted| wanted.request == Some(request))
    }

    pub(super) fn has(&mut self, request: RequestId) -> bool {
        self.of(request).is_some()
    }

    /// Frames of a command that is followed.
    pub(super) fn frames(&mut self, request: RequestId, values: &[Box<RawValue>]) {
        let Some(wanted) = self.of(request) else {
            return;
        };
        for value in values {
            if let Ok(frame) = serde_json::from_str::<Frame>(value.get()) {
                wanted.detail = Arc::new(wanted.tail.apply(&frame));
            }
        }
    }

    /// The end of a stream, or the answer to a call.
    pub(super) fn ended(
        &mut self,
        request: RequestId,
        result: Result<Option<Box<RawValue>>, Refusal>,
    ) {
        let Some(wanted) = self.of(request) else {
            return;
        };
        wanted.request = None;
        wanted.done = wanted.follows;
        match result {
            Ok(_) if wanted.follows => {
                if wanted.detail.running || wanted.detail.has_failed() {
                    wanted.detail = Arc::new(wanted.detail.ended());
                }
            }
            Ok(value) => {
                let answered =
                    value
                        .ok_or_else(|| "an empty answer".to_owned())
                        .and_then(|value| {
                            serde_json::from_str::<Answered>(value.get())
                                .map_err(|error| error.to_string())
                        });
                wanted.detail = Arc::new(match answered {
                    Ok(answered) => Detail::of(answered.item),
                    Err(error) => Detail::failed(error),
                });
            }
            // What was printed until then stays.
            Err(_) if !wanted.detail.output.text.is_empty() => {}
            Err(refusal) => wanted.detail = Arc::new(Detail::refused(&refusal)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::calls::tests::link;
    use crate::output::Fetch;
    use crate::unloaded::Unloaded;
    use serde_json::Value;

    const WHY: &str = "The database is locked.";

    /// A thread with one thought, of which the server sent the beginning, and one command.
    fn thread() -> ThreadFold {
        let item = |id: &str, kind: &str, more: Value| {
            let mut item = json!({"id": id, "type": kind, "runId": "run", "nodeId": "node",
                "ordinal": 1, "status": "completed"});
            for (key, value) in more.as_object().unwrap() {
                item[key] = value.clone();
            }
            json!({"position": 0, "visibility": "local", "sourceThreadId": "t",
                "sourceItemId": id, "item": item})
        };
        let more = json!({"text": "First the boats…", "textOmitted": true});
        let rows = [
            item("thought", "reasoning", more),
            item("command", "command_execution", json!({"input": "ls"})),
        ];
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1,
            "turnItemsOmitLocalVisible": true, "projection": {
                "runs": [{"id": "run", "status": "completed"}], "turnItems": [],
                "visibleTurnItems": rows}});
        let mut fold = ThreadFold::new("t");
        fold.apply(serde_json::from_value(snapshot).unwrap())
            .unwrap();
        fold
    }

    fn refused() -> Result<Option<Box<RawValue>>, Refusal> {
        Err(Refusal {
            tag: "OrchestrationV2GetThreadProjectionError".to_owned(),
            text: WHY.to_owned(),
        })
    }

    fn says(details: &Details, item: &str) -> (Fetch, bool) {
        let published = details.published();
        (published[item].fetch.clone(), published[item].again)
    }

    async fn asks(details: &mut Details, link: &mut Link, item: &str) -> Option<RequestId> {
        assert!(details.ask(link, &thread()).await.is_ok());
        details.wanted[item].request
    }

    #[tokio::test]
    async fn what_failed_is_asked_for_again_by_retry_and_says_why_until_the_answer() {
        let (mut link, _server) = link().await;
        link.follows_output = true;
        for item in ["thought", "command"] {
            let mut details = Details::default();
            details.open(item.to_owned());
            let first = asks(&mut details, &mut link, item).await.unwrap();
            assert_eq!(says(&details, item), (Fetch::Loading, false));
            details.ended(first, refused());
            let failed = Fetch::Failed(Unloaded {
                why: WHY.to_owned(),
                again: true,
            });
            assert_eq!(says(&details, item), (failed.clone(), false));
            // Not by itself.
            assert_eq!(asks(&mut details, &mut link, item).await, None);

            details.open(item.to_owned());
            let second = asks(&mut details, &mut link, item).await.unwrap();
            assert_ne!(first, second);
            assert_eq!(says(&details, item), (failed.clone(), true));
            // Another press does not ask twice.
            details.open(item.to_owned());
            assert_eq!(asks(&mut details, &mut link, item).await, Some(second));
            details.ended(second, refused());
            assert_eq!(says(&details, item), (failed, false));
        }
        let mut details = Details::default();
        details.open("thought".to_owned());
        let request = asks(&mut details, &mut link, "thought").await.unwrap();
        details.ended(request, refused());
        details.open("thought".to_owned());
        let request = asks(&mut details, &mut link, "thought").await.unwrap();
        let whole = json!({"item": {"id": "thought", "type": "reasoning", "runId": "run",
            "ordinal": 1, "status": "completed", "text": "First the boats, then the nets."}});
        let whole = RawValue::from_string(whole.to_string()).unwrap();
        details.ended(request, Ok(Some(whole)));
        assert_eq!(says(&details, "thought"), (Fetch::Ready, false));
        let text = details.published()["thought"].output.text.clone();
        assert_eq!(text, "First the boats, then the nets.");
    }

    #[tokio::test]
    async fn the_next_connection_asks_for_what_failed_or_was_on_its_way() {
        let (mut link, _server) = link().await;
        link.follows_output = true;
        for item in ["thought", "command"] {
            for fails in [true, false] {
                let mut details = Details::default();
                details.open(item.to_owned());
                let first = asks(&mut details, &mut link, item).await.unwrap();
                if fails {
                    details.ended(first, refused());
                }
                details.forget_requests();
                let second = asks(&mut details, &mut link, item).await;
                assert!(
                    second.is_some_and(|second| second != first),
                    "{item} {fails}"
                );
            }
        }
    }

    /// The server said that it may not be read, or is not there.
    #[tokio::test]
    async fn what_no_second_try_brings_is_not_asked_for_by_the_next_connection() {
        let (mut link, _server) = link().await;
        let mut details = Details::default();
        details.open("thought".to_owned());
        let first = asks(&mut details, &mut link, "thought").await.unwrap();
        let refusal = Refusal {
            tag: "EnvironmentAuthorizationError".to_owned(),
            text: WHY.to_owned(),
        };
        details.ended(first, Err(refusal));
        let failed = Fetch::Failed(Unloaded::for_good(WHY));
        assert_eq!(says(&details, "thought"), (failed, false));
        details.forget_requests();
        assert_eq!(asks(&mut details, &mut link, "thought").await, None);
    }
}
