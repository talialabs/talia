//! A worktree of a thread, outside task folders, that git did not finish. Upstream
//! takes it for whole.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, ensure};
use serde_json::json;
use talia_kernel::{MissingWorktree, WantedWorktree};
use talia_model::{ProjectId, Thread, ThreadId};

use crate::fixture::Server;
use crate::restore::thread_at;

const UNFINISHED: &str = "git did not finish checking out this worktree. Move what is yours";
const HELD: &str = "git still holds the unfinished worktree of this thread";

/// A project whose repository has a file that git writes through the filter
/// `slow`, which does nothing until a test says what.
async fn server() -> Result<Server> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; cd repo; echo 'z.txt filter=slow' > .gitattributes; \
         echo first > a.txt; echo last > z.txt; git add .; git commit -qm one",
    )?;
    server.project("project", "repo", &json!([])).await?;
    Ok(server)
}

fn folder(name: &str) -> String {
    format!("other/worktrees/repo/{name}")
}

fn thread(server: &Server, name: &str) -> Result<Thread> {
    let worktree = format!("{}/{}", server.root, folder(name));
    thread_at("project", Some(name), &worktree)
}

/// Adds a worktree as this server does, and kills git while it fills it.
fn killed(server: &Server, name: &str) -> Result<()> {
    server.sh(&format!("git -C repo branch {name}"))?;
    // The checkout and the git that waits for it.
    let kill = "kill -9 $(ps -o ppid= -p $PPID) $PPID";
    server.sh(&format!("git -C repo config filter.slow.smudge '{kill}'"))?;
    let added = server.sh(&format!(
        "git -C repo worktree add -q --lock --reason t3-create-test ../{} {name}",
        folder(name)
    ));
    ensure!(added.is_err(), "git was not killed");
    server.sh("git -C repo config --unset filter.slow.smudge")?;
    let at = Path::new(&server.root).join(folder(name));
    ensure!(at.join(".git").is_file() && at.join("a.txt").is_file());
    ensure!(!at.join("z.txt").exists(), "a whole checkout");
    Ok(())
}

async fn refusal(server: &Server, thread: &Thread) -> Result<String> {
    match server.restores.restore(thread).await {
        Ok(()) => Err(anyhow!("it is not refused")),
        Err(error) => Ok(error.to_string()),
    }
}

async fn restore(server: &Server, thread: &Thread) -> Result<()> {
    let restored = server.restores.restore(thread).await;
    restored.map_err(|error| anyhow!("{error}"))
}

/// Does what the sentence says.
fn run_the_command(server: &Server, sentence: &str) -> Result<()> {
    let command = sentence.split('`').nth(1).context("a command")?;
    server.sh(command)
}

fn files(server: &Server, folder: &str) -> Result<String> {
    server.output(&format!(
        "cd {folder}; find . -type f | sort | xargs cat 2>/dev/null; find . | sort"
    ))
}

fn is_whole(server: &Server, name: &str) -> Result<()> {
    server.sh(&format!(
        "cd {}; [ $(git branch --show-current) = {name} ]; [ $(cat z.txt) = last ]; \
         [ -z \"$(git status --porcelain)\" ]",
        folder(name)
    ))
}

#[tokio::test]
async fn a_half_worktree_is_left_to_a_person() -> Result<()> {
    let server = server().await?;
    killed(&server, "one")?;
    let thread = thread(&server, "one")?;
    let at = Path::new(&server.root).join(folder("one"));
    let kept = files(&server, &folder("one"))?;

    let said = refusal(&server, &thread).await?;
    assert!(said.starts_with(UNFINISHED), "{said}");
    let command = format!(
        "`git -C '{}/repo' worktree remove -f -f '{}'` removes it, and the next message",
        server.root,
        at.display()
    );
    assert!(said.contains(&command), "{said}");
    server.sh(&format!("mkdir {}/sub", folder("one")))?;
    for inside in [at.clone(), at.join("sub")] {
        let why = server.restores.unfinished(&inside).await;
        assert!(why.is_some_and(|it| it.starts_with(UNFINISHED)));
    }
    let missing = server.restores.missing_for_undo(&thread, true).await;
    assert!(
        matches!(missing, Some(MissingWorktree::SetAside)),
        "{missing:?}"
    );
    let undone = server.restores.make_again_for_undo(
        &thread,
        MissingWorktree::SetAside,
        None,
        crate::undo::only_attempt(),
    );
    let why = undone.await.map(|_| ()).expect_err("no undo").to_string();
    assert!(why.contains("worktree remove -f -f"), "{why}");
    server.sh(&format!("rmdir {}/sub", folder("one")))?;
    assert_eq!(files(&server, &folder("one"))?, kept);

    run_the_command(&server, &said)?;
    assert!(!at.exists());
    restore(&server, &thread).await?;
    is_whole(&server, "one")
}

