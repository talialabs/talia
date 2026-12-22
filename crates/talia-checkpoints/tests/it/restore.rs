//! A restore that ends in the middle.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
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

/// The checkpoint of run 1, with the folder as it is now.
async fn captured(place: &Place) -> (CheckpointScope, Checkpoint) {
    let mut captured: Server = server(place);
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
    (scope, checkpoint)
}

/// A git that is `script` before it is git.
pub fn git_that(place: &Place, script: &str) -> PathBuf {
    let git = place.root.join("git");
    std::fs::write(&git, format!("#!/bin/sh\n{script}\nexec git \"$@\"\n")).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    git
}

/// `git clean` runs `instead` once, when the tracked files are already back.
async fn halfway(instead: &str) -> Halfway {
    let place = Place::with_commit();
    place.sh("repo", "echo 'by the turn' > a.txt; echo new > new.txt");
    let (scope, checkpoint) = captured(&place).await;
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

    let once = place.root.join("once");
    std::fs::write(&once, "").unwrap();
    let once = once.display();
    let script = format!(
        "case \" $* \" in *\" clean \"*) if [ -e {once} ]; then rm {once}; {instead}; fi;; esac"
    );
    let git = git_that(&place, &script);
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

fn snapshot_of(checkpoint: &Checkpoint) -> String {
    let name = checkpoint.r#ref.as_str();
    let (scope, _) = name.rsplit_once("ordinal/").unwrap();
    format!("{scope}pre-rewind")
}

/// An earlier restore could not put its snapshot back, and work went on.
#[tokio::test]
async fn a_restore_that_fails_does_not_put_back_what_an_earlier_one_left() {
    let folder = halfway("exit 1").await;
    let left = snapshot_of(&folder.checkpoint);
    folder
        .place
        .sh("repo", &format!("git update-ref {left} HEAD"));
    for fails in [true, false] {
        let done = folder
            .checkpoints
            .restore(&folder.scope, &folder.checkpoint);
        assert_eq!(done.await.is_err(), fails);
        if fails {
            assert_eq!(folder.a_txt(), "by hand\n");
            assert!(folder.place.repo().join("mine.txt").exists());
        }
        // The snapshot of this restore is gone. The earlier one stays until a
        // restore succeeds.
        let refs = if fails {
            format!(
                "test $(git rev-parse {left}) = $(git rev-parse HEAD)
                 test $(git for-each-ref | grep -c pre-rewind) = 1"
            )
        } else {
            "! git for-each-ref | grep pre-rewind".to_owned()
        };
        folder.place.sh("repo", &refs);
    }
    assert_eq!(folder.a_txt(), "by the turn\n");
}

/// The repository `sub` is in it, and the turn changed a file there.
async fn with_submodule() -> (Place, CheckpointScope, Checkpoint) {
    let place = Place::with_commit();
    std::fs::create_dir(place.root.join("lib")).unwrap();
    place.sh(
        "lib",
        "git init -q .; echo one > x.txt; git add -A; git commit -qm lib",
    );
    place.sh(
        "repo",
        "git -c protocol.file.allow=always submodule --quiet add ../lib sub 2>/dev/null
         git commit -qm sub; echo 'by the turn' > sub/x.txt",
    );
    let (scope, checkpoint) = captured(&place).await;
    (place, scope, checkpoint)
}

/// What is in it is in no other snapshot.
#[tokio::test]
async fn a_submodule_that_fails_is_told_and_loses_nothing() {
    let (place, scope, checkpoint) = with_submodule().await;
    let work = "echo 'by hand' > sub/x.txt; echo mine > sub/mine.txt; echo 'by hand' > a.txt";
    place.sh("repo", work);
    let read = |name: &str| std::fs::read_to_string(place.repo().join(name)).unwrap();

    let broken = place.root.join("broken");
    let at = broken.display();
    let script = format!(
        "case \"$* \" in *\"/sub clean \"*) if [ -e {at} ]; then . {at}; exit 1; fi;; esac"
    );
    let git = git_that(&place, &script);
    let checkpoints = place.checkpoints(&env().0, Some(git));
    // Once: all of it is as it was.
    std::fs::write(&broken, format!("rm {at}")).unwrap();
    let done = checkpoints.restore(&scope, &checkpoint).await;
    assert!(matches!(done.unwrap_err().source, RestoreFailure::Git(_)));
    assert!(!broken.exists());
    assert_eq!(read("a.txt"), "by hand\n");
    assert_eq!(read("sub/x.txt"), "by hand\n");
    assert_eq!(read("sub/mine.txt"), "mine\n");
    let snapshot = snapshot_of(&checkpoint);
    let gone = format!(
        "! git rev-parse -q --verify {snapshot}; ! git -C sub rev-parse -q --verify {snapshot}"
    );
    place.sh("repo", &gone);

    // Every time: the snapshot stays.
    std::fs::write(&broken, ":").unwrap();
    let done = checkpoints.restore(&scope, &checkpoint).await;
    let RestoreFailure::NotPutBack { before, .. } = done.unwrap_err().source else {
        panic!("it is only half put back")
    };
    assert_eq!(before, snapshot);
    let kept = format!(
        "git rev-parse -q --verify {snapshot}
         test \"$(git -C sub show {snapshot}:mine.txt)\" = mine"
    );
    place.sh("repo", &kept);

    std::fs::remove_file(&broken).unwrap();
    checkpoints.restore(&scope, &checkpoint).await.unwrap();
    assert_eq!(read("sub/x.txt"), "by the turn\n");
    place.sh("repo", &gone);
}

/// Then nobody would have what is in it.
#[tokio::test]
async fn a_submodule_that_cannot_be_saved_first_is_not_touched() {
    let (place, scope, checkpoint) = with_submodule().await;
    // With this git takes the submodule along with the root.
    let work = "git config submodule.recurse true
        echo mine > sub/x.txt; git -C sub commit -qam mine
        echo 'by hand' > sub/x.txt; echo 'by hand' > a.txt";
    place.sh("repo", work);
    let script = "case \"$* \" in */sub\\ *\" write-tree \"*) exit 1;; esac";
    let git = git_that(&place, script);
    let checkpoints = place.checkpoints(&env().0, Some(git));
    checkpoints.restore(&scope, &checkpoint).await.unwrap_err();
    place.sh("repo", "test \"$(cat a.txt sub/x.txt | uniq)\" = 'by hand'");
}

/// Git lists no submodules then, but the checkpoint has this one.
#[tokio::test]
async fn a_submodule_that_the_turn_unlisted_is_saved_and_put_back_too() {
    for unlist in ["rm .gitmodules", "git rm -qf .gitmodules"] {
        let (place, scope, checkpoint) = with_submodule().await;
        let work = format!("echo 'by hand' > sub/x.txt; {unlist}");
        place.sh("repo", &work);
        // An older one of the submodule is not how it is now.
        let snapshot = snapshot_of(&checkpoint);
        place.sh("repo", &format!("git -C sub update-ref {snapshot} HEAD"));
        let read = || std::fs::read_to_string(place.repo().join("sub/x.txt")).unwrap();

        let broken = place.root.join("broken");
        std::fs::write(&broken, "").unwrap();
        let at = broken.display();
        let script = format!(
            "case \"$* \" in *\"/sub clean \"*) if [ -e {at} ]; then rm {at}; exit 1; fi;; esac"
        );
        let git = git_that(&place, &script);
        let checkpoints = place.checkpoints(&env().0, Some(git));
        let done = checkpoints.restore(&scope, &checkpoint).await;
        assert!(matches!(done.unwrap_err().source, RestoreFailure::Git(_)));
        assert_eq!(read(), "by hand\n", "{unlist}");
        assert!(!place.repo().join(".gitmodules").exists());

        checkpoints.restore(&scope, &checkpoint).await.unwrap();
        assert_eq!(read(), "by the turn\n", "{unlist}");
        assert!(place.repo().join(".gitmodules").exists());
        place.sh(
            "repo",
            &format!("! git -C sub rev-parse -q --verify {snapshot}"),
        );
    }
}

#[tokio::test]
async fn submodules_that_git_cannot_list_are_put_back_all_the_same() {
    let (place, scope, checkpoint) = with_submodule().await;
    place.sh("repo", "echo 'by hand' > sub/x.txt");
    let script = "case \"$*\" in *\"submodule foreach\"*) exit 1;; esac";
    let git = git_that(&place, script);
    let checkpoints = place.checkpoints(&env().0, Some(git));
    checkpoints.restore(&scope, &checkpoint).await.unwrap();
    place.sh("repo", "test \"$(cat sub/x.txt)\" = 'by the turn'");
}
