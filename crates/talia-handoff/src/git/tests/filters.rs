//! Files under a Git filter that is not LFS. The filter here swaps letters both
//! ways, so what Git would store of a file that is as it stores it is the plain
//! text: the worst that can be committed or sent.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use talia_git::{CommitOptions, GitDriver, GitSettings, Stage};
use talia_kernel::testing::CountingUuids;

use super::{HANDOFF, World, environment, thread, write};
use crate::git::filters::Arrived;
use crate::git::pack::{PackRequest, Package, pack_from};
use crate::refusal::Refusal;

const SWAP: &str = "tr a-zA-Z n-za-mN-ZA-M";

impl World {
    fn set_up_filter(&self, folder: &Path) {
        for variable in ["filter.swap.clean", "filter.swap.smudge"] {
            self.git(folder, &["config", variable, SWAP]);
        }
        self.git(folder, &["config", "filter.swap.required", "true"]);
    }

    /// A commit both machines have, and then a change of every kind.
    fn secrets(&self) {
        let source = &self.source;
        self.set_up_filter(source);
        self.set_up_filter(&self.there);
        write(source, ".gitattributes", "*.key filter=swap\n");
        for name in ["same.key", "changed.key", "staged.key", "gone.key"] {
            write(source, name, "plain old\n");
        }
        self.commit(source, "Secrets");
        self.git(source, &["push", "--quiet", "origin", "main"]);
        self.git(source, &["switch", "--quiet", "-c", "feature/move"]);
        write(source, "changed.key", "plain changed\n");
        write(source, "staged.key", "plain staged\n");
        self.git(source, &["add", "staged.key"]);
        write(source, "in/added.key", "plain added\n");
        fs::remove_file(source.join("gone.key")).unwrap();
        write(source, "README.md", "changed, not staged\n");
    }

    fn driver(&self) -> GitDriver {
        let mut env = environment(self.dir.path());
        // The ids that name its scratch folders are the same in each test.
        env.insert("TMPDIR".into(), self.dir.path().into());
        let settings = GitSettings::new(env);
        GitDriver::new(settings, Arc::new(CountingUuids::default()))
    }

    pub(super) async fn pack_back(&self, folder: &Path) -> Result<Package, Refusal> {
        let tip = self.git(folder, &["rev-parse", "HEAD"]);
        let request = PackRequest {
            thread: &thread(),
            cwd: folder.to_str().unwrap(),
            handoff_id: HANDOFF,
            confirming: false,
            extras: Vec::new(),
        };
        pack_from(&self.repo(), folder, &tip, request).await
    }

    /// Files under the filter that both machines have, moved without a change
    /// to one of them.
    async fn unchanged(&self) -> PathBuf {
        let source = &self.source;
        self.set_up_filter(source);
        self.set_up_filter(&self.there);
        write(source, ".gitattributes", "*.key filter=swap\n");
        for name in ["same.key", "run.key", "dir/deep.key"] {
            write(source, name, &format!("plain {name}\n"));
        }
        self.commit(source, "Secrets");
        self.git(source, &["push", "--quiet", "origin", "main"]);
        self.git(source, &["switch", "--quiet", "-c", "feature/move"]);
        write(source, "README.md", "changed, not staged\n");
        let package = self.pack(Vec::new()).await.unwrap();
        self.apply(&package).await.unwrap().worktree_path.into()
    }

    async fn commit_all(&self, folder: &Path) -> Result<(), talia_git::Error> {
        self.commit_files(folder, None).await
    }

    async fn commit_files(
        &self,
        folder: &Path,
        files: Option<&[String]>,
    ) -> Result<(), talia_git::Error> {
        let stage = Some(Stage {
            files,
            unverified: true,
        });
        let options = CommitOptions {
            stage,
            ..CommitOptions::default()
        };
        let made = self
            .driver()
            .commit(folder, "From the panel", "", options)
            .await?;
        assert!(made.is_some(), "nothing to commit");
        Ok(())
    }