/// The folder is gone, or has nothing of a checkout, and git still has the record.
#[tokio::test]
async fn so_is_what_git_still_holds() -> Result<()> {
    let server = server().await?;
    killed(&server, "one")?;
    let thread = thread(&server, "one")?;
    let at = Path::new(&server.root).join(folder("one"));
    server.sh(&format!("mv {} moved", folder("one")))?;
    let kept = files(&server, "moved")?;

    let said = refusal(&server, &thread).await?;
    assert!(said.starts_with(HELD), "{said}");
    assert!(!said.contains("Move that folder"), "{said}");
    assert!(!at.exists());

    // As a git that was killed before it wrote `.git` leaves it.
    std::fs::create_dir(&at)?;
    let with_folder = refusal(&server, &thread).await?;
    assert!(
        with_folder.contains("Move that folder away, then "),
        "{with_folder}"
    );
    assert!(at.is_dir());
    std::fs::remove_dir(&at)?;

    run_the_command(&server, &said)?;
    restore(&server, &thread).await?;
    is_whole(&server, "one")?;
    assert_eq!(files(&server, "moved")?, kept);
    Ok(())
}

/// A person's lock on a worktree that is gone is git's to tell of.
#[tokio::test]
async fn a_persons_lock_on_a_gone_worktree_is_told_as_git_does() -> Result<()> {
    let server = server().await?;
    server.sh(&format!(
        "git -C repo worktree add -q -b one ../{0}; git -C repo worktree lock --reason mine ../{0}; \
         rm -rf {0}",
        folder("one")
    ))?;
    let said = refusal(&server, &thread(&server, "one")?).await?;
    let start = "Could not recreate the worktree for branch 'one' at ";
    assert!(said.starts_with(start), "{said}");
    Ok(())
}

#[tokio::test]
async fn whole_worktrees_are_not_refused() -> Result<()> {
    let server = server().await?;
    let cases = [
        ("locked", "", "git worktree lock --reason mine ."),
        (
            "locked-bare",
            "--no-checkout",
            "git worktree lock --reason mine .",
        ),
        (
            "at-work",
            "",
            "touch \"$(git rev-parse --git-dir)/index.lock\"",
        ),
        ("unfilled", "--no-checkout", "true"),
        ("not-unlocked", "--lock --reason t3-create-test", "true"),
        ("new-lock", "", "git worktree lock ."),
        // A first `git add` in it that was killed.
        (
            "add-killed",
            "--no-checkout",
            "touch \"$(git rev-parse --git-dir)/index.lock\"; echo mine > mine.txt",
        ),
    ];
    for (name, how, then) in cases {
        server.sh(&format!(
            "git -C repo worktree add -q {how} -b {name} ../{0}; cd {0}; {then}",
            folder(name)
        ))?;
        let at = Path::new(&server.root).join(folder(name));
        let kept = files(&server, &folder(name))?;
        assert_eq!(server.restores.unfinished(&at).await, None, "{name}");
        restore(&server, &thread(&server, name)?).await?;
        assert_eq!(files(&server, &folder(name))?, kept, "{name}");
    }
    // One that this server did not make and would not make again, as an imported
    // thread has it, and a folder of no repository.
    server.sh("git -C repo worktree add -q -b elsewhere ../mine/elsewhere; mkdir plain")?;
    for folder in ["mine/elsewhere", "repo", "plain", "nothing/here"] {
        let at = Path::new(&server.root).join(folder);
        assert_eq!(server.restores.unfinished(&at).await, None, "{folder}");
    }
    Ok(())
}

