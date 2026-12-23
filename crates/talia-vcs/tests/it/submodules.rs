//! "Delete the worktree too?" where submodules are checked out: it goes when
//! they have nothing of their own, and else the refusal says which one has what.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anyhow::{Context as _, Result};
use serde_json::json;
use talia_kernel::WorktreeRemoval;

use crate::cleanup::{due, own, server, server_with};
use crate::fixture::Server;
use crate::guard::removed;

const WORKTREE: &str = "../base/worktrees/repo/wt";

/// A worktree with the submodule `sub`, which has the submodule `inner`. Every
/// worktree of such a project gets them.
fn with_submodules(server: &Server) -> Result<String> {
    let path = own(server, "wt");
    let root = &server.root;
    server.sh(&format!(
        "git config --global protocol.file.allow always; \
         git init -q inner; cd inner; echo i > i; git add i; git commit -q -m i; cd ..; \
         git init -q sub; cd sub; echo s > s; git add s; git commit -q -m s; \
         git submodule --quiet add ../inner inner; git commit -q -m inner; \
         cd {path}; git submodule --quiet add {root}/sub sub; \
         git submodule --quiet update --init --recursive; git commit -q -m sub; \
         test -f sub/inner/i"
    ))?;
    Ok(path)
}

fn refusal(of: &str, reason: &str) -> String {
    format!(
        "The worktree has a submodule that cannot go with it (`{of}`: {reason}). \
         If you do not need that, remove it with `git worktree remove --force`."
    )
}

fn gone(server: &Server, path: &str) -> Result<()> {
    assert!(!Path::new(path).exists());
    server.sh("cd repo; test \"$(git worktree list | wc -l)\" = 1")
}

#[tokio::test]
async fn submodules_with_nothing_of_their_own_go() -> Result<()> {
    for also in [
        "true",
        // Nothing is asked of where they came from.
        "rm -rf ../../../../root/sub ../../../../root/inner; test ! -e ../../../../root/sub",
        // Ignored files go, as the worktree's own, and so do the snapshots of
        // a thread that is gone.
        "echo out >> \"$(git -C sub rev-parse --git-common-dir)/info/exclude\"; echo x > sub/out; \
         echo taken > sub/s; git -C sub add s; taken=$(git -C sub write-tree); \
         git -C sub reset -q --hard; test $taken != $(git -C sub rev-parse 'HEAD^{tree}'); \
         git -C sub update-ref refs/t3/checkpoints/x $(git -C sub commit-tree -m snapshot $taken)",
        // One that is not checked out any more, with nothing of its own.
        "git -C sub submodule --quiet deinit inner",
        OLD_STYLE,
    ] {
        let server = server().await?;
        let path = with_submodules(&server)?;
        let also = also.replace("../../../../root", &server.root);
        server.sh(&format!("cd {path}; {also}"))?;
        assert_eq!(removed(&server, WORKTREE).await, None, "{also}");
        gone(&server, &path)?;
    }
    Ok(())
}

/// Upstream refuses this one too.
#[tokio::test]
async fn not_when_nobody_forces_it() -> Result<()> {
    let server = server().await?;
    let path = with_submodules(&server)?;
    let payload = json!({ "cwd": format!("{}/repo", server.root), "path": path });
    let exit = server.call("vcs.removeWorktree", payload).await;
    assert_eq!(exit["_tag"], "Failure", "{exit}");
    assert!(Path::new(&path).join("sub/inner/i").exists());
    Ok(())
}

/// `sub` as an old git checked it out, with its repository in its folder.
const OLD_STYLE: &str = "git -C sub submodule --quiet deinit inner; \
                         at=$(git -C sub rev-parse --absolute-git-dir); \
                         git -C sub config --unset core.worktree; rm sub/.git; mv \"$at\" sub/.git";

