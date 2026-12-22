//! `thread.visit` (`Orchestrator.ts:5012-5068`).

use talia_contracts::OrchestrationV2CommandThreadVisit as ThreadVisitCommand;
use talia_kernel::{Decide, DispatchError};
use talia_model::{Command, EventBody, EventDraft, ThreadVisit, Timestamp};

use crate::helpers::{load_thread, parse_time, refuse, value};
use crate::opens::record_open;

pub(crate) async fn visit(
    cx: &mut Decide<'_>,
    command: &Command,
    visit: &ThreadVisitCommand,
) -> Result<(), DispatchError> {
    let thread = load_thread(cx, &visit.thread_id).await?;
    if thread.deleted_at.is_some() {
        return Err(refuse(
            cx,
            command,
            format!("Thread {} is deleted.", visit.thread_id),
        ));
    }
    let Some(visited_at) = parse_time(&visit.visited_at) else {
        return Err(refuse(
            cx,
            command,
            format!(
                "Thread {} visit time {} is not a valid timestamp.",
                visit.thread_id, visit.visited_at
            ),
        ));
    };
    let moves_forward = thread.last_visited_at.is_none_or(|last| visited_at > last);
    let now: Timestamp = cx.now();
    // Opens are timed by the server clock so devices with skewed clocks agree.
    let opens = (value(&visit.opened) == Some(&true)).then(|| {
        record_open(
            value(&thread.opens),
            now.epoch_millis(),
            value(&visit.search_query).map(String::as_str),
        )
    });
    if !moves_forward && opens.is_none() {
        return Ok(());
    }
    // Viewing changes read state only: the event carries no copy of the thread.
    let payload = ThreadVisit {
        last_visited_at: if moves_forward {
            Some(visited_at)
        } else {
            thread.last_visited_at
        },
        opens: opens.map(Some),
    };
    cx.emit(
        EventDraft::new(
            visit.thread_id.clone(),
            now,
            EventBody::ThreadVisitRecorded(Box::new(payload)),
        )
        .instance(thread.provider_instance_id.clone()),
    );
    Ok(())
}