/// Outside the folders for worktrees nothing makes it again, and the sentence
/// does not say so.
#[tokio::test]
async fn a_half_worktree_of_a_persons_own_is_not_promised_back() -> Result<()> {
    let server = server().await?;
    server.sh(
        "git -C repo branch one; git -C repo config filter.slow.smudge \
               'kill -9 $(ps -o ppid= -p $PPID) $PPID'",
    )?;
    assert!(
        server
            .sh("git -C repo worktree add -q --lock --reason t3-create-x ../mine one")
            .is_err()
    );
    let at = Path::new(&server.root).join("mine");
    let said = server.restores.unfinished(&at).await.context("refused")?;
    assert!(
        said.contains("removes it. If git is still at work"),
        "{said}"
    );
    Ok(())
}

#[tokio::test]
async fn a_worktree_that_is_being_made_is_waited_for() -> Result<()> {
    let server = server().await?;
    server.sh("mkfifo up go")?;
    let hang = format!("echo up > {0}/up; read x < {0}/go; cat", server.root);
    server.sh(&format!("git -C repo config filter.slow.smudge '{hang}'"))?;
    let wanted = WantedWorktree {
        base_ref: "main".to_owned(),
        branch: Some("made".to_owned()),
        ..WantedWorktree::default()
    };
    let project = ProjectId::new("project")?;
    let launches = &server.launches;
    let attempt = launches.begin(&ThreadId::new("thread:one")?, &project, wanted);
    let up = format!("{}/up", server.root);
    let is_up = tokio::task::spawn_blocking(move || std::fs::read_to_string(up));
    let making = attempt.create();
    tokio::pin!(making);
    tokio::select! {
        _ = &mut making => return Err(anyhow!("it did not wait")),
        up = is_up => up??,
    };
    let list = server.output("git -C repo worktree list --porcelain")?;
    let last = list
        .lines()
        .rev()
        .find_map(|it| it.strip_prefix("worktree "));
    let at = Path::new(last.context("a worktree")?).to_owned();

    let restores = server.restores.clone();
    let folder = at.clone();
    let asked = tokio::spawn(async move { restores.unfinished(&folder).await });
    // Longer than it takes to look when nothing makes it wait.
    for _ in 0..20 {
        server.restores.unfinished(server.root.as_ref()).await;
    }
    assert!(!asked.is_finished(), "it did not wait");
    // Not for good: after half a minute it is refused, with no command that
    // would take the worktree from under its making.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    let said = tokio::time::timeout(Duration::from_secs(10), asked).await??;
    let still = "This worktree is still being made. Try again when it is done.";
    assert_eq!(said.as_deref(), Some(still));
    // Nor is it removed with a command named.
    let there = at.clone();
    let removal = remove(&server, &there);
    tokio::pin!(removal);
    let said = loop {
        let looks = async {
            for _ in 0..20 {
                server.restores.unfinished(server.root.as_ref()).await;
            }
        };
        tokio::select! {
            said = &mut removal => break said?,
            () = looks => {}
        }
        // In small steps, so that no git command of the removal runs into its
        // own limit.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(2)).await;
        tokio::time::resume();
    };
    let stays = "This worktree is still being made, so it stays.";
    assert_eq!(said.as_deref(), Some(stays));

    let restores = server.restores.clone();
    let asked = tokio::spawn(async move { restores.unfinished(&at).await });
    for _ in 0..20 {
        server.restores.unfinished(server.root.as_ref()).await;
    }
    assert!(!asked.is_finished(), "it did not wait");
    let go = format!("{}/go", server.root);
    let go = tokio::task::spawn_blocking(move || std::fs::write(go, "\n"));
    let (made, go) = tokio::join!(making, go);
    go??;
    made.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(asked.await?, None);
    Ok(())
}

