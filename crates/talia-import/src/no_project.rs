//! "No project" of the copy. The other server knows it by its folder, `scratch`
//! below its home. A server on the copy has a folder of its own: it would take
//! the copied one for any other project, and make a second "No project".

use std::path::Path;

use serde_json::{Value, json};
use talia_store::rusqlite::params;
use talia_store::{Store, WriteTx};

/// The project moves to the folder of the server that will use the copy. Its
/// threads stay in the folders they have, also those that work in the
/// project's own.
pub(crate) async fn take_over(
    store: &Store,
    source: &Path,
    target: &Path,
) -> Result<(), talia_store::Error> {
    let (old, new) = (source.join("scratch"), target.join("scratch"));
    store.write(move |tx| rows(tx, &old, &new)).await
}

fn rows(tx: &mut WriteTx<'_>, old: &Path, new: &Path) -> Result<(), talia_store::Error> {
    let active: Vec<(String, String)> = {
        let mut statement = tx.prepare(
            "SELECT project_id, workspace_root FROM projection_projects WHERE deleted_at IS NULL",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    // The app may have been started with a home that is a link.
    let is = |root: &str, folder: &Path| {
        Path::new(root) == folder
            || std::fs::canonicalize(root)
                .is_ok_and(|root| std::fs::canonicalize(folder).is_ok_and(|folder| root == folder))
    };
    if active.iter().any(|(_, root)| is(root, new)) {
        return Ok(());
    }
    let Some((id, root)) = active.iter().find(|(_, root)| is(root, old)) else {
        return Ok(());
    };
    tx.execute(
        "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.worktreePath', ?2)
         WHERE project_id = ?1 AND json_valid(payload_json)
           AND payload_json ->> '$.worktreePath' IS NULL",
        params![id, root],
    )?;
    tx.execute(
        "UPDATE projection_threads SET worktree_path = ?2
         WHERE project_id = ?1 AND trim(coalesce(worktree_path, '')) = ''",
        params![id, root],
    )?;
    // Files are written and changes shown only in folders that belong to a
    // project, so the old one goes on being this project's. What the server found
    // in it by itself is not in the new one; what was added stays.
    let stored: String = tx.query_row(
        "SELECT tracked_folders_json FROM projection_projects WHERE project_id = ?1",
        [id],
        |row| row.get(0),
    )?;
    let mut tracked: Vec<Value> = talia_json::from_str(&stored).unwrap_or_default();
    tracked.retain(|folder| folder["discovered"] != true && folder["path"] != root.as_str());
    tracked.push(json!({"path": root, "name": "scratch"}));
    tx.execute(
        "UPDATE projection_projects SET workspace_root = ?2, tracked_folders_json = ?3
         WHERE project_id = ?1",
        params![id, new.to_string_lossy(), json!(tracked).to_string()],
    )?;
    Ok(())
}
