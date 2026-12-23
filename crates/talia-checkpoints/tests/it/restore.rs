//! A restore that ends in the middle.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;

use talia_checkpoints::{Checkpoints, RestoreFailure};
use talia_git::{CountToo, GitDriver, GitSettings, SubmoduleWork};
use talia_model::{Checkpoint, CheckpointScope};
use tokio_util::sync::CancellationToken;

use crate::races::{SCOPE, server};
use crate::support::{Place, Server, UNDO, env};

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
        .restore(UNDO, &folder.scope, &folder.checkpoint, &[])
        .await;
    assert!(matches!(done.unwrap_err().source, RestoreFailure::Git(_)));
    // Files, index and refs: also the copy it was put back from is gone.
    assert_eq!(folder.place.files(&folder.place.repo()), folder.before);

    // Nothing of the failure is left in the way of the next one.
    folder
        .checkpoints
        .restore(UNDO, &folder.scope, &folder.checkpoint, &[])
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
            checkpoints
                .restore(UNDO, &folder.scope, &folder.checkpoint, &[])
                .await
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

/// And what removes a worktree keeps it for that, however clean the submodule
/// looks by then.
#[tokio::test]
async fn what_a_failed_undo_left_in_a_submodule_keeps_it() {
    let (place, scope, checkpoint) = with_submodule().await;
    place.sh(
        "repo",
        "echo 'by hand' > sub/x.txt; echo mine > sub/mine.txt",
    );
    let script = "case \"$* \" in *\"/sub clean \"*) exit 1;; esac";
    let git = git_that(&place, script);
    let checkpoints = place.checkpoints(&env().0, Some(git));
    let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
    assert!(matches!(
        done.unwrap_err().source,
        RestoreFailure::NotPutBack { .. }
    ));
    place.sh("repo", "git -C sub reset -q --hard; git -C sub clean -qfd");

    let settings = GitSettings::new(place.environment());
    let git = GitDriver::new(settings, env().0.uuids);
    // As somebody asks for it: no thread is left whose undo would read one.
    let count = CountToo {
        ignored: false,
        snapshots: false,
        main_keeps: true,
    };
    let found = git.submodules(&place.repo(), count).await;
    let reason = "submodule has files that an undo kept and that were not pushed";
    assert_eq!(found, SubmoduleWork::Keep(reason.to_owned()));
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
            .restore(UNDO, &folder.scope, &folder.checkpoint, &[]);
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
            // Only the mark that the files are back.
            "test $(git for-each-ref | grep pre-rewind | grep -vc -- -done-) = 0
             test $(git for-each-ref | grep -c -- -done-) = 1"
                .to_owned()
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
    let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
    assert!(matches!(
        done.unwrap_err().source,
        RestoreFailure::Submodule { name, .. } if name == "sub"
    ));
    assert!(!broken.exists());
    assert_eq!(read("a.txt"), "by hand\n");
    assert_eq!(read("sub/x.txt"), "by hand\n");
    assert_eq!(read("sub/mine.txt"), "mine\n");
    let snapshot = snapshot_of(&checkpoint);
    let gone = format!(
        "test -z \"$(git rev-parse -q --verify {snapshot}; git -C sub rev-parse -q --verify {snapshot})\""
    );
    place.sh("repo", &gone);

    // Every time: the snapshot stays.
    std::fs::write(&broken, ":").unwrap();
    let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
    let RestoreFailure::NotPutBack { kept, .. } = done.unwrap_err().source else {
        panic!("it is only half put back")
    };
    assert_eq!(kept[0].before, snapshot);
    let kept = format!(
        "git rev-parse -q --verify {snapshot}
         test \"$(git -C sub show {snapshot}:mine.txt)\" = mine"
    );
    place.sh("repo", &kept);

    std::fs::remove_file(&broken).unwrap();
    // Somebody goes on there.
    place.sh("repo", "echo since > sub/mine.txt");
    let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
    let RestoreFailure::ChangedSince(changed) = done.unwrap_err().source else {
        panic!("it would be lost")
    };
    assert_eq!(changed[0].files, ["sub/mine.txt"]);
    assert_eq!(read("sub/mine.txt"), "since\n");
    place.sh("repo", "echo mine > sub/mine.txt");
    checkpoints
        .restore(UNDO, &scope, &checkpoint, &[])
        .await
        .unwrap();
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
    checkpoints
        .restore(UNDO, &scope, &checkpoint, &[])
        .await
        .unwrap_err();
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
        let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
        assert!(matches!(
            done.unwrap_err().source,
            RestoreFailure::Submodule { .. }
        ));
        assert_eq!(read(), "by hand\n", "{unlist}");
        assert!(!place.repo().join(".gitmodules").exists());

        checkpoints
            .restore(UNDO, &scope, &checkpoint, &[])
            .await
            .unwrap();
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
    checkpoints
        .restore(UNDO, &scope, &checkpoint, &[])
        .await
        .unwrap();
    place.sh("repo", "test \"$(cat sub/x.txt)\" = 'by the turn'");
}

