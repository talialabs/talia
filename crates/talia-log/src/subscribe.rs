//! `EventSink::subscribe`: stored events after a sequence, then live ones.

use std::collections::VecDeque;
use std::sync::Arc;

use futures_util::StreamExt;
use futures_util::stream;
use talia_kernel::{EventStream, SinkError, Subscription, cause};
use talia_model::{StoredEvent, ThreadId};

use crate::Log;
use crate::error::Failure;
use crate::events::{self, Range};
use crate::publish::{Live, Wanted};

/// The page size of upstream's catch-up (`EventSink.ts:catchUp`).
const PAGE: usize = 256;

enum Step {
    /// The high-water mark is still to be read.
    Start { live: Option<Live>, after: i64 },
    Replay {
        live: Option<Live>,
        range: Range,
        buffer: VecDeque<Arc<StoredEvent>>,
        more: bool,
    },
    Live {
        live: Live,
        /// Everything at or below this was replayed.
        floor: i64,
        /// The stored size of the delivered item, still charged.
        held: Option<usize>,
    },
    Done,
}

struct State {
    log: Log,
    wanted: Wanted,
    bounded: bool,
    thread_id: Option<ThreadId>,
    step: Step,
}

impl State {
    fn overflowed(live: Option<&Live>) -> bool {
        live.and_then(|live| live.budget.as_ref())
            .is_some_and(|budget| budget.overflowed())
    }

    async fn next(&mut self) -> Result<Option<Arc<StoredEvent>>, Failure> {
        loop {
            match std::mem::replace(&mut self.step, Step::Done) {
                Step::Done => return Ok(None),
                Step::Start { live, after } => {
                    // Read after the subscriber registered: an event is then
                    // either at or below the mark, or delivered live.
                    let high_water = self.log.high_water().await?;
                    let range = Range {
                        after,
                        through: Some(high_water),
                        thread_id: self.thread_id.clone(),
                        command_id: None,
                        kind: self.wanted.kind,
                    };
                    self.step = Step::Replay {
                        live,
                        range,
                        buffer: VecDeque::new(),
                        more: true,
                    };
                }
                Step::Replay {
                    live,
                    mut range,
                    mut buffer,
                    mut more,
                } => {
                    if Self::overflowed(live.as_ref()) {
                        return Err(Failure::BufferFull);
                    }
                    if let Some(event) = buffer.pop_front() {
                        self.step = Step::Replay {
                            live,
                            range,
                            buffer,
                            more,
                        };
                        return Ok(Some(event));
                    }
                    if !more {
                        if let Some(live) = live {
                            let through = range.through.unwrap_or(0);
                            self.step = Step::Live {
                                live,
                                floor: through.max(range.after),
                                held: None,
                            };
                        }
                        continue;
                    }
                    let page = self
                        .log
                        .page(range.clone(), PAGE, self.bounded)
                        .await?;
                    let last = page.last.unwrap_or(range.after);
                    more = page.rows == PAGE && last < range.through.unwrap_or(i64::MAX);
                    buffer.extend(
                        page.events
                            .into_iter()
                            .filter(|event| self.wanted.matches(event))
                            .map(Arc::new),
                    );
                    range.after = last.max(range.after);
                    self.step = Step::Replay {
                        live,
                        range,
                        buffer,
                        more,
                    };
                }
                Step::Live {
                    mut live,
                    floor,
                    mut held,
                } => {
                    if let (Some(bytes), Some(budget)) = (held.take(), live.budget.as_ref()) {
                        budget.release(bytes);
                    }
                    if Self::overflowed(Some(&live)) {
                        return Err(Failure::BufferFull);
                    }
                    let Some((event, bytes)) = live.receive.recv().await else {
                        if Self::overflowed(Some(&live)) {
                            return Err(Failure::BufferFull);
                        }
                        return Ok(None);
                    };
                    if event.sequence > floor {
                        self.step = Step::Live {
                            live,
                            floor,
                            held: Some(bytes),
                        };
                        return Ok(Some(event));
                    }
                    if let Some(budget) = live.budget.as_ref() {
                        budget.release(bytes);
                    }
                    self.step = Step::Live { live, floor, held };
                }
            }
        }
    }
}

impl Log {
    async fn high_water(&self) -> Result<i64, Failure> {
        self.store()
            .read(|conn| events::latest_sequence(conn, None))
            .await
    }

    async fn page(
        &self,
        range: Range,
        limit: usize,
        skip_unknown: bool,
    ) -> Result<events::Page, Failure> {
        self.store()
            .read(move |conn| events::read(conn, &range, limit, skip_unknown))
            .await
    }

    pub(crate) fn stream(&self, subscription: Subscription) -> EventStream {
        let wanted = Wanted {
            thread_id: subscription.thread_id.clone(),
            kind: subscription.kind,
            filter: subscription.filter,
        };
        let bounded = subscription.bounded;
        let after = subscription.after_sequence;
        let step = match subscription.through_sequence {
            Some(through) => Step::Replay {
                live: None,
                range: Range {
                    after,
                    through: Some(through),
                    thread_id: subscription.thread_id.clone(),
                    command_id: None,
                    kind: subscription.kind,
                },
                buffer: VecDeque::new(),
                more: true,
            },
            // Registered now, not at the first poll, so nothing committed in
            // between is missed.
            None => Step::Start {
                live: Some(self.publisher().register(wanted.clone(), bounded)),
                after,
            },
        };
        let state = State {
            log: self.clone(),
            wanted,
            bounded,
            thread_id: subscription.thread_id,
            step,
        };
        stream::unfold(state, |mut state| async move {
            let item = match state.next().await {
                Ok(event) => Ok(event?),
                Err(error) => {
                    state.step = Step::Done;
                    Err(SinkError::Stream {
                        thread_id: state.thread_id.clone(),
                        cause: Some(cause(error)),
                    })
                }
            };
            Some((item, state))
        })
        .boxed()
    }
}