    /// Mode, kind, object and path of everything in a tree.
    fn tree(&self, folder: &Path, tree: &str) -> Vec<String> {
        let listed = self.git(folder, &["ls-tree", "-r", tree]);
        listed.lines().map(str::to_owned).collect()
    }

    fn object(&self, folder: &Path, name: &str) -> String {
        self.git(folder, &["rev-parse", name])
    }

    /// What Git holds, without any filter.
    fn stored(&self, folder: &Path, commit: &str, name: &str) -> String {
        self.git(folder, &["cat-file", "blob", &format!("{commit}:{name}")])
    }
}

const KEYS: [(&str, &str); 4] = [
    ("changed.key", "cynva punatrq"),
    ("in/added.key", "cynva nqqrq"),
    ("same.key", "cynva byq"),
    ("staged.key", "cynva fgntrq"),
];

async fn moved(world: &World) -> PathBuf {
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let names: Vec<&str> = applied
        .as_stored
        .iter()
        .map(|it| it.path.as_str())
        .collect();
    assert_eq!(names, KEYS.map(|(name, _)| name));
    PathBuf::from(applied.worktree_path)
}

fn touch(file: &Path) {
    let other = SystemTime::now() - Duration::from_secs(3600);
    let file = fs::File::open(file).unwrap();
    file.set_modified(other).unwrap();
}

#[tokio::test]
async fn they_arrive_as_git_stores_them_and_are_not_taken_for_changed() {
    let world = World::new();
    world.secrets();
    let folder = moved(&world).await;
    for (name, stored) in KEYS {
        let text = fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!(text.trim_end(), stored, "{name}");
    }
    // `same.key` is not among them. What is under the filter shows as staged.
    let status = " M README.md\nM  changed.key\n D gone.key\nA  in/added.key\nM  staged.key";
    assert_eq!(world.status(&folder), status);

    // Set up here, the filter gives them back, with the changes that were sent.
    for (name, _) in KEYS {
        fs::remove_file(folder.join(name)).unwrap();
        world.git(&folder, &["checkout", "--", name]);
        let read = |root: &Path| fs::read_to_string(root.join(name)).unwrap();
        assert_eq!(read(&folder), read(&world.source), "{name}");
    }
    assert_eq!(world.status(&folder), status);
    assert_eq!(world.repo().as_stored(&folder, &[]).await.unwrap(), []);
    // From here on they are files like any other.
    write(&folder, "same.key", "plain new\n");
    let back = world.pack_back(&folder).await.unwrap();
    assert_eq!(
        world.stored(&folder, &back.snapshot, "same.key"),
        "cynva arj"
    );
}

#[tokio::test]
async fn they_go_back_as_they_came() {
    let world = World::new();
    world.secrets();
    let folder = moved(&world).await;
    // Also when Git would read them again, and when nothing is staged any more.
    for unstage in [false, true] {
        for (name, _) in KEYS {
            touch(&folder.join(name));
        }
        if unstage {
            world.git(&folder, &["reset", "--quiet"]);
        }
        let back = world.pack_back(&folder).await.unwrap();
        for (name, stored) in KEYS {
            assert_eq!(
                world.stored(&folder, &back.snapshot, name),
                stored,
                "{name}"
            );
        }
    }
}

#[tokio::test]
async fn a_commit_never_filters_them_twice() {
    let world = World::new();
    world.secrets();
    let folder = moved(&world).await;
    let before = world.status(&folder);
    for chosen in ["changed.key", "in"] {
        let refused = world
            .commit_files(&folder, Some(&[chosen.to_owned()]))
            .await
            .unwrap_err();
        let said = refused.to_string();
        assert!(said.contains("is still as Git stores it"), "{said}");
        assert_eq!(world.status(&folder), before);
    }
    // Other files can be chosen, and all of them together.
    let chosen = ["README.md".to_owned()];
    world.commit_files(&folder, Some(&chosen)).await.unwrap();
    touch(&folder.join("changed.key"));
    world.commit_all(&folder).await.unwrap();
    for (name, stored) in KEYS {
        assert_eq!(world.stored(&folder, "HEAD", name), stored, "{name}");
    }
    assert_eq!(world.status(&folder), "");
}