/// What is done in the worktree, the submodule that is named, and what is in it.
/// `OLD;` stands for [`OLD_STYLE`].
const OWN_WORK: &[(&str, &str, &str)] = &[
    (
        "echo work > sub/work",
        "sub",
        "submodule has uncommitted changes (1 file)",
    ),
    (
        "echo work > sub/s; git -C sub add s",
        "sub",
        "submodule has uncommitted changes (1 file)",
    ),
    (
        "git -C sub commit -q --allow-empty -m only-here",
        "sub",
        "submodule has commits not on a remote-tracking ref",
    ),
    (
        // On a branch of its own, which nothing shows.
        "cd sub; git checkout -q -b mine; git commit -q --allow-empty -m only-here; \
         git checkout -q --detach HEAD~1",
        "sub",
        "submodule has commits not on a remote-tracking ref",
    ),
    (
        "echo work > sub/s; git -C sub stash push -q",
        "sub",
        "submodule has commits not on a remote-tracking ref",
    ),
    (
        "git -C sub update-index --skip-worktree s; echo work > sub/s",
        "sub",
        "submodule has uncommitted changes hidden from git status (s)",
    ),
    (
        "touch \"$(git -C sub rev-parse --git-dir)/MERGE_HEAD\"",
        "sub",
        "submodule has a merge or rebase that is not finished",
    ),
    (
        "mkdir \"$(git -C sub rev-parse --git-dir)/rebase-merge\"",
        "sub",
        "submodule has a merge or rebase that is not finished",
    ),
    (
        "touch \"$(git -C sub rev-parse --git-dir)/index.lock\"",
        "sub",
        "submodule's index is locked",
    ),
    (
        "git -C sub worktree add -q --detach ../../own",
        "sub",
        "submodule has worktrees of its own",
    ),
    (
        "echo work > sub/inner/work",
        "sub",
        "submodule has uncommitted changes (1 file)",
    ),
    (
        "git -C sub/inner commit -q --allow-empty -m only-here",
        "sub",
        "submodule has uncommitted changes (1 file)",
    ),
    (
        // The one in the middle does not say that it has changes.
        "git -C sub config submodule.inner.ignore all; \
         git -C sub/inner update-index --skip-worktree i; echo work > sub/inner/i",
        "sub/inner",
        "submodule has uncommitted changes hidden from git status (i)",
    ),
    (
        "git -C sub/inner stash list; echo work > sub/inner/i; git -C sub/inner stash push -q",
        "sub/inner",
        "submodule has commits not on a remote-tracking ref",
    ),
    (
        // Gone from the folder, and its repository keeps the branch.
        "git -C sub/inner branch -q mine $(git -C sub/inner commit-tree -m only-here HEAD^{tree}); \
         git -C sub submodule --quiet deinit inner",
        "sub/inner",
        "submodule has commits not on a remote-tracking ref",
    ),
    (
        "OLD; git -C sub commit -q --allow-empty -m only-here; git -C sub reset -q --hard HEAD~1",
        "sub",
        "submodule has commits not on a remote-tracking ref",
    ),
];

#[tokio::test]
async fn work_of_a_submodule_keeps_the_worktree_and_is_named() -> Result<()> {
    for (work, of, reason) in OWN_WORK {
        let server = server().await?;
        let path = with_submodules(&server)?;
        let script = work.replace("OLD;", &format!("{OLD_STYLE};"));
        server.sh(&format!("cd {path}; {script}"))?;
        let said = removed(&server, WORKTREE).await;
        assert_eq!(said, Some(refusal(of, reason)), "{work}");
        assert!(Path::new(&path).join("sub/s").exists(), "{work}");
    }
    Ok(())
}

