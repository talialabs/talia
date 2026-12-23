//! Files under a Git filter that is not LFS. The filter here swaps letters both
//! ways, so what Git would store of a file that is as it stores it is the plain
//! text: the worst that can be committed or sent.

use std::fs;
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
        let settings = GitSettings::new(environment(self.dir.path()));
        GitDriver::new(settings, Arc::new(CountingUuids::default()))
    }

    async fn pack_back(&self, folder: &Path) -> Result<Package, Refusal> {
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
    assert_eq!(world.driver().as_stored(&folder).await.unwrap(), []);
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
    let git = world.driver();
    let commit = async |files: Option<&[String]>| {
        let stage = Some(Stage {
            files,
            unverified: true,
        });
        let options = CommitOptions {
            stage,
            ..CommitOptions::default()
        };
        git.commit(&folder, "From the panel", "", options).await
    };
    let before = world.status(&folder);
    for chosen in ["changed.key", "in"] {
        let refused = commit(Some(&[chosen.to_owned()])).await.unwrap_err();
        let said = refused.to_string();
        assert!(said.contains("is still as Git stores it"), "{said}");
        assert_eq!(world.status(&folder), before);
    }
    // Other files can be chosen, and all of them together.
    let chosen = ["README.md".to_owned()];
    commit(Some(&chosen)).await.unwrap().unwrap();
    touch(&folder.join("changed.key"));
    commit(None).await.unwrap().unwrap();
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