/// `git $1` fails once when `broken` is there. It is made anew.
fn failing_once(place: &Place, command: &str) -> (Checkpoints, PathBuf) {
    let broken = place.root.join("broken");
    std::fs::write(&broken, "").unwrap();
    let at = broken.display();
    let script = format!(
        "case \" $* \" in *\" {command} \"*) if [ -e {at} ]; then rm {at}; echo cannot >&2; exit 1; fi;; esac"
    );
    let git = git_that(place, &script);
    (place.checkpoints(&env().0, Some(git)), broken)
}

/// All files with their contents, also those that git ignores.
fn everything(place: &Place) -> String {
    place.sh(
        "repo",
        "find . -path ./.git -prune -o -type f -print | sort | while read -r file
         do echo \"$file: $(cat \"$file\")\"; done > ../everything",
    );
    std::fs::read_to_string(place.root.join("everything")).unwrap()
}

/// No snapshot has a file that git ignores. When the ignore file goes, or gets its
/// old contents, `git clean` deletes what it hid.
#[tokio::test]
async fn a_restore_that_fails_keeps_what_the_turn_made_git_ignore() {
    let place = Place::with_commit();
    place.sh(
        "repo",
        "echo '*.log' > .gitignore; git add .; git commit -qm ignore
         echo draft > notes.txt; echo old > old.log",
    );
    let (scope, checkpoint) = captured(&place).await;
    let before = everything(&place);
    place.sh(
        "repo",
        "printf '.env\nkeys/\nnotes.txt\n' >> .gitignore
         echo secret > .env; mkdir -p keys/deep pkg/sub; echo key > keys/deep/key
         echo longer > notes.txt
         echo hidden > pkg/.gitignore; echo by-hand > pkg/hidden
         echo more > pkg/sub/.gitignore; echo more > pkg/sub/more; echo new > new.txt",
    );
    let work = everything(&place);
    let refs = place.files(&place.repo());
    let (checkpoints, broken) = failing_once(&place, "reset --quiet");
    let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
    done.unwrap_err();
    assert!(!broken.exists());
    assert_eq!(everything(&place), work);
    assert_eq!(place.files(&place.repo()), refs);

    // In the end they go, as upstream has it: the turn made them.
    checkpoints
        .restore(UNDO, &scope, &checkpoint, &[])
        .await
        .unwrap();
    assert_eq!(everything(&place), before);
    assert!(!place.repo().join("keys").exists());
    assert!(!place.repo().join("pkg").exists());
}

/// `git clean` would delete it, and no snapshot has it.
#[tokio::test]
async fn a_folder_with_a_file_that_git_cannot_read_is_not_restored() {
    let place = Place::with_commit();
    let (scope, checkpoint) = captured(&place).await;
    place.sh(
        "repo",
        "echo mine > locked.txt; echo 'by hand' > a.txt; git init -q unborn; chmod 0 locked.txt",
    );
    let checkpoints = place.checkpoints(&env().0, None);
    let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
    let RestoreFailure::NotSaved(why) = done.unwrap_err().source else {
        panic!("it was saved")
    };
    let talia_git::Error::Exit(why) = *why else {
        panic!("{why}")
    };
    assert!(why.said.contains("locked.txt"), "{why:?}");
    place.sh(
        "repo",
        "test \"$(cat a.txt)\" = 'by hand'; chmod 600 locked.txt; test $(cat locked.txt) = mine
         ! git for-each-ref | grep pre-rewind",
    );
    checkpoints
        .restore(UNDO, &scope, &checkpoint, &[])
        .await
        .unwrap();
    assert!(!place.repo().join("locked.txt").exists());
}

