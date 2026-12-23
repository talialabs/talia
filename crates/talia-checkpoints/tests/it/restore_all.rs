//! An undo of several folders: all go back, or none, whatever stops it.

use std::sync::Arc;

use talia_checkpoints::{Checkpoints, RestoreError, RestoreFailure, RestoreTarget};
use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_kernel::testing::id;
use talia_model::*;
use tokio_util::sync::CancellationToken;

use crate::races::{SCOPE, server};
use crate::restore::git_that;
use crate::support::{Place, Server, UNDO, env};

/// The thread's own folder `one`, and the repositories `two` and `three`: each
/// with a checkpoint, and with work done by hand after it.
struct Three {
    place: Place,
    checkpoints: Checkpoints,
    folders: Vec<(CheckpointScope, Checkpoint, Vec<String>)>,
}

const NAMES: [&str; 3] = ["one", "two", "three"];

impl Three {
    /// `script` runs before every command of git. `{root}` is the place's folder.
    async fn new(script: &str) -> Self {
        let place = Place::with_commit();
        let mut captured: Server = server(&place);
        captured.capture("run:1", SCOPE).await.unwrap();
        let events = captured.sink.events().into_iter();
        let mut checkpoints = events.filter_map(|event| match &event.event.draft.body {
            EventBody::CheckpointCaptured(it) => Some(it.as_ref().clone()),
            _ => None,
        });
        let checkpoint = checkpoints.next().unwrap();
        let scope = { captured.stored.0.lock().unwrap() }
            .checkpoint_scopes
            .remove(0);
        let folders = NAMES.map(|name| {
            let cwd = place.root.join(name);
            std::fs::create_dir(&cwd).unwrap();
            let cwd = cwd.to_str().unwrap();
            let is_own = name == "one";
            let scope = CheckpointScope {
                id: id(&format!("scope:{name}")),
                cwd: cwd.parse().unwrap(),
                label: Some(name.parse().unwrap()),
                repository_path: (!is_own).then(|| cwd.parse().unwrap()),
                ..scope.clone()
            };
            let at = talia_git::checkpoint_ref(scope.id.as_str(), 1);
            place.sh(
                name,
                &format!(
                    "git init -q .; echo one > a.txt; git add -A; git commit -qm base
                     echo turn > a.txt; echo new > new.txt; git add -A
                     git update-ref {at} $(git commit-tree -m turn $(git write-tree))
                     git reset -q --hard; echo 'hand {name}' > a.txt; echo mine > mine.txt"
                ),
            );
            let checkpoint = Checkpoint {
                scope_id: scope.id.clone(),
                status: Status::Ready,
                r#ref: at.parse().unwrap(),
                ..checkpoint.clone()
            };
            (scope, checkpoint, Vec::new())
        });
        let script = script.replace("{root}", place.root.to_str().unwrap());
        let git = git_that(&place, &script);
        Self {
            checkpoints: place.checkpoints(&env().0, Some(git)),
            folders: folders.into(),
            place,
        }
    }

    async fn undo_with(
        &self,
        checkpoints: &Checkpoints,
        request: &str,
    ) -> Result<bool, RestoreError> {
        let targets = self.folders.iter();
        let targets = targets.map(|(scope, checkpoint, exclude_paths)| RestoreTarget {
            scope,
            checkpoint,
            exclude_paths,
        });
        let targets: Vec<_> = targets.collect();
        let done = checkpoints.restore_all(request, &targets).await?;
        Ok(done.is_some())
    }

    /// `false` when it was done before.
    async fn undo(&self) -> Result<bool, RestoreError> {
        self.undo_with(&self.checkpoints, UNDO).await
    }

    fn a_txt(&self, name: &str) -> String {
        std::fs::read_to_string(self.place.root.join(name).join("a.txt")).unwrap()
    }

