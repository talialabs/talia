//! A restore that ends in the middle.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use talia_checkpoints::{Checkpoints, RestoreFailure};
use talia_model::{Checkpoint, CheckpointScope};
use tokio_util::sync::CancellationToken;

use crate::races::{SCOPE, server};
use crate::support::{Place, Server, env};

/// Two states of a folder: the checkpoint of run 1, and work done after it.
struct Halfway {
    place: Place,
    checkpoints: Checkpoints,
    scope: CheckpointScope,
    checkpoint: Checkpoint,
    /// The folder with the work, nothing of it staged.
    before: Option<String>,
}

/// `git clean` runs `instead` once, when the tracked files are already back.
async fn halfway(instead: &str) -> Halfway {
    let place = Place::with_commit();
    place.sh("repo", "echo 'by the turn' > a.txt; echo new > new.txt");
    let mut captured: Server = server(&place);
    captured.capture("run:1", SCOPE).await.unwrap();
    let checkpoint = captured
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match &event.event.draft.body {
            talia_model::EventBody::CheckpointCaptured(checkpoint) => {
                Some(checkpoint.as_ref().clone())
            }
            _ => None,
        })
        .find(|checkpoint| checkpoint.ordinal_within_scope == 1)
        .unwrap();
    let scope = captured
        .stored
        .0
        .lock()
        .unwrap()
        .checkpoint_scopes
        .remove(0);
    place.sh(
        "repo",
        "echo 'by hand' > a.txt; rm new.txt; echo mine > mine.txt; echo also > b.txt; git add b.txt",
    );
    // A checkpoint keeps contents, not what was staged: as upstream's.
    let before = place.files(&place.repo()).map(|files| {
        files
            .replace("1 A. N... 000000 100644 100644 0000000000000000000000000000000000000000 3856178d9ec0d31c25593fe4c84246ddd33d405b b.txt", "? b.txt")
            .replace("H 100644 3856178d9ec0d31c25593fe4c84246ddd33d405b 0\tb.txt\n", "")
    });

    let git = place.root.join("git");
    let once = place.root.join("once");
    std::fs::write(&once, "").unwrap();
    let once = once.display();
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *\" clean \"*) if [ -e {once} ]; then rm {once}; {instead}; fi;; esac\nexec git \"$@\"\n"
    );
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (env, _) = env();
    Halfway {
        checkpoints: place.checkpoints(&env, Some(git)),
        place,
        scope,
        checkpoint,
        before,
    }
}

impl Halfway {
    fn a_txt(&self) -> String {
        std::fs::read_to_string(self.place.repo().join("a.txt")).unwrap()
    }
}

#[tokio::test]
async fn a_restore_that_fails_leaves_the_folder_as_it_was() {
    let folder = halfway("exit 1").await;
    let done = folder
        .checkpoints
        .restore(&folder.scope, &folder.checkpoint)
        .await;
    assert!(matches!(done.unwrap_err().source, RestoreFailure::Git(_)));
    // Files, index and refs: also the copy it was put back from is gone.
    assert_eq!(folder.place.files(&folder.place.repo()), folder.before);

    // Nothing of the failure is left in the way of the next one.
    folder
        .checkpoints
        .restore(&folder.scope, &folder.checkpoint)
        .await
        .unwrap();
    assert_eq!(folder.a_txt(), "by the turn\n");
    assert!(!folder.place.repo().join("mine.txt").exists());
}

#[tokio::test]
async fn a_cancelled_restore_leaves_the_folder_as_it_was() {
    let folder = Arc::new(halfway("exec sleep 600").await);
    let cancel = CancellationToken::new();
    let restore = tokio::spawn({
        let (folder, cancel) = (folder.clone(), cancel.clone());
        async move {
            let checkpoints = folder.checkpoints.with_cancel(cancel);
            checkpoints.restore(&folder.scope, &folder.checkpoint).await
        }
    });
    while folder.place.root.join("once").exists() {
        tokio::task::yield_now().await;
    }
    assert_eq!(folder.a_txt(), "by the turn\n", "it is not halfway");
    cancel.cancel();
    assert!(restore.await.unwrap().is_err());
    assert_eq!(folder.place.files(&folder.place.repo()), folder.before);
}
