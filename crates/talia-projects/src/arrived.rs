//! Projects whose rows an import wrote (`talia-import`): each gets an event in
//! the log, from which the clients hear of it.

use serde_json::json;
use talia_store::rusqlite::params;

use crate::log::{self, NewEvent};
use crate::rows;
use crate::service::Projects;

impl Projects {
    pub(crate) async fn arrived(&self, ids: Vec<String>) -> talia_store::Result<()> {
        let env = self.env();
        let at = env.now().to_string();
        let ids: Vec<(String, String)> = { ids.into_iter() }
            .map(|id| (id, env.event_id().to_string()))
            .collect();
        let committed = self.committed.clone();
        let written = self.store().write(move |tx| {
            let mut found = Vec::new();
            let mut last = None;
            for (id, event_id) in ids {
                let Some(row) = rows::get(tx, &id)? else {
                    continue;
                };
                let is_known: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM orchestration_events
                     WHERE aggregate_kind = 'project' AND stream_id = ?1)",
                    params![id],
                    |row| row.get(0),
                )?;
                let payload = json!({
                    "projectId": id,
                    "title": row.title,
                    "workspaceRoot": row.workspace_root,
                    "updatedAt": row.updated_at,
                });
                last = Some(log::append(
                    tx,
                    &NewEvent {
                        event_id: &event_id,
                        project_id: &id,
                        event_type: match is_known {
                            true => "project.meta-updated",
                            false => "project.created",
                        },
                        occurred_at: &at,
                        command_id: &format!("server:import:{event_id}"),
                        payload_json: &payload.to_string(),
                    },
                )?);
                found.push(row);
            }
            if let Some(last) = last {
                tx.after_commit(move || {
                    committed.send_replace(last);
                });
            }
            Ok::<_, talia_store::Error>(found)
        });
        // The repositories in their folders, as for a project that is made here.
        for row in written.await? {
            self.sync_folders_later(&row);
        }
        Ok(())
    }
}