#[tokio::test]
async fn one_with_two_versions_stays_home() {
    let world = World::new();
    world.secrets();
    write(&world.source, "staged.key", "plain once more\n");
    let staged = world.status(&world.source);
    let package = world.pack(Vec::new()).await.unwrap();
    // The move fetches what it builds on, which stays.
    world.git(&world.there, &["fetch", "--quiet"]);
    let before = world.refs_there();
    let refused = world.apply(&package).await.err().unwrap();
    assert_eq!(
        refused.message,
        "staged.key is staged in another version than the one in its folder, and a move cannot carry both of a file with the Git filter swap. Stage it as it is or unstage it, then move again."
    );
    assert_eq!(world.refs_there(), before);
    assert!(!world.worktree().exists());
    assert_eq!(world.status(&world.source), staged);
}

#[tokio::test]
async fn a_filter_that_is_not_set_up_is_named_and_one_without_effect_is_not() {
    let world = World::new();
    write(
        &world.source,
        ".gitattributes",
        "*.key filter=git-crypt\n*.nb filter=strip\n*.bin filter=lfs\n",
    );
    for name in ["a.key", "b.nb", "c.bin"] {
        write(&world.source, name, "text\n");
    }
    world.git(&world.there, &["config", "filter.strip.clean", SWAP]);
    world.git(&world.there, &["config", "filter.strip.smudge", "cat"]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let named = Arrived {
        path: "a.key".to_owned(),
        filter: "git-crypt".to_owned(),
        in_submodule: false,
    };
    assert_eq!(applied.as_stored, [named]);
}

/// `git rm --cached` with an ignore rule, `chmod`, and a folder that is a link
/// now: what was done to such a file stays done.
#[tokio::test]
async fn what_was_done_to_them_is_not_undone() {
    let world = World::new();
    let folder = world.unchanged().await;
    let stored = world.object(&folder, "HEAD:run.key");
    let secret = world.object(&folder, "HEAD:same.key");
    world.git(&folder, &["rm", "--quiet", "--cached", "same.key"]);
    write(&folder, ".gitignore", "same.key\n");
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(folder.join("run.key"), executable).unwrap();
    let away = world.dir.path().join("away");
    fs::rename(folder.join("dir"), &away).unwrap();
    symlink(&away, folder.join("dir")).unwrap();

    let back = world.pack_back(&folder).await.unwrap();
    let run = format!("100755 blob {stored}\trun.key");
    let sent = world.tree(&folder, &back.snapshot);
    assert!(sent.contains(&run), "{sent:?}");
    // The staged version goes along, without the file. The folder still has
    // it, as with any file: in the form that came.
    let staged = world.git(&folder, &["write-tree"]);
    assert!(!world.tree(&folder, &staged).concat().contains("same.key"));
    let kept = format!("100644 blob {secret}\tsame.key");
    assert!(sent.contains(&kept), "{sent:?}");

    world.commit_all(&folder).await.unwrap();
    let committed = world.tree(&folder, "HEAD");
    assert!(committed.contains(&run), "{committed:?}");
    assert_eq!(world.git(&folder, &["ls-tree", "HEAD", "same.key"]), "");
    assert_eq!(world.status(&folder), "");
    for tree in [sent, committed] {
        let dir: Vec<_> = tree.iter().filter(|it| it.contains("\tdir")).collect();
        assert!(
            dir.len() == 1 && dir[0].starts_with("120000 ") && dir[0].ends_with("\tdir"),
            "{dir:?}"
        );
    }
}

#[tokio::test]
async fn a_new_name_does_not_filter_them_twice() {
    let world = World::new();
    let folder = world.unchanged().await;
    let deep = world.object(&folder, "HEAD:dir/deep.key");
    let same = world.object(&folder, "HEAD:same.key");
    fs::rename(folder.join("dir"), folder.join("config")).unwrap();
    world.git(&folder, &["mv", "same.key", "other.key"]);
    touch(&folder.join("other.key"));
    // One that was written here is filtered, as ever.
    write(&folder, "new.key", "plain new\n");
    let before = world.status(&folder);
    let chosen = ["config/deep.key".to_owned()];
    let refused = world.commit_files(&folder, Some(&chosen)).await;
    let said = refused.unwrap_err().to_string();
    assert!(said.contains("config/deep.key came with a moved"), "{said}");
    assert_eq!(world.status(&folder), before);

    let back = world.pack_back(&folder).await.unwrap();
    world.commit_all(&folder).await.unwrap();
    for tree in [back.snapshot.as_str(), "HEAD"] {
        let object = |name: &str| world.object(&folder, &format!("{tree}:{name}"));
        assert_eq!(object("config/deep.key"), deep);
        assert_eq!(object("other.key"), same);
        assert_eq!(world.stored(&folder, tree, "new.key"), "cynva arj");
        let names = world.tree(&folder, tree).concat();
        assert!(!names.contains("dir/") && !names.contains("same.key"));
    }
    assert_eq!(world.status(&folder), "");
}

#[tokio::test]
async fn a_new_name_under_another_filter_is_refused() {
    let world = World::new();
    let folder = world.unchanged().await;
    world.git(&folder, &["config", "filter.other.clean", SWAP]);
    let attributes = "*.key filter=swap\n*.pem filter=other\n";
    write(&folder, ".gitattributes", attributes);
    fs::rename(folder.join("same.key"), folder.join("same.pem")).unwrap();
    let before = world.status(&folder);
    let start = "same.pem has the content of a file that came with a moved thread";
    let refused = world.pack_back(&folder).await.err().unwrap();
    assert!(refused.message.starts_with(start), "{}", refused.message);
    let said = world.commit_all(&folder).await.unwrap_err().to_string();
    assert!(said.contains(start), "{said}");
    assert_eq!(world.status(&folder), before);
}

/// Some filters do not take what they have filtered before.
#[tokio::test]
async fn a_filter_that_fails_on_them_is_not_asked() {
    let world = World::new();
    let folder = world.unchanged().await;
    let once = r#"awk '/^cynva/ { exit 1 } { print }' | tr a-zA-Z n-za-mN-ZA-M"#;
    let once = format!("bash -o pipefail -c \"{}\"", once.replace('$', "\\$"));
    world.git(&folder, &["config", "filter.swap.clean", &once]);
    for name in ["same.key", "run.key", "dir/deep.key"] {
        touch(&folder.join(name));
    }
    let stored = world.object(&folder, "HEAD:same.key");
    let back = world.pack_back(&folder).await.unwrap();
    let sent = world.object(&folder, &format!("{}:same.key", back.snapshot));
    assert_eq!(sent, stored);
    let chosen = ["same.key".to_owned()];
    let refused = world.commit_files(&folder, Some(&chosen)).await;
    let said = refused.unwrap_err().to_string();
    assert!(said.contains("is still as Git stores it"), "{said}");
    world.commit_all(&folder).await.unwrap();
    assert_eq!(world.object(&folder, "HEAD:same.key"), stored);
}

/// Only the list names the object of a file that nobody staged.
#[tokio::test]
async fn an_object_that_git_threw_away_is_made_again() {
    let world = World::new();
    world.secrets();
    let folder = moved(&world).await;
    let refs = world.git(&folder, &["for-each-ref", "--format=%(refname)"]);
    world.git(&folder, &["reset", "--quiet"]);
    let object = world.git(&folder, &["hash-object", "--no-filters", "in/added.key"]);
    for name in refs.lines().filter(|name| !name.starts_with("refs/heads/")) {
        world.git(&folder, &["update-ref", "-d", name]);
    }
    world.git(&folder, &["reflog", "expire", "--expire=now", "--all"]);
    world.git(&folder, &["repack", "-a", "-d", "--quiet"]);
    world.git(&folder, &["prune", "--expire=now"]);
    let gone = std::process::Command::new("git")
        .args(["cat-file", "-e", &object])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert!(!gone.status.success(), "still there");
    world.commit_all(&folder).await.unwrap();
    assert_eq!(world.object(&folder, "HEAD:in/added.key"), object);
}