/// A `git` that runs `$ARM` once, when the removal itself begins: every look at
/// what would be lost that talia makes first is over then.
fn git_that_waits_for_the_removal() -> Result<tempfile::TempDir> {
    let folder = tempfile::tempdir()?;
    let path = std::env::var("PATH")?;
    let git = std::env::split_paths(&path)
        .map(|it| it.join("git"))
        .find(|it| it.is_file())
        .context("no git")?;
    let script = format!(
        "#!/bin/sh\n\
         arm='{0}/arm'\n\
         for it; do\n\
           if [ \"$it\" = --git-common-dir ] && [ -e \"$arm\" ]; then\n\
             mv \"$arm\" \"$arm.ran\"\n\
             env -u GIT_DIR -u GIT_WORK_TREE /bin/sh -eu \"$arm.ran\" >&2 || exit 1\n\
           fi\n\
         done\n\
         exec '{1}' \"$@\"\n",
        folder.path().display(),
        git.display()
    );
    let wrapper = folder.path().join("git");
    std::fs::write(&wrapper, script)?;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))?;
    Ok(folder)
}

#[tokio::test]
async fn work_that_comes_before_the_second_look_keeps_it() -> Result<()> {
    let came: &[(&str, Option<(&str, &str)>)] = &[
        ("true", None),
        (
            "git -C sub commit -q --allow-empty -m late; git -C sub reset -q --hard HEAD~1",
            Some(("sub", "submodule has commits not on a remote-tracking ref")),
        ),
        (
            "echo work > sub/inner/i; git -C sub/inner stash push -q",
            Some((
                "sub/inner",
                "submodule has commits not on a remote-tracking ref",
            )),
        ),
    ];
    for (work, expected) in came {
        let git = git_that_waits_for_the_removal()?;
        let folder = git.path().display();
        let path_variable = format!("{folder}:{}", std::env::var("PATH")?);
        let server = server_with(&[("PATH", &path_variable)]).await?;
        let path = with_submodules(&server)?;
        std::fs::write(git.path().join("arm"), format!("cd '{path}'\n{work}\n"))?;
        let said = removed(&server, WORKTREE).await;
        assert!(git.path().join("arm.ran").exists(), "{work}");
        let expected = expected.map(|(of, reason)| refusal(of, reason));
        assert_eq!(said, expected, "{work}");
        assert_eq!(Path::new(&path).exists(), expected.is_some(), "{work}");
    }
    Ok(())
}

/// The submodule `sub` is clean, and the ref `refs/t3/checkpoints/x/{name}` of
/// its repository has a file that no commit has, as the undo leaves it behind.
fn keeps_in_a_ref(name: &str, file: &str) -> String {
    format!(
        "echo {file} > sub/s; git -C sub add s; taken=$(git -C sub write-tree); \
         git -C sub reset -q --hard; \
         git -C sub update-ref refs/t3/checkpoints/x/{name} \
         $(git -C sub commit-tree -m kept $taken)"
    )
}

#[tokio::test]
async fn what_an_undo_still_keeps_keeps_the_worktree() -> Result<()> {
    let reason = "submodule has files that an undo kept and that were not pushed";
    // With what `talia-storage` calls a snapshot of an undo.
    for name in [
        "pre-rewind",
        "pre-rewind-2",
        "pre-rewind-now",
        "pre-rewind-back",
        "pre-rewind-begun-0a1b",
    ] {
        let server = server().await?;
        let path = with_submodules(&server)?;
        server.sh(&format!("cd {path}; {}", keeps_in_a_ref(name, "mine")))?;
        // Also for the cleanup of a thread that is gone.
        let removal = server.cleanup.remove(due(&server, &path)).await;
        let WorktreeRemoval::Kept(said) = removal else {
            panic!("{name}: {removal:?}");
        };
        assert!(said.contains(reason), "{name}: {said}");
        let said = removed(&server, WORKTREE).await;
        assert_eq!(said, Some(refusal("sub", reason)), "{name}");
    }
    // An undo that worked, its list of names, a checkpoint, and pushed files.
    let list = "git -C sub update-ref refs/t3/checkpoints/x/pre-rewind-ignored-0a1b \
                $(echo out | git -C sub hash-object -w --stdin)";
    for also in [
        keeps_in_a_ref("pre-rewind-done-0a1b", "mine"),
        keeps_in_a_ref("pre-rewind-again-0a1b", "mine"),
        keeps_in_a_ref("ordinal/1", "mine"),
        keeps_in_a_ref("pre-rewind", "s"),
        list.to_owned(),
    ] {
        let server = server().await?;
        let path = with_submodules(&server)?;
        server.sh(&format!("cd {path}; {also}"))?;
        assert_eq!(removed(&server, WORKTREE).await, None, "{also}");
        gone(&server, &path)?;
    }
    Ok(())
}

