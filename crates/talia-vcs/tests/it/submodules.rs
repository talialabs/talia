//! "Delete the worktree too?" where submodules are checked out: it goes when
//! they have nothing of their own, and else the refusal says which one has what.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anyhow::{Context as _, Result};
use serde_json::json;

use crate::cleanup::{own, server, server_with};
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
         git -C sub update-ref refs/t3/checkpoints/x \
         $(git -C sub commit-tree -m snapshot $(git -C sub write-tree))",
        // One that is not checked out any more, with nothing of its own.
        "git -C sub submodule --quiet deinit inner",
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

/// What is done in the worktree, the submodule that is named, and what is in it.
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
];

#[tokio::test]
async fn work_of_a_submodule_keeps_the_worktree_and_is_named() -> Result<()> {
    for (work, of, reason) in OWN_WORK {
        let server = server().await?;
        let path = with_submodules(&server)?;
        server.sh(&format!("cd {path}; {work}"))?;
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
            "echo work > sub/work",
            Some(("sub", "submodule has uncommitted changes (1 file)")),
        ),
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