#[tokio::test]
async fn a_half_worktree_that_lost_its_git_file_is_refused() -> Result<()> {
    let server = server().await?;
    killed(&server, "one")?;
    let thread = thread(&server, "one")?;
    // As a git leaves it that is killed while it removes the tree.
    std::fs::remove_file(Path::new(&server.root).join(folder("one")).join(".git"))?;
    let kept = files(&server, &folder("one"))?;

    let said = refusal(&server, &thread).await?;
    assert!(said.starts_with(HELD), "{said}");
    assert!(
        said.contains("Move that folder away, then `git -C"),
        "{said}"
    );
    // A terminal there, and a file saved there.
    let at = Path::new(&server.root).join(folder("one"));
    server.sh(&format!("mkdir {}/sub", folder("one")))?;
    for inside in [at.clone(), at.join("sub")] {
        assert_eq!(
            server.restores.unfinished(&inside).await,
            Some(said.clone())
        );
    }
    server.sh(&format!("rmdir {}/sub", folder("one")))?;
    assert_eq!(files(&server, &folder("one"))?, kept);

    server.sh(&format!("mv {} moved", folder("one")))?;
    run_the_command(&server, &said)?;
    restore(&server, &thread).await?;
    is_whole(&server, "one")
}

/// As this server's checkout cache leaves one that it was killed in, and a sparse
/// worktree between `worktree add` and `checkout`: our lock and no index.
#[tokio::test]
async fn our_lock_without_an_index_is_refused() -> Result<()> {
    let server = server().await?;
    for (name, then) in [
        ("cloned", "cp ../../../../repo/a.txt ."),
        (
            "sparse",
            "echo '/a.txt' | git sparse-checkout set --no-cone --stdin",
        ),
    ] {
        server.sh(&format!(
            "git -C repo worktree add -q --no-checkout --lock --reason t3-create-x -b {name} \
             ../{0}; cd {0}; {then}",
            folder(name)
        ))?;
        let at = Path::new(&server.root).join(folder(name));
        let said = refusal(&server, &thread(&server, name)?).await?;
        assert!(said.starts_with(UNFINISHED), "{name}: {said}");
        assert!(server.restores.unfinished(&at).await.is_some(), "{name}");
    }
    Ok(())
}

/// The lock that says so is on a sparse worktree of a branch that was there too,
/// from before git fills it.
#[tokio::test]
async fn a_sparse_worktree_made_again_is_locked_while_git_fills_it() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server.sh(
        "git init -q repo; cd repo; echo 'z.txt filter=slow' > .gitattributes; \
         echo first > a.txt; echo last > z.txt; printf '/*\\n' > patterns; \
         echo '{\"worktreeSparsePatternsPath\":\"patterns\"}' > t3.json; \
         git add .; git commit -qm one; git branch one",
    )?;
    server.project("project", "repo", &json!([])).await?;
    let see = format!(
        "cat \"$(git rev-parse --git-dir)/locked\" >> {0}/seen; cat",
        server.root
    );
    server.sh(&format!("git -C repo config filter.slow.smudge '{see}'"))?;
    restore(&server, &thread(&server, "one")?).await?;
    let seen = server.output("cat seen")?;
    assert!(seen.starts_with("t3-create-"), "{seen}");
    // And it is taken off again.
    let list = server.output("git -C repo worktree list --porcelain")?;
    assert!(!list.contains("locked"), "{list}");
    Ok(())
}

/// git translates what it writes into its lock, and then the `index.lock` that a
/// killed checkout leaves beside it is the only sign.
#[tokio::test]
async fn a_half_worktree_of_a_translated_git_is_refused() -> Result<()> {
    let server = server().await?;
    killed(&server, "one")?;
    let thread = thread(&server, "one")?;
    server.sh("echo initialisiere > repo/.git/worktrees/one/locked")?;
    server.sh("touch repo/.git/worktrees/one/index.lock")?;
    let said = refusal(&server, &thread).await?;
    assert!(said.starts_with(UNFINISHED), "{said}");
    Ok(())
}

