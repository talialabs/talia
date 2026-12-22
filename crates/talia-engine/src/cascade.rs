//! The threads that archive, unarchive and delete take along
//! (`liveSideChatIds` and `liveDeletionCascadeIds`, `Orchestrator.ts:2282-2327`).

use talia_contracts::OrchestrationV2ContextTransferType as TransferType;
use talia_kernel::{DispatchError, ReadError, Reads, RecordFilter};
use talia_model::*;

use crate::locks::{find, projection};
use crate::policy::{self, set};

/// Read under the lock of the command's own thread, parents before their
/// children. Empty for every other command. The decision gets them as
/// [`talia_kernel::Decide::cascade`].
pub async fn cascade(command: &Command, reads: &dyn Reads) -> Result<Vec<ThreadId>, DispatchError> {
    let thread_id = command.thread_id();
    match policy::client(command) {
        Some(ClientCommand::ThreadArchive(_) | ClientCommand::ThreadUnarchive(_)) => {
            side_chats(thread_id, reads).await
        }
        Some(ClientCommand::ThreadDelete(_)) => deleted_with(thread_id, reads).await,
        _ => Ok(Vec::new()),
    }
}

async fn side_chats(
    thread_id: &ThreadId,
    reads: &dyn Reads,
) -> Result<Vec<ThreadId>, DispatchError> {
    let records = reads
        .thread_records(
            thread_id,
            &[RecordField::ContextTransfers],
            RecordFilter::default(),
        )
        .await;
    let transfers = match records {
        Ok(records) => records.context_transfers,
        // The decision reports it.
        Err(ReadError::NotFound(_)) => Vec::new(),
        Err(error) => return Err(projection(thread_id, error)),
    };
    let mut found = Vec::new();
    for transfer in transfers {
        if transfer.r#type != TransferType::Fork || transfer.source_thread_id != *thread_id {
            continue;
        }
        let child = find(reads, &transfer.target_thread_id).await?;
        if let Some(child) = child
            && set(&child.lineage.side_chat) == Some(&true)
            && child.deleted_at.is_none()
            // Its lock is taken once.
            && !found.contains(&child.id)
        {
            found.push(child.id);
        }
    }
    Ok(found)
}

/// Its side chats and the subagents working for it, nested ones too. Found by
/// lineage, not by the parent's subagent records, which a provider can report
/// after the child.
async fn deleted_with(
    thread_id: &ThreadId,
    reads: &dyn Reads,
) -> Result<Vec<ThreadId>, DispatchError> {
    let mut queue = vec![thread_id.clone()];
    queue.extend(side_chats(thread_id, reads).await?);
    let nested = reads.live_nested_threads(thread_id).await;
    let nested = nested.map_err(|error| projection(thread_id, error))?;
    let mut index = 0;
    while let Some(parent) = queue.get(index).cloned() {
        for (child, its_parent) in &nested {
            if *its_parent == parent && !queue.contains(child) {
                queue.push(child.clone());
            }
        }
        index += 1;
    }
    queue.remove(0);
    Ok(queue)
}