/// Git makes room for a file or folder of the checkpoint, whatever is there: no
/// snapshot has what it ignores, nor what is in another repository.
#[tokio::test]
async fn a_restore_that_would_remove_what_no_snapshot_has_is_refused() {
    let cases = [
        // In the place of a file.
        (
            "rm a.txt; mkdir a.txt; echo mine > a.txt/secret; echo a.txt/ > .gitignore",
            "a.txt/secret",
        ),
        (
            "rm a.txt; git clone -q . a.txt; echo mine > a.txt/secret",
            "a.txt",
        ),
        // Git itself does not take one without a commit.
        ("rm a.txt; git init -q a.txt; echo mine > a.txt/secret", ""),
        // In the place of a folder.
        ("rm -r dir; echo mine > dir; echo dir > .gitignore", "dir"),
        // Below a file that the turn deleted itself.
        (
            "rm dir/b.txt; mkdir dir/b.txt; echo mine > dir/b.txt/secret; echo secret > .gitignore",
            "dir/b.txt/secret",
        ),
    ];
    let saved = [
        // Git does not ignore it, so the snapshot has it.
        "rm a.txt; mkdir a.txt; echo mine > a.txt/new",
        "rm -r dir; echo mine > dir",
        // Nothing of the checkpoint is there.
        "echo mine > dir/secret; echo dir/secret > .gitignore",
    ];
    let place = || async {
        let place = Place::with_commit();
        place.sh(
            "repo",
            "mkdir dir; echo b > dir/b.txt; git add -A; git commit -qm dir",
        );
        let (scope, checkpoint) = captured(&place).await;
        (place, scope, checkpoint)
    };
    for (work, named) in cases {
        let (place, scope, checkpoint) = place().await;
        place.sh("repo", work);
        let before = place.files(&place.repo());
        let checkpoints = place.checkpoints(&env().0, None);
        let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
        let RestoreFailure::NotSaved(why) = done.expect_err(work).source else {
            panic!("it was saved: {work}")
        };
        let talia_git::Error::Exit(why) = *why else {
            panic!("{why}")
        };
        let start = format!("{named} is in the way");
        let is_named = named.is_empty() || why.detail.starts_with(&start);
        assert!(is_named, "{work}: {}", why.detail);
        // Files, index and refs.
        assert_eq!(place.files(&place.repo()), before, "{work}");
    }
    for work in saved {
        let (place, scope, checkpoint) = place().await;
        place.sh("repo", work);
        let checkpoints = place.checkpoints(&env().0, None);
        let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
        done.expect(work);
        place.sh("repo", "test $(cat a.txt) = one; test $(cat dir/b.txt) = b");
    }
}

/// The server can stop before the effect has ended.
#[tokio::test]
async fn a_restore_that_is_done_is_not_done_again_for_the_same_request() {
    let place = Place::with_commit();
    let (scope, checkpoint) = captured(&place).await;
    let checkpoints = place.checkpoints(&env().0, None);
    let restore = |request| checkpoints.restore(request, &scope, &checkpoint, &[]);
    place.sh("repo", "echo 'by hand' > a.txt");
    restore(UNDO).await.unwrap();
    place.sh("repo", "test $(cat a.txt) = one; echo since > a.txt");
    restore(UNDO).await.unwrap();
    place.sh("repo", "test $(cat a.txt) = since");
    // Another one is.
    restore("command:other").await.unwrap();
    place.sh("repo", "test $(cat a.txt) = one; echo since > a.txt");
    // One mark stays, of the last.
    place.sh("repo", "test $(git for-each-ref | grep -c -- -done-) = 1");
    restore("command:other").await.unwrap();
    place.sh("repo", "test $(cat a.txt) = since");
    // In a folder that was made anew the files are not back.
    let repo = place.repo();
    let forgotten = checkpoints.forget_restore("command:other", &scope, &repo);
    forgotten.await.unwrap();
    restore("command:other").await.unwrap();
    place.sh("repo", "test $(cat a.txt) = one");
}

/// Some can be gone already.
#[tokio::test]
async fn a_snapshot_never_takes_the_name_of_one_that_is_left() {
    let (place, scope, checkpoint) = with_submodule().await;
    let first = snapshot_of(&checkpoint);
    let leave = format!(
        "for name in {first} {first}-3; do git update-ref $name HEAD; git -C sub update-ref $name HEAD; done
         echo 'by hand' > a.txt"
    );
    place.sh("repo", &leave);
    let names = place.root.join("names");
    let script = format!(
        "case \" $* \" in *\" clean \"*) git \"$1\" \"$2\" for-each-ref > {};; esac",
        names.display()
    );
    let git = git_that(&place, &script);
    let checkpoints = place.checkpoints(&env().0, Some(git));
    checkpoints
        .restore(UNDO, &scope, &checkpoint, &[])
        .await
        .unwrap();
    let names = std::fs::read_to_string(names).unwrap();
    assert!(names.contains(&format!("{first}-4\n")), "{names}");
    place.drop_marks(&place.repo());
    let gone = "! (git for-each-ref; git -C sub for-each-ref) | grep pre-rewind";
    place.sh("repo", gone);
}