/// Where git is told to take no bare repository that is not named, the command
/// names it.
#[tokio::test]
async fn the_command_works_for_a_bare_repository_that_git_must_be_told_of() -> Result<()> {
    let server = server().await?;
    server.sh(
        "git config --global safe.bareRepository explicit; git clone -q --bare repo bare.git; \
         git --git-dir=bare.git branch one; \
         git --git-dir=bare.git config filter.slow.smudge 'kill -9 $(ps -o ppid= -p $PPID) $PPID'",
    )?;
    let added = server.sh(&format!(
        "git --git-dir=bare.git worktree add -q --lock --reason t3-create-x {}/mine one",
        server.root
    ));
    ensure!(added.is_err(), "git was not killed");
    let at = Path::new(&server.root).join("mine");
    let said = server.restores.unfinished(&at).await.context("refused")?;
    let named = format!("`git --git-dir='{}/bare.git' worktree remove", server.root);
    assert!(said.contains(&named), "{said}");
    run_the_command(&server, &said)?;
    assert!(!at.exists());
    Ok(())
}

/// What the removal of the worktree at `at` says, when somebody asks for it
/// with its thread.
async fn remove(server: &Server, at: &Path) -> Result<Option<String>> {
    let cwd = format!("{}/repo", server.root);
    let payload = json!({ "cwd": cwd, "path": at.to_str(), "force": true });
    let exit = server.call("vcs.removeWorktree", payload).await;
    let said = exit["cause"][0]["error"]["message"].as_str();
    ensure!(said.is_some() || exit["_tag"] == "Success", "{exit}");
    Ok(said.map(str::to_owned))
}

#[tokio::test]
async fn the_removal_of_a_half_worktree_names_the_command_that_works() -> Result<()> {
    let server = server().await?;
    killed(&server, "one")?;
    let at = Path::new(&server.root).join(folder("one"));

    let said = remove(&server, &at).await?.context("it is removed")?;
    assert!(said.starts_with(UNFINISHED), "{said}");
    let command = format!(
        "`git -C '{}/repo' worktree remove -f -f '{}'` removes it. ",
        server.root,
        at.display()
    );
    assert!(said.contains(&command), "{said}");
    assert!(at.exists());

    run_the_command(&server, &said)?;
    assert!(!at.exists());
    Ok(())
}

#[tokio::test]
async fn the_removal_of_a_locked_worktree_names_no_command() -> Result<()> {
    let server = server().await?;
    let at = Path::new(&server.root).join(folder("one"));
    server.sh(&format!(
        "git -C repo worktree add -q -b one ../{}",
        folder("one")
    ))?;
    for (lock, sentence) in [
        ("", "The worktree is locked, so it stays."),
        (
            "--reason 'on a stick'",
            "The worktree is locked, so it stays. Lock reason: on a stick",
        ),
        // Latin-1.
        (
            "--reason \"$(printf 'caf\\351')\"",
            "The worktree is locked, so it stays. Lock reason: caf\u{fffd}",
        ),
    ] {
        server.sh(&format!(
            "git -C repo worktree lock {lock} ../{}",
            folder("one")
        ))?;
        // With nothing unsaved, and with something.
        for work in ["true", "echo mine > kept"] {
            server.sh(&format!("cd {}; {work}", folder("one")))?;
            let said = remove(&server, &at).await?;
            assert_eq!(said.as_deref(), Some(sentence));
        }
        server.sh(&format!(
            "rm {0}/kept; git -C repo worktree unlock ../{0}",
            folder("one")
        ))?;
    }

    // Unlocked and with unsaved work: the sentence as it was.
    server.sh(&format!("echo mine > {}/kept", folder("one")))?;
    let said = remove(&server, &at).await?.context("it is removed")?;
    assert!(said.ends_with("`git worktree remove --force`."), "{said}");
    Ok(())
}