/// The main checkout gets the worktree's commit, and its own repositories of the
/// submodules.
const MAIN_TOO: &str = "git merge -q $(git -C WT rev-parse HEAD); \
                        git submodule --quiet update --init --recursive";

/// Two worktrees in which nobody did anything, and yet a commit of the
/// submodule's repository is on no remote-tracking ref.
const UNPUSHED_ONLY_BY_NAME: &[&str] = &[
    // The remote has a tag that is on no branch.
    "cd ROOT/sub; git checkout -q --detach; git commit -q --allow-empty -m tagged; \
     git tag v1; git checkout -q -; cd WT; git -C sub fetch -q --tags",
    // Only the last commit is cloned, and the recorded one is behind it.
    "cd ROOT/sub; git commit -q --allow-empty -m later; cd WT; \
     git config -f .gitmodules submodule.sub.url file://ROOT/sub; \
     git config -f .gitmodules submodule.sub.shallow true; git commit -qam shallow; \
     git submodule --quiet sync sub; git submodule --quiet deinit -f sub; \
     rm -rf \"$(git rev-parse --git-dir)/modules/sub\"; \
     git submodule --quiet update --init --recursive; \
     test $(git -C sub rev-parse --is-shallow-repository) = true",
];

#[tokio::test]
async fn a_commit_that_the_main_checkout_has_does_not_keep_it() -> Result<()> {
    let reason = "submodule has commits not on a remote-tracking ref";
    let own = "git -C WT/sub commit -q --allow-empty -m mine";
    let fetched = "git -C sub fetch -q WT/sub HEAD";
    for setup in UNPUSHED_ONLY_BY_NAME {
        for (then, goes) in [
            ("true".to_owned(), true),
            (own.to_owned(), false),
            // The main checkout has it, and only a snapshot of its own names it.
            (
                format!("{own}; {fetched}; git -C sub update-ref refs/t3/x FETCH_HEAD"),
                false,
            ),
            // It has the object, and no ref names it.
            (format!("{own}; {fetched}"), false),
            // Only a ref that passes names it.
            (
                format!(
                    "{own}; {fetched}; git -C sub update-ref refs/bisect/bad FETCH_HEAD; \
                     git -C WT commit -qam mine"
                ),
                false,
            ),
            (
                format!(
                    "{own}; {fetched}; git -C sub branch theirs FETCH_HEAD; \
                     git -C WT commit -qam theirs"
                ),
                true,
            ),
            // As above, but a fetch brings only the pointers of Git LFS.
            (
                format!(
                    "{own}; {fetched}; git -C sub branch theirs FETCH_HEAD; \
                     git -C WT commit -qam theirs; \
                     lfs=$(git -C WT/sub rev-parse --absolute-git-dir)/lfs/objects/ab/cd; \
                     mkdir -p $lfs; echo content > $lfs/abcd"
                ),
                false,
            ),
        ] {
            let server = server().await?;
            let path = with_submodules(&server)?;
            let at = |line: &str| line.replace("ROOT", &server.root).replace("WT", &path);
            server.sh(&at(setup))?;
            // The cleanup, which nobody asked for, keeps all of these.
            server.sh(&format!("cd repo; {}; {}", at(MAIN_TOO), at(&then)))?;
            let removal = server.cleanup.remove(due(&server, &path)).await;
            assert!(matches!(removal, WorktreeRemoval::Kept(_)), "{removal:?}");
            let said = removed(&server, WORKTREE).await;
            let expected = (!goes).then(|| refusal("sub", reason));
            assert_eq!(said, expected, "{setup}: {then}");
        }
    }
    // Without the submodule in the main checkout nobody else has the commit.
    let server = server().await?;
    let path = with_submodules(&server)?;
    let setup = UNPUSHED_ONLY_BY_NAME[0].replace("ROOT", &server.root);
    server.sh(&setup.replace("WT", &path))?;
    let said = removed(&server, WORKTREE).await;
    assert_eq!(said, Some(refusal("sub", reason)));
    Ok(())
}