/// On the way back too git may not list them, and one is in another.
#[tokio::test]
async fn a_submodule_in_a_submodule_is_put_back_though_git_lists_none() {
    let place = Place::with_commit();
    for name in ["inner", "outer"] {
        std::fs::create_dir(place.root.join(name)).unwrap();
        let init = "git init -q .; echo one > x.txt; git add -A; git commit -qm one";
        place.sh(name, init);
    }
    let add = "git -c protocol.file.allow=always submodule --quiet add ../inner in 2>/dev/null
        git commit -qm in";
    place.sh("outer", add);
    place.sh(
        "repo",
        "git -c protocol.file.allow=always submodule --quiet add ../outer sub 2>/dev/null
         git commit -qm sub
         git -C sub -c protocol.file.allow=always submodule --quiet update --init 2>/dev/null
         echo 'by the turn' | tee sub/x.txt > sub/in/x.txt",
    );
    let (scope, checkpoint) = captured(&place).await;
    place.sh(
        "repo",
        "echo 'by hand' | tee a.txt sub/x.txt > sub/in/x.txt; rm .gitmodules sub/.gitmodules",
    );
    let work = everything(&place);
    for fails in ["sub/in", "sub"] {
        let broken = place.root.join("broken");
        std::fs::write(&broken, "").unwrap();
        let script = format!(
            "case \"$* \" in *\"/repo/{fails} clean \"*)
             if [ -e {at} ]; then rm {at}; exit 1; fi;; esac
             case \"$*\" in *\"submodule foreach\"*) exit 1;; esac",
            at = broken.display()
        );
        let git = git_that(&place, &script);
        let checkpoints = place.checkpoints(&env().0, Some(git));
        let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
        assert!(!broken.exists());
        assert!(matches!(
            done.unwrap_err().source,
            RestoreFailure::Submodule { name, .. } if name == fails
        ));
        assert_eq!(everything(&place), work);
        place.sh("repo", "! git for-each-ref | grep pre-rewind");
        place.sh("repo/sub/in", "! git for-each-ref | grep pre-rewind");
    }
}

/// The folder itself was saved by then.
#[tokio::test]
async fn one_that_is_cancelled_while_it_saves_a_submodule_leaves_nothing() {
    let (place, scope, checkpoint) = with_submodule().await;
    place.sh("repo", "echo 'by hand' > sub/x.txt; echo 'by hand' > a.txt");
    let hang = place.root.join("hang");
    std::fs::write(&hang, "").unwrap();
    let script = format!(
        "case \"$* \" in *\"/sub \"*\" write-tree \"*) if [ -e {at} ]; then rm {at}; exec sleep 600; fi;; esac",
        at = hang.display()
    );
    let git = git_that(&place, &script);
    let cancel = CancellationToken::new();
    let checkpoints = { place.checkpoints(&env().0, Some(git)) }.with_cancel(cancel.clone());
    let (done, ()) = tokio::join!(checkpoints.restore(UNDO, &scope, &checkpoint, &[]), async {
        while hang.exists() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    });
    done.unwrap_err();
    let same = "test \"$(cat a.txt sub/x.txt | uniq)\" = 'by hand'
        ! (git for-each-ref; git -C sub for-each-ref) | grep pre-rewind";
    place.sh("repo", same);
}

/// An editor saves in a submodule while the undo fails, or before it begins there.
#[tokio::test]
async fn what_somebody_writes_in_a_submodule_meanwhile_stays() {
    let late = "echo late > {root}/repo/sub/x.txt; echo new > {root}/repo/sub/new.txt";
    for is_saved in [false, true] {
        let (place, scope, checkpoint) = with_submodule().await;
        place.sh("repo", "echo 'by hand' > sub/x.txt; echo 'by hand' > a.txt");
        let (at, end) = match is_saved {
            // After the folder is looked at again.
            true => ("\"/repo/sub clean \"", "exit 1"),
            // The mark is made when all is saved.
            false => ("\"/repo \"*\" update-ref \"*-begun-", ":"),
        };
        let script = format!(
            "case \"$* \" in *{at}*) if [ -e {{root}}/once ]; then rm {{root}}/once; {late}; {end}; fi;; esac"
        );
        place.sh(".", "touch once");
        let git = git_that(
            &place,
            &script.replace("{root}", place.root.to_str().unwrap()),
        );
        let checkpoints = place.checkpoints(&env().0, Some(git));
        let done = checkpoints.restore(UNDO, &scope, &checkpoint, &[]).await;
        assert!(!place.root.join("once").exists());
        let files = match done.unwrap_err().source {
            RestoreFailure::ChangedDuring(files) => files,
            RestoreFailure::NotPutBack { kept, .. } => kept[0].changed.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(files, ["sub/new.txt", "sub/x.txt"]);
        place.sh("repo", "test $(cat sub/x.txt) = late; test $(cat sub/new.txt) = new; test \"$(cat a.txt)\" = 'by hand'");
    }
}
