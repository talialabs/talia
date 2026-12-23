//! A thread that was imported goes on in the server it came from too, with the
//! same names for its checkpoints in the same repository.

use std::path::Path;
use std::sync::Arc;

use talia_kernel::testing::id;
use talia_kernel::{BaselineInput, CheckpointScopes, ImportedWork};
use talia_model::{Checkpoint, EventBody, ThreadId};

use crate::races::{SCOPE, server};
use crate::support::{Place, Server};

/// Everything is shared.
pub struct All;

impl ImportedWork for All {
    fn has_thread(&self, _: &ThreadId) -> bool {
        true
    }

    fn has_native_session(&self, _: &str) -> bool {
        true
    }

    fn has_folder(&self, _: &Path) -> bool {
        true
    }
}

fn refs(place: &Place) -> Vec<String> {
    let list = "git for-each-ref --format='%(objectname) %(refname)' > ../refs";
    place.sh("repo", list);
    let refs = std::fs::read_to_string(place.root.join("refs")).unwrap();
    refs.lines().map(str::to_owned).collect()
}

async fn captured(server: &mut Server) -> Checkpoint {
    server.capture("run:1", SCOPE).await.unwrap();
    let events = server.sink.events();
    let mut made = events
        .iter()
        .filter_map(|event| match &event.event.draft.body {
            EventBody::CheckpointCaptured(made) => Some(made.as_ref().clone()),
            _ => None,
        });
    made.find(|made| made.ordinal_within_scope == 1).unwrap()
}

#[tokio::test]
async fn the_checkpoints_of_the_other_server_stay_as_they_are() {
    let place = Place::with_commit();
    let mut other = server(&place);
    place.sh("repo", "echo theirs > a.txt");
    let theirs = captured(&mut other).await;
    let before = refs(&place);

    let mut here = server(&place);
    here.checkpoints = here.checkpoints.with_imported(Some(Arc::new(All)));
    let scope = {
        let records = here.stored.0.lock().unwrap();
        records.checkpoint_scopes[0].clone()
    };
    let baseline = BaselineInput {
        scope: scope.clone(),
        ordinal_within_scope: 1,
        source_ordinal_within_scope: None,
        project_id: id("project:p"),
        worktree_path: None,
    };
    here.checkpoints.capture_baseline(baseline).await.unwrap();
    // The same turn went another way here.
    place.sh("repo", "echo ours > a.txt");
    let ours = captured(&mut here).await;
    let after = refs(&place);
    assert!(before.iter().all(|name| after.contains(name)));
    assert_eq!(ours.id, theirs.id);
    assert_ne!(ours.r#ref, theirs.r#ref);

    // Both can be gone back to.
    let a_txt = || std::fs::read_to_string(place.repo().join("a.txt")).unwrap();
    here.checkpoints
        .restore("command:1", &scope, &theirs, &[])
        .await
        .unwrap();
    assert_eq!(a_txt(), "theirs\n");
    here.checkpoints
        .restore("command:2", &scope, &ours, &[])
        .await
        .unwrap();

    // Only this server's go with a rewind.
    let stale = [theirs, ours.clone()];
    here.checkpoints
        .delete_stale_refs(&scope, &stale)
        .await
        .unwrap();
    let left = refs(&place);
    assert!(before.iter().all(|name| left.contains(name)));
    let gone = serde_json::to_value(&ours.r#ref).unwrap();
    assert!(
        !left
            .iter()
            .any(|name| name.ends_with(gone.as_str().unwrap()))
    );
}
