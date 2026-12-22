//! `thread.tool-overrides.set`: the thread's own switches of its MCP servers
//! and skills. A session's tools are fixed when it opens, so a change ends the
//! thread's sessions, and waits until nothing runs.

use talia_contracts::ThreadToolOverrides;
use talia_kernel::{Decide, DispatchError};
use talia_model::{Command, RecordField};

use crate::helpers::refuse;

/// `threadToolOverridesEqual`: the order does not count, and no switches read
/// like an empty list of them.
pub(crate) fn same_switches(
    before: Option<&ThreadToolOverrides>,
    after: &ThreadToolOverrides,
) -> bool {
    let servers = |overrides: &ThreadToolOverrides| overrides.mcp_servers.clone();
    let skills = |overrides: &ThreadToolOverrides| overrides.skills.clone();
    before.and_then(servers).unwrap_or_default() == servers(after).unwrap_or_default()
        && before.and_then(skills).unwrap_or_default() == skills(after).unwrap_or_default()
}

pub(crate) async fn refuse_unfinished_work(
    cx: &Decide<'_>,
    command: &Command,
) -> Result<(), DispatchError> {
    let records = cx
        .records(
            command.thread_id(),
            &[RecordField::Runs, RecordField::RuntimeRequests],
            Default::default(),
        )
        .await?;
    if talia_rules::thread_has_unfinished_work(&records.runs, &records.runtime_requests) {
        return Err(refuse(
            cx,
            command,
            "Tools can change once the thread's current work finishes.",
        ));
    }
    Ok(())
}