    fn is_as_before(&self, names: &[&str]) {
        for name in names {
            assert_eq!(self.a_txt(name), format!("hand {name}\n"));
            let made = |file: &str| self.place.root.join(name).join(file).exists();
            assert!(made("mine.txt") && !made("new.txt"), "{name}");
        }
    }

    fn is_restored(&self) {
        for name in NAMES {
            assert_eq!(self.a_txt(name), "turn\n", "{name}");
            let made = |file: &str| self.place.root.join(name).join(file).exists();
            assert!(!made("mine.txt") && made("new.txt"), "{name}");
            assert!(self.kept(name).is_empty(), "{name}");
        }
    }

    /// Every version of `a.txt` that a snapshot from before an undo has.
    fn kept(&self, name: &str) -> Vec<String> {
        let list = "for name in $(git for-each-ref --format='%(refname)' | grep pre-rewind | grep -vE -- '-(done|begun)-'); do
               git show $name:a.txt
             done";
        self.lines(name, list)
    }

    fn lines(&self, name: &str, script: &str) -> Vec<String> {
        let out = self.place.root.join("out");
        self.place
            .sh(name, &format!("( {script} ) > {}", out.display()));
        let lines = std::fs::read_to_string(out).unwrap();
        lines.lines().map(str::to_owned).collect()
    }

    fn marks(&self, name: &str) -> usize {
        let list = "git for-each-ref --format='%(refname)' | grep -- -done- || true";
        self.lines(name, list).len()
    }
}

/// `git clean` in the folder `name`: the tracked files are already back then.
fn while_cleaning(name: &str, script: &str) -> String {
    format!("case \"$* \" in *\"/{name} clean \"*) {script};; esac")
}

#[tokio::test]
async fn a_failure_in_the_last_brings_all_back() {
    let once = "if [ -e {root}/once ]; then rm {root}/once; exit 1; fi";
    let three = Three::new(&while_cleaning("three", once)).await;
    three.place.sh(".", "touch once");
    let error = three.undo().await.unwrap_err();
    assert_eq!(error.repository.as_deref(), Some("three"));
    assert!(!matches!(error.source, RestoreFailure::NotPutBack { .. }));
    assert!(!three.place.root.join("once").exists());
    three.is_as_before(&NAMES);
    for name in NAMES {
        assert!(three.kept(name).is_empty(), "{name}");
        assert_eq!(three.marks(name), 0);
    }
    assert!(three.undo().await.unwrap());
    three.is_restored();
}

/// Nothing is touched before all are saved.
#[tokio::test]
async fn one_that_cannot_be_saved_leaves_the_others_untouched() {
    let three = Three::new("case \"$* \" in *\" restore \"*) touch {root}/touched;; esac").await;
    three.place.sh(
        "three",
        "rm a.txt; mkdir a.txt; echo secret > a.txt/key; echo key > .gitignore",
    );
    let error = three.undo().await.unwrap_err();
    assert_eq!(error.repository.as_deref(), Some("three"));
    assert!(matches!(error.source, RestoreFailure::NotSaved(_)));
    assert!(!three.place.root.join("touched").exists());
    three.is_as_before(&["one", "two"]);
    three.place.sh("three", "test $(cat a.txt/key) = secret");
    for name in ["one", "two"] {
        assert!(three.kept(name).is_empty(), "{name}");
    }

    // Nor is one whose checkpoint is gone.
    let three = Three::new("case \"$* \" in *\" restore \"*) touch {root}/touched;; esac").await;
    let gone = format!("git update-ref -d {}", three.folders[2].1.r#ref.as_str());
    three.place.sh("three", &gone);
    let error = three.undo().await.unwrap_err();
    assert!(matches!(error.source, RestoreFailure::RefGone));
    assert!(!three.place.root.join("touched").exists());
    three.is_as_before(&NAMES);
}

#[tokio::test]
async fn one_that_cannot_be_put_back_is_named_and_the_others_are_as_before() {
    let three = Three::new(&while_cleaning("two", "[ -e {root}/works ] || exit 1")).await;
    let error = three.undo().await.unwrap_err();
    let RestoreFailure::NotPutBack { kept, .. } = error.source else {
        panic!("{:?}", error.source)
    };
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].repository.as_deref(), Some("two"));
    let show = format!("git show {}:a.txt", kept[0].before);
    assert_eq!(three.lines("two", &show), ["hand two"]);
    three.is_as_before(&["one", "three"]);
    assert!(three.kept("one").is_empty() && three.kept("three").is_empty());

    three.place.sh(".", "touch works");
    three.place.sh("two", "echo since > a.txt");
    // The same again would not go on over that.
    let other = three.undo_with(&three.checkpoints, "command:other");
    assert!(other.await.unwrap());
    three.is_restored();
}