/// A commit that only a log names, after `$d`, the folder of the repository.
const ONLY_IN_LOG: &str = "d=$(git -C sub rev-parse --absolute-git-dir); \
                           git -C sub commit -q --allow-empty -m only-here; \
                           c=$(git -C sub rev-parse HEAD); git -C sub reset -q --hard HEAD~1";

/// Git takes a log, a folder of branches or an object that it cannot read for
/// absent.
#[tokio::test]
async fn what_cannot_be_read_keeps_the_worktree() -> Result<()> {
    let reason = "submodule's branches, logs or objects cannot be read";
    // The commit alone in a pack of its own, or alone in its folder.
    let packed = format!(
        "{ONLY_IN_LOG}; name=$(echo $c | git -C sub pack-objects -q $d/objects/pack/pack); \
         mv $d/objects/pack/pack-$name.pack $d/objects/pack/pack-mine.pack; \
         mv $d/objects/pack/pack-$name.idx $d/objects/pack/pack-mine.idx; git -C sub prune-packed"
    );
    let loose = format!("{ONLY_IN_LOG}; test $(ls $d/objects/$(echo $c | cut -c1-2) | wc -l) = 1");
    for (work, of, closed) in [
        (
            "git -C sub commit -q --allow-empty -m only-here; git -C sub reset -q --hard HEAD~1",
            "sub",
            "logs/HEAD",
        ),
        (
            "git -C sub -c core.logAllRefUpdates=false branch a/mine \
             $(git -C sub commit-tree -m only-here 'HEAD^{tree}')",
            "sub",
            "refs/heads/a",
        ),
        (&*packed, "sub", "objects/pack/pack-mine.idx"),
        (&*loose, "sub", "objects/$(echo $c | cut -c1-2)"),
        // The whole repository of one that is not checked out.
        (
            "git -C sub submodule --quiet deinit inner",
            "sub/inner",
            "modules/inner",
        ),
    ] {
        let server = server().await?;
        // Nothing is unreadable to root.
        if server.output("id -u")?.trim() == "0" {
            return Ok(());
        }
        let path = with_submodules(&server)?;
        let script = format!(
            "cd {path}; {work}; echo \"$(git -C sub rev-parse --absolute-git-dir)/{closed}\""
        );
        let closed = std::path::PathBuf::from(server.output(&script)?.trim());
        let open = std::fs::metadata(&closed)?.permissions();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000))?;
        let said = removed(&server, WORKTREE).await;
        // Before anything can fail, or the folder stays in the way of its removal.
        let _ = std::fs::set_permissions(&closed, open);
        assert_eq!(said, Some(refusal(of, reason)), "{closed:?}");
    }
    Ok(())
}

/// Git cannot list the submodules then, so nothing is known.
#[tokio::test]
async fn a_submodule_gone_from_gitmodules_keeps_the_worktree() -> Result<()> {
    let server = server().await?;
    let path = with_submodules(&server)?;
    server.sh(&format!(
        "cd {path}; git config -f .gitmodules --remove-section submodule.sub; git commit -qam gone"
    ))?;
    let said = removed(&server, WORKTREE).await.context("removed")?;
    assert!(
        said.contains("(submodules could not be inspected)"),
        "{said}"
    );
    assert!(Path::new(&path).join("sub/s").exists());
    Ok(())
}