/// git-annex leaves a link to git's record where git wrote the `.git` file, and
/// the lock is as much a person's there.
#[tokio::test]
async fn the_removal_of_a_locked_annexed_worktree_names_no_command() -> Result<()> {
    let server = server().await?;
    let at = Path::new(&server.root).join(folder("one"));
    server.sh(&format!(
        "git -C repo worktree add -q -b one --lock --reason 'on a stick' ../{0}; cd {0}; \
         record=$(git rev-parse --absolute-git-dir); rm .git; ln -s \"$record\" .git",
        folder("one")
    ))?;
    ensure!(at.join(".git").is_symlink() && at.join(".git").is_dir());

    let said = remove(&server, &at).await?;
    let sentence = "The worktree is locked, so it stays. Lock reason: on a stick";
    assert_eq!(said.as_deref(), Some(sentence));
    assert!(at.join(".git").is_symlink() && at.join("z.txt").is_file());

    // Unlocked, it goes.
    server.sh(&format!("git -C repo worktree unlock ../{}", folder("one")))?;
    assert_eq!(remove(&server, &at).await?, None);
    assert!(!at.exists());
    Ok(())
}

/// A kill between the end of the checkout and the unlock.
#[tokio::test]
async fn the_removal_of_a_whole_worktree_locked_in_making_names_the_unlock() -> Result<()> {
    let server = server().await?;
    for (name, reason) in [("one", "t3-create-test"), ("two", "initializing")] {
        for dirty in [false, true] {
            let name = format!("{name}-{dirty}");
            let at = Path::new(&server.root).join(folder(&name));
            server.sh(&format!(
                "git -C repo worktree add -q -b {name} --lock --reason {reason} ../{}",
                folder(&name)
            ))?;
            if dirty {
                server.sh(&format!("echo mine > {}/kept", folder(&name)))?;
            }

            let said = remove(&server, &at).await?.context("it is removed")?;
            let expected = format!(
                "The worktree is locked, so it stays. Lock reason: {reason}. If its making \
                 was cut off, make sure that git and its hooks have stopped and save your \
                 work, then run `git -C '{repo}' worktree unlock '{at}'` and \
                 `git -C '{repo}' worktree remove '{at}'`.",
                repo = format_args!("{}/repo", server.root),
                at = at.display()
            );
            assert_eq!(said, expected);
            assert!(at.exists());

            let commands: Vec<&str> = said.split('`').skip(1).step_by(2).collect();
            let [unlock, take] = commands[..] else {
                return Err(anyhow!("not two commands: {said}"));
            };
            server.sh(unlock)?;
            let taken = server.sh(take);
            if dirty {
                assert!(taken.is_err(), "git removed a new file");
                assert!(at.join("kept").exists());
                let said = remove(&server, &at).await?.context("unsaved work went")?;
                assert!(said.ends_with("`git worktree remove --force`."), "{said}");
            } else {
                taken?;
                assert!(!at.exists());
            }
        }
    }
    Ok(())
}

/// `git worktree add <branch>` has zeros in HEAD for a moment, before it names
/// the branch that the creation could be waited for by.
#[tokio::test]
async fn at_a_head_of_zeros_it_looks_again() -> Result<()> {
    let server = server().await?;
    killed(&server, "one")?;
    let at = Path::new(&server.root).join(folder("one"));
    let record = format!("{}/repo/.git/worktrees/one", server.root);
    server.sh(&format!("printf '%040d\\n' 0 > {record}/HEAD"))?;
    // One that was killed just then stays so: refused, with the way out.
    let said = server.restores.unfinished(&at).await;
    assert!(said.is_some_and(|it| it.starts_with(UNFINISHED)));

    tokio::time::pause();
    let (hold, held) = std::sync::mpsc::channel::<()>();
    // The clock stands while a blocking task runs.
    let held = tokio::task::spawn_blocking(move || held.recv());
    let restores = server.restores.clone();
    let asked_of = at.clone();
    let asked = tokio::spawn(async move { restores.unfinished(&asked_of).await });
    for _ in 0..20 {
        server.restores.unfinished(server.root.as_ref()).await;
    }
    assert!(!asked.is_finished(), "it did not look again");
    // Meanwhile git goes on: the branch, then the index.
    std::fs::write(format!("{record}/HEAD"), "ref: refs/heads/one\n")?;
    server.sh(&format!(
        "rm -f {record}/index.lock; git -C {} reset -q",
        folder("one")
    ))?;
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(asked.await?, None);
    drop(hold);
    let _ = held.await?;
    Ok(())
}