/// `hang` stops git in the second folder when its tracked files are back.
async fn in_the_middle() -> Arc<Three> {
    let hangs = "if [ -e {root}/hang ]; then rm {root}/hang; exec sleep 600; fi";
    let three = Arc::new(Three::new(&while_cleaning("two", hangs)).await);
    three.place.sh(".", "touch hang");
    three
}

async fn is_in_the_middle(three: &Three) {
    while three.place.root.join("hang").exists() {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn one_that_is_cancelled_in_the_middle_brings_all_back() {
    let three = in_the_middle().await;
    let cancel = CancellationToken::new();
    let checkpoints = three.checkpoints.with_cancel(cancel.clone());
    let undo = three.undo_with(&checkpoints, UNDO);
    let (done, ()) = tokio::join!(undo, async {
        is_in_the_middle(&three).await;
        cancel.cancel();
    });
    done.unwrap_err();
    three.is_as_before(&NAMES);
    for name in NAMES {
        assert!(three.kept(name).is_empty(), "{name}");
    }
}

/// As when the server is killed: the first folder is restored, the second in part.
async fn cut_off() -> Arc<Three> {
    let three = in_the_middle().await;
    let undo = tokio::spawn({
        let three = Arc::clone(&three);
        async move { three.undo().await }
    });
    is_in_the_middle(&three).await;
    undo.abort();
    assert!(undo.await.unwrap_err().is_cancelled());
    let now = NAMES.map(|name| three.a_txt(name));
    assert_eq!(now, ["turn\n", "turn\n", "hand three\n"]);
    for name in NAMES {
        assert_eq!(three.marks(name), 0, "{name}");
        assert_eq!(three.kept(name), [format!("hand {name}")], "{name}");
    }
    three
}

/// What the first attempt found stays until one works.
#[tokio::test]
async fn one_that_was_cut_off_can_be_done_again() {
    let three = cut_off().await;
    three.place.sh("three", "touch .git/index.lock");
    three.undo().await.unwrap_err();
    for name in NAMES {
        assert_eq!(three.kept(name), [format!("hand {name}")], "{name}");
    }
    three.place.sh("three", "rm .git/index.lock");
    assert!(three.undo().await.unwrap());
    three.is_restored();
}

/// The person confirmed the undo before that, and does not expect it to go on.
#[tokio::test]
async fn one_that_was_cut_off_does_not_go_on_over_what_changed_since() {
    let since = [
        ("one", "echo since > a.txt", "a.txt"),
        (
            "two",
            "mkdir dir; echo since > dir/made.txt",
            "dir/made.txt",
        ),
        ("three", "rm mine.txt; echo since > mine.txt", "mine.txt"),
    ];
    for (name, work, file) in since {
        let three = cut_off().await;
        three.place.sh(name, work);
        let now = NAMES.map(|name| three.place.files(&three.place.root.join(name)));
        for _ in 0..2 {
            let error = three.undo().await.unwrap_err();
            let RestoreFailure::ChangedSince(files) = error.source else {
                panic!("{:?}", error.source)
            };
            assert_eq!(files, [file]);
            assert_eq!(error.repository.as_deref(), (name != "one").then_some(name));
            let then = NAMES.map(|name| three.place.files(&three.place.root.join(name)));
            assert_eq!(then, now, "{name}");
        }
        // Whichever is seen first, the others are watched too.
        three.place.sh("one", "echo and > b.txt");
        three.undo().await.unwrap_err();
        assert_eq!(three.lines("one", "cat b.txt"), ["and"]);
        // Another one was confirmed after that.
        let other = three.undo_with(&three.checkpoints, "command:other");
        assert!(other.await.unwrap());
        three.is_restored();
        let gone = "! git for-each-ref | grep pre-rewind | grep -v -- -done-";
        three.place.sh(name, gone);
    }
}

/// What is in the new checkout is nobody's work.
#[tokio::test]
async fn one_that_was_cut_off_goes_on_in_a_folder_that_is_made_anew() {
    let three = cut_off().await;
    let two = three.place.root.join("two");
    let forgotten = { &three.checkpoints }.forget_restore(UNDO, &three.folders[1].0, &two);
    forgotten.await.unwrap();
    three.place.sh("two", "git reset -q --hard; git clean -qfd");
    assert!(three.undo().await.unwrap());
    three.is_restored();
}

/// The server can stop between two marks.
#[tokio::test]
async fn one_that_is_done_is_not_done_again_with_a_mark_in_one_folder_only() {
    let three = Three::new(":").await;
    assert!(three.undo().await.unwrap());
    three.is_restored();
    for name in NAMES {
        assert_eq!(three.marks(name), 1, "{name}");
        three.place.sh(name, "echo since > a.txt");
    }
    let forget =
        "git for-each-ref --format='delete %(refname)' | grep -- -done- | git update-ref --stdin";
    three.place.sh("one", forget);
    three.place.sh("three", forget);
    assert!(!three.undo().await.unwrap());
    for name in NAMES {
        assert_eq!(three.a_txt(name), "since\n", "{name}");
    }
    let other = three.undo_with(&three.checkpoints, "command:other");
    assert!(other.await.unwrap());
    for name in NAMES {
        assert_eq!(three.a_txt(name), "turn\n", "{name}");
        assert_eq!(three.marks(name), 1, "{name}");
    }
}

/// A repository in another, and a submodule: each goes back by itself.
#[tokio::test]
async fn a_repository_in_another_is_left_to_its_own_checkpoint() {
    let mut three = Three::new(":").await;
    three.place.sh(".", "mv two one/two");
    let cwd = three.place.root.join("one/two");
    three.folders[1].0.cwd = cwd.to_str().unwrap().parse().unwrap();
    three.folders[0].2 = vec!["two".to_owned()];
    three.place.sh("three", "touch .git/index.lock");
    three.undo().await.unwrap_err();
    assert_eq!(three.a_txt("one"), "hand one\n");
    assert_eq!(three.a_txt("one/two"), "hand two\n");
    three.place.sh("three", "rm .git/index.lock");
    assert!(three.undo().await.unwrap());
    for name in ["one", "one/two", "three"] {
        assert_eq!(three.a_txt(name), "turn\n", "{name}");
    }
}

/// The server can stop between any two of these.
#[tokio::test]
async fn a_folder_that_is_made_anew_goes_back_alone() {
    let three = Three::new(":").await;
    assert!(three.undo().await.unwrap());
    for name in NAMES {
        three.place.sh(name, "echo since > a.txt");
    }
    let two = three.place.root.join("two");
    for _ in 0..2 {
        let forgotten = { &three.checkpoints }.forget_restore(UNDO, &three.folders[1].0, &two);
        forgotten.await.unwrap();
        assert!(!three.undo().await.unwrap());
        let now = NAMES.map(|name| three.a_txt(name));
        assert_eq!(now, ["since\n", "turn\n", "since\n"]);
        three.place.sh("two", "echo since > a.txt");
        assert!(!three.undo().await.unwrap());
        assert_eq!(three.a_txt("two"), "since\n");
    }
    for name in NAMES {
        assert_eq!(three.marks(name), 1, "{name}");
    }
}
