//! A project's threads go before the project does (`deleteChildThreads`), each
//! by a `thread.delete` command of its own, so that a failed cascade can be
//! retried.

use std::collections::HashSet;

use talia_contracts::{CommandId, OrchestrationV2CommandThreadDelete, ThreadId, lit};
use talia_contracts_rpc::ProjectMutationProjectDelete;
use talia_kernel::DispatchOptions;
use talia_model::{ClientCommand, Command};
use talia_store::rusqlite::{self, Connection, Row};
use talia_store::{FromRow, Query};

use crate::error::{Defect, Operation, ProjectError};
use crate::log;
use crate::service::Projects;

struct Thread {
    thread_id: String,
    created_at: String,
    archived: bool,
    /// Neither a subagent's, nor a side chat, nor a workflow step: the threads
    /// clients hold and count (`isListedThreadLineage`).
    listed: bool,
}

impl FromRow for Thread {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let lineage: Option<String> = row.get(3)?;
        let lineage: serde_json::Value = lineage
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Ok(Self {
            thread_id: row.get(0)?,
            created_at: row.get(1)?,
            archived: row.get(2)?,
            listed: lineage["relationshipToParent"] != "subagent"
                && lineage["sideChat"] != true
                && lineage["workflowStep"] != true,
        })
    }
}

/// The threads of a project that were not deleted, newest first.
fn threads(conn: &Connection, project_id: &str) -> talia_store::Result<Vec<Thread>> {
    let mut threads: Vec<Thread> = conn.all(
        "SELECT thread_id, created_at, archived_at IS NOT NULL, \
         json_extract(payload_json, '$.lineage') \
         FROM orchestration_v2_projection_threads \
         WHERE project_id = ?1 AND deleted_at IS NULL \
         ORDER BY updated_at, thread_id",
        [project_id],
    )?;
    // The active ones before the archived ones, as upstream concatenates them,
    // then newest first: a source deleted while its fork lives keeps the pages
    // that fork shows.
    threads.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then(a.archived.cmp(&b.archived))
    });
    Ok(threads)
}

impl Projects {
    pub(crate) async fn delete_threads(
        &self,
        input: &ProjectMutationProjectDelete,
    ) -> Result<(), ProjectError> {
        let id = input.project_id.as_str();
        let listing = |error| ProjectError::operation(Operation::ListThreads, id, error);
        let project_id = id.to_owned();
        let threads = self
            .store()
            .read(move |conn| threads(conn, &project_id))
            .await
            .map_err(listing)?;
        if !threads.is_empty() && input.force.flatten() != Some(true) {
            return Err(ProjectError::NotEmpty {
                project_id: id.to_owned(),
            });
        }
        // A thread the client did not list was either counted unloaded at its
        // snapshot or changed since.
        if let (Some(expected), Some(seen)) = (
            input.expected_thread_ids.as_ref().and_then(Option::as_ref),
            input.snapshot_sequence.flatten(),
        ) {
            let expected: HashSet<&str> = expected.iter().map(ThreadId::as_str).collect();
            let unexpected: Vec<String> = threads
                .iter()
                .filter(|thread| {
                    !thread.archived && thread.listed && !expected.contains(&*thread.thread_id)
                })
                .map(|thread| thread.thread_id.clone())
                .collect();
            let latest = self
                .store()
                .read(move |conn| {
                    unexpected
                        .iter()
                        .map(|thread| log::latest_thread_sequence(conn, thread))
                        .try_fold(0, |latest, found| found.map(|found| latest.max(found)))
                })
                .await
                .map_err(listing)?;
            if latest > i64::try_from(seen).unwrap_or(i64::MAX) {
                return Err(ProjectError::Invalid {
                    project_id: id.to_owned(),
                    detail: "The project has new threads since removal was confirmed. Review them \
                             and try again."
                        .to_owned(),
                });
            }
        }
        for thread in threads {
            self.delete_thread(input, &thread.thread_id).await?;
        }
        Ok(())
    }

    async fn delete_thread(
        &self,
        input: &ProjectMutationProjectDelete,
        thread_id: &str,
    ) -> Result<(), ProjectError> {
        let project_id = input.project_id.as_str();
        let failed = |cause: Defect| ProjectError::Operation {
            operation: Operation::DeleteThread,
            project_id: Some(project_id.to_owned()),
            cause,
        };
        // An earlier delete may have taken it along, as a side chat or subagent.
        let (project, thread) = (project_id.to_owned(), thread_id.to_owned());
        let still_there = self
            .store()
            .read(move |conn| threads(conn, &project))
            .await
            .map_err(|error| failed(Defect::of(&error)))?
            .iter()
            .any(|found| found.thread_id == thread);
        if !still_there {
            return Ok(());
        }
        let Some(dispatcher) = self.dispatcher.get() else {
            return Err(failed(Defect::text(
                "Deleting threads is not available on this server yet.",
            )));
        };
        let invalid = |error: talia_contracts::BlankStringError| failed(Defect::of(&error));
        let command = OrchestrationV2CommandThreadDelete {
            r#type: lit::ThreadDelete,
            command_id: CommandId::new(format!(
                "{}:delete-thread:{thread_id}",
                input.command_id
            ))
            .map_err(invalid)?,
            thread_id: ThreadId::new(thread_id).map_err(invalid)?,
            only_if_unused: None,
        };
        dispatcher
            .dispatch(
                Command::from(ClientCommand::ThreadDelete(command)),
                DispatchOptions::default(),
            )
            .await
            .map_err(|error| failed(Defect::of(&error)))?;
        Ok(())
    }
}
