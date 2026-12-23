//! An undo of several folders: all go back, or none, whatever stops it.

use std::sync::Arc;

use talia_checkpoints::{Changed, Checkpoints, RestoreError, RestoreFailure, RestoreTarget};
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
        let list = "for name in $(git for-each-ref --format='%(refname)' | grep pre-rewind | grep -vE -- '-(done|begun|ignored)-'); do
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

    fn has_no_refs(&self, name: &str) {
        let list = "git for-each-ref --format='%(refname)' | grep pre-rewind || true";
        assert!(self.lines(name, list).is_empty(), "{name}");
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

const HANGS: &str = "if [ -e {root}/hang ]; then rm {root}/hang; exec sleep 600; fi";

/// Git stops once at each of `places`, patterns of its arguments, while there is a
/// file `hang`.
async fn hanging_at(places: &[&str]) -> Arc<Three> {
    let places = places.join("|");
    let script = format!("case \"$* \" in {places}) {HANGS};; esac");
    let three = Arc::new(Three::new(&script).await);
    three.place.sh(".", "touch hang");
    three
}

/// In the second folder when its tracked files are back.
const CLEANING_TWO: &str = "*\"/two clean \"*";

async fn in_the_middle() -> Arc<Three> {
    hanging_at(&[CLEANING_TWO]).await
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

/// As when the server is killed, where git hangs.
async fn kill(three: &Arc<Three>) {
    let undo = tokio::spawn({
        let three = Arc::clone(three);
        async move { three.undo().await }
    });
    is_in_the_middle(three).await;
    undo.abort();
    assert!(undo.await.unwrap_err().is_cancelled());
}

async fn cut_off() -> Arc<Three> {
    cut_off_in(in_the_middle().await).await
}

/// The first folder is restored, the second in part.
async fn cut_off_in(three: Arc<Three>) -> Arc<Three> {
    kill(&three).await;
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

/// With `one` for the folder that has no name.
fn changed_since(error: &RestoreError) -> Vec<(&str, Vec<&str>)> {
    let RestoreFailure::ChangedSince(changed) = &error.source else {
        panic!("{:?}", error.source)
    };
    let changed = changed.iter().map(|Changed { repository, files }| {
        let files = files.iter().map(String::as_str);
        (repository.as_deref().unwrap_or("one"), files.collect())
    });
    changed.collect()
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
            assert_eq!(changed_since(&error), [(name, vec![file])]);
            assert_eq!(error.repository.as_deref(), (name != "one").then_some(name));
            let then = NAMES.map(|name| three.place.files(&three.place.root.join(name)));
            assert_eq!(then, now, "{name}");
        }
        // All are named: the next undo discards them all.
        three.place.sh("one", "echo and > b.txt");
        let error = three.undo().await.unwrap_err();
        let expected = match name {
            "one" => vec![("one", vec!["a.txt", "b.txt"])],
            _ => vec![("one", vec!["b.txt"]), (name, vec![file])],
        };
        assert_eq!(changed_since(&error), expected);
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
    // The server can also have stopped before this went.
    let begun = talia_git::begun_ref(three.folders[1].1.r#ref.as_str(), UNDO);
    three
        .place
        .sh("two", &format!("git update-ref {begun} HEAD"));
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

/// It is marked in one step: a third time would discard what was done since.
#[tokio::test]
async fn a_folder_that_is_made_anew_does_not_go_back_twice_after_a_kill() {
    let is_marked = "[ -e {root}/hang ] && git -C {root}/two for-each-ref | grep -q -- -done-";
    let script = format!(
        "case \"$* \" in *\"/two \"*\" update-ref --stdin \"*) if {is_marked}; then rm {{root}}/hang; exec sleep 600; fi;; esac"
    );
    let three = Arc::new(Three::new(&script).await);
    assert!(three.undo().await.unwrap());
    let two = three.place.root.join("two");
    let forgotten = { &three.checkpoints }.forget_restore(UNDO, &three.folders[1].0, &two);
    forgotten.await.unwrap();
    three
        .place
        .sh("two", "git reset -q --hard; git clean -qfd; touch ../hang");
    kill(&three).await;
    assert_eq!(three.a_txt("two"), "turn\n");
    three.place.sh("two", "echo since > a.txt");
    assert!(!three.undo().await.unwrap());
    assert_eq!(three.a_txt("two"), "since\n");
}

/// The second attempt has saved what somebody did since, which is not how the
/// folder was before the undo.
#[tokio::test]
async fn one_that_was_cut_off_twice_does_not_go_on_over_what_changed_since() {
    let three = hanging_at(&[CLEANING_TWO, "*\" diff-tree \"*-begun-*"]).await;
    let three = cut_off_in(three).await;
    three.place.sh("one", "echo since > a.txt; touch ../hang");
    kill(&three).await;
    assert_eq!(three.kept("one"), ["hand one", "since"]);
    for _ in 0..2 {
        let error = three.undo().await.unwrap_err();
        assert_eq!(changed_since(&error), [("one", vec!["a.txt"])]);
        assert_eq!(three.a_txt("one"), "since\n");
    }
    let other = three.undo_with(&three.checkpoints, "command:other");
    assert!(other.await.unwrap());
    three.is_restored();
}

/// Nobody knows then how the others were.
#[tokio::test]
async fn one_that_was_cut_off_before_all_were_saved_does_not_go_on() {
    let three = hanging_at(&["*\"/two \"*\" write-tree \"*"]).await;
    kill(&three).await;
    three.is_as_before(&NAMES);
    three.place.sh("three", "echo since > a.txt");
    for _ in 0..2 {
        let error = three.undo().await.unwrap_err();
        let unknown = [("two", vec![]), ("three", vec![])];
        assert_eq!(changed_since(&error), unknown);
        assert_eq!(three.a_txt("three"), "since\n");
    }
    three.is_as_before(&["one", "two"]);
    let other = three.undo_with(&three.checkpoints, "command:other");
    assert!(other.await.unwrap());
    three.is_restored();
}

/// The turn's `.gitignore` is gone in the half restored folder.
#[tokio::test]
async fn what_the_interrupted_undo_shows_git_is_nobodys_work() {
    for name in ["one", "two"] {
        let three = in_the_middle().await;
        let ignore = "echo keys > .gitignore; mkdir keys; echo key > keys/key";
        three.place.sh(name, ignore);
        let three = cut_off_in(three).await;
        assert!(!three.place.root.join(name).join(".gitignore").exists() || name == "two");
        three.place.sh(name, "rm -f .gitignore; test -e keys/key");
        assert!(three.undo().await.unwrap(), "{name}");
        three.is_restored();
        assert!(!three.place.root.join(name).join("keys").exists());
    }
}

/// An editor saves in one folder while another is saved, or goes back.
#[tokio::test]
async fn what_somebody_writes_after_a_folder_is_saved_stops_the_undo() {
    let once =
        |script: &str| format!("if [ -e {{root}}/once ]; then rm {{root}}/once; {script}; fi");
    let late = "echo late > {root}/two/a.txt; mkdir {root}/two/dir; echo new > {root}/two/dir/new";
    let whens = [
        format!(
            "case \"$* \" in *\"/three \"*\" write-tree \"*) {};; esac",
            once(late)
        ),
        while_cleaning("one", &once(late)),
    ];
    for script in whens {
        let three = Three::new(&script).await;
        three.place.sh(".", "touch once");
        let error = three.undo().await.unwrap_err();
        assert!(!three.place.root.join("once").exists());
        assert_eq!(error.repository.as_deref(), Some("two"));
        let RestoreFailure::ChangedDuring(files) = error.source else {
            panic!("{:?}", error.source)
        };
        assert_eq!(files, ["a.txt", "dir/new"]);
        three.is_as_before(&["one", "three"]);
        assert_eq!(three.lines("two", "cat a.txt dir/new"), ["late", "new"]);
        for name in NAMES {
            three.has_no_refs(name);
        }
        assert!(three.undo().await.unwrap());
        three.is_restored();
    }
}

/// The way back does not go over it either.
#[tokio::test]
async fn what_somebody_writes_in_a_folder_that_went_back_stays_when_the_undo_fails() {
    let late = "cd {root}/one; echo late > a.txt; mkdir -p dir/deep; echo new > dir/deep/new
        echo other > dir/other; mkdir new.txt.d; rm new.txt; exit 1";
    let three = Three::new(&while_cleaning("three", late)).await;
    let error = three.undo().await.unwrap_err();
    let RestoreFailure::NotPutBack { kept, .. } = error.source else {
        panic!("{:?}", error.source)
    };
    // Git cannot clean the third either way.
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].changed, ["a.txt", "dir/deep/new", "dir/other"]);
    assert_eq!(kept[0].repository, None);
    assert!(kept[1].changed.is_empty());
    let one = "cat a.txt dir/deep/new dir/other mine.txt; test ! -e new.txt";
    assert_eq!(three.lines("one", one), ["late", "new", "other", "mine"]);
    let show = format!("git show {}:a.txt", kept[0].before);
    assert_eq!(three.lines("one", &show), ["hand one"]);
    three.is_as_before(&["two"]);
    three.has_no_refs("two");
}

/// The checkpoint or the snapshot has it.
#[tokio::test]
async fn a_file_that_somebody_deletes_meanwhile_does_not_stop_the_undo() {
    let gone = "rm -f {root}/three/a.txt {root}/three/mine.txt; touch {root}/deleted";
    let three = Three::new(&while_cleaning("two", gone)).await;
    assert!(three.undo().await.unwrap());
    assert!(three.place.root.join("deleted").exists());
    three.is_restored();

    let three = cut_off().await;
    three.place.sh("three", "rm a.txt mine.txt");
    assert!(three.undo().await.unwrap());
    three.is_restored();
}

/// Git can be stopped while it writes a file.
#[tokio::test]
async fn a_file_that_git_wrote_in_part_is_nobodys_work() {
    let three = Three::new(&while_cleaning("two", "[ -e {root}/works ] || { printf tu > {root}/one/a.txt; printf ha > {root}/two/a.txt; touch {root}/works; exit 1; }")).await;
    three.undo().await.unwrap_err();
    three.is_as_before(&NAMES);

    let three = cut_off().await;
    three.place.sh("two", "printf tu > a.txt");
    assert!(three.undo().await.unwrap());
    three.is_restored();
}

#[tokio::test]
async fn each_that_cannot_be_put_back_is_named() {
    let script = [
        while_cleaning("two", "[ ! -e {root}/failed ] || exit 1"),
        while_cleaning("three", "touch {root}/failed; exit 1"),
    ];
    let three = Three::new(&script.join("\n")).await;
    let error = three.undo().await.unwrap_err();
    let RestoreFailure::NotPutBack { kept, .. } = error.source else {
        panic!("{:?}", error.source)
    };
    let names = kept.iter().map(|it| it.repository.as_deref().unwrap());
    assert_eq!(names.collect::<Vec<_>>(), ["two", "three"]);
    for (kept, name) in kept.iter().zip(["two", "three"]) {
        let show = format!("git show {}:a.txt", kept.before);
        assert_eq!(three.lines(name, &show), [format!("hand {name}")]);
    }
    three.is_as_before(&["one"]);
    three.has_no_refs("one");
}

#[tokio::test]
async fn one_that_is_cancelled_while_it_saves_leaves_nothing() {
    let three = hanging_at(&["*\"/two \"*\" write-tree \"*"]).await;
    let cancel = CancellationToken::new();
    let checkpoints = three.checkpoints.with_cancel(cancel.clone());
    let (done, ()) = tokio::join!(three.undo_with(&checkpoints, UNDO), async {
        is_in_the_middle(&three).await;
        cancel.cancel();
    });
    done.unwrap_err();
    three.is_as_before(&NAMES);
    for name in NAMES {
        three.has_no_refs(name);
    }
}

/// The server stopped after the last folder was back: before all had their marks,
/// or before the snapshots were gone.
#[tokio::test]
async fn one_that_is_done_leaves_no_snapshots_when_it_runs_again() {
    for is_removed in [false, true] {
        let three = hanging_at(&["*\"/three \"*\" update-ref \"*-done-*"]).await;
        kill(&three).await;
        assert_eq!(NAMES.map(|name| three.marks(name)), [1, 1, 0]);
        assert_eq!(three.kept("three"), ["hand three"]);
        for name in NAMES {
            three.place.sh(name, "echo since > a.txt");
        }
        if is_removed {
            let at = three.place.root.join("three");
            let forgotten = { &three.checkpoints }.forget_restore(UNDO, &three.folders[2].0, &at);
            forgotten.await.unwrap();
        }
        assert!(!three.undo().await.unwrap());
        let last = if is_removed { "turn\n" } else { "since\n" };
        assert_eq!(
            NAMES.map(|name| three.a_txt(name)),
            ["since\n", "since\n", last]
        );
        for name in NAMES {
            assert_eq!(three.marks(name), 1, "{name}");
            three
                .place
                .sh(name, "test $(git for-each-ref | grep -c pre-rewind) = 1");
        }
    }
}

/// Two undos that take the same folders in another order, while a third has one of
/// them.
#[tokio::test]
async fn two_at_once_do_not_wait_for_each_other_for_ever() {
    let three = in_the_middle().await;
    let cancel = CancellationToken::new();
    let checkpoints = three.checkpoints.with_cancel(cancel.clone());
    let (scope, checkpoint, _) = &three.folders[1];
    let of = |order: [usize; 3]| {
        let targets = order.map(|at| {
            let (scope, checkpoint, exclude_paths) = &three.folders[at];
            RestoreTarget {
                scope,
                checkpoint,
                exclude_paths,
            }
        });
        let checkpoints = &three.checkpoints;
        async move { checkpoints.restore_all("command:other", &targets).await }
    };
    let (first, one, other, ()) = tokio::join!(
        checkpoints.restore(UNDO, scope, checkpoint, &[]),
        of([0, 1, 2]),
        of([2, 1, 0]),
        async {
            is_in_the_middle(&three).await;
            cancel.cancel();
        }
    );
    first.unwrap_err();
    // One of them did it.
    assert_eq!(one.unwrap().is_some(), other.unwrap().is_none());
    three.is_restored();
}

/// It would wait for itself.
#[tokio::test]
async fn one_that_gets_a_folder_twice_ends() {
    let three = Three::new(":").await;
    let (scope, checkpoint, _) = &three.folders[0];
    let target = RestoreTarget {
        scope,
        checkpoint,
        exclude_paths: &[],
    };
    let _ = { three.checkpoints }.restore_all(UNDO, &[target; 2]).await;
}
