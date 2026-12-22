//! What the open rows have asked for: the output of a command is followed while its row is open,
//! the rest of another item is fetched once, and once more when the item ends.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;
use serde_json::value::RawValue;

use super::{Ended, Link};
use crate::output::{Detail, Fetch, Frame, Tail};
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

impl Details {
    pub(super) fn published(&self) -> Published {
        let details = self.wanted.iter();
        Arc::new(
            details
                .map(|(item, wanted)| (item.clone(), Arc::clone(&wanted.detail)))
                .collect(),
        )
    }

    pub(super) fn open(&mut self, item: String) {
        self.wanted.entry(item).or_insert_with(|| Wanted {
            detail: Arc::new(Detail::loading()),
            ..Wanted::default()
        });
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
                }
            } else if what.omitted && wanted.asked.as_ref() != Some(&what.revision) {
                wanted.follows = false;
                wanted.asked = Some(what.revision);
                let method = "orchestration.getTurnItem";
                wanted.request = Some(link.request(method, &input).await?);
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
        let failed = |reason: String| Detail {
            fetch: Fetch::Failed(reason),
            ..Detail::default()
        };
        match result {
            Ok(_) if wanted.follows => {
                if wanted.detail.running {
                    let mut detail = (*wanted.detail).clone();
                    detail.running = false;
                    wanted.detail = Arc::new(detail);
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
                    Err(error) => failed(error),
                });
            }
            // What was printed until then stays.
            Err(_) if !wanted.detail.output.text.is_empty() => {}
            Err(refusal) => wanted.detail = Arc::new(failed(refusal.text)),
        }
    }
}
