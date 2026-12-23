//! Private work arrives noted as private, also on a machine that has no remote
//! of the private repository.

use std::fs;
use std::path::Path;

use super::*;

const PRIVATE: &str = "https://source.tanstack.com/@acme/app.private.git";
const NAME: &str = "acme/app.private";

fn note_in(world: &World, folder: &Path, branch: &str) -> String {
    let key = format!("branch.{branch}.talia-private");
    let listed = world.git(folder, &["config", "--list"]);
    let mut values = listed.lines().filter_map(|line| line.split_once('='));
    let found = values.find(|(name, _)| *name == key);
    found.map(|(_, value)| value.to_owned()).unwrap_or_default()
}

/// The thread's branch is at work; the source says it is private.
fn private_work(how: &[&[&str]]) -> World {
    let world = World::new();
    world.work();
    for args in how {
        world.git(&world.source, args);
    }
    world
}

const NOTED: &[&str] = &["config", "branch.feature/move.talia-private", NAME];
const REMOTE: &[&str] = &["remote", "add", "acme", PRIVATE];

#[tokio::test]
async fn a_private_branch_arrives_noted() {
    let noted: &[&[&str]] = &[NOTED];
    let pushes: &[&[&str]] = &[
        REMOTE,
        &["config", "branch.feature/move.pushRemote", "acme"],
    ];
    let address: &[&[&str]] = &[&["config", "branch.feature/move.pushRemote", PRIVATE]];
    let follows: &[&[&str]] = &[REMOTE, &["config", "branch.feature/move.remote", "acme"]];
    for how in [noted, pushes, address, follows] {
        let world = private_work(how);
        let package = world.pack(Vec::new()).await.unwrap();
        let applied = world.apply(&package).await.unwrap();
        assert!(!applied.unnamed_private);
        let note = note_in(&world, &world.there, "feature/move");
        assert_eq!(note, NAME, "{how:?}");
        // The ref that said so does not stay.
        assert!(!world.refs_there().contains("refs/t3code"));
        let left = world.git(&world.source, &["for-each-ref", "refs/t3code"]);
        assert_eq!(left, "");
    }
}

#[tokio::test]
async fn a_subagents_branch_of_private_work_is_noted() {
    let world = private_work(&[]);
    let child = world.dir.path().join("child");
    let child_name = child.to_str().unwrap();
    let add = ["worktree", "add", "--quiet", "-b", "child", child_name];
    world.git(&world.source, &add);
    let key = "branch.child.talia-private";
    world.git(&world.source, &["config", key, NAME]);
    write(&child, "found.txt", "what the subagent found\n");
    let moved = "t3code/moved/01234567/0-child";
    let extra = Extra {
        cwd: Some(child_name.to_owned()),
        branch: moved.to_owned(),
    };
    let package = world.pack(vec![extra]).await.unwrap();
    world.apply(&package).await.unwrap();
    assert_eq!(note_in(&world, &world.there, moved), NAME);
    assert_eq!(note_in(&world, &world.there, "feature/move"), NAME);
}

#[tokio::test]
async fn an_ordinary_branch_arrives_without_a_setting_and_is_pushed() {
    let world = private_work(&[]);
    let package = world.pack(Vec::new()).await.unwrap();
    let config = world.there.join(".git/config");
    let before = fs::read_to_string(&config).unwrap();
    let applied = world.apply(&package).await.unwrap();
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
    let folder = Path::new(&applied.worktree_path);
    let settings = GitSettings::new(environment(world.dir.path()));
    let driver = GitDriver::new(settings, Arc::new(CountingUuids::default()));
    let pushed = driver.push_current_branch(folder, Some("feature/move"), None);
    pushed.await.unwrap();
    let remote = world.dir.path().join("remote.git");
    let head = world.git(&remote, &["rev-parse", "refs/heads/feature/move"]);
    assert_eq!(head, package.tip);
}

#[tokio::test]
async fn private_work_stays_noted_there_and_back() {
    let world = private_work(&[NOTED]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let there = Path::new(&applied.worktree_path);
    write(there, "more.txt", "done over there\n");
    world.commit(there, "Over there");
    // The note was lost here meanwhile; the branch is free to move.
    let unset = ["config", "--unset", "branch.feature/move.talia-private"];
    world.git(&world.source, &unset);
    world.git(&world.source, &["reset", "--quiet", "--hard"]);
    world.git(&world.source, &["clean", "--quiet", "-fdx"]);
    world.git(&world.source, &["switch", "--quiet", "main"]);
    let back = World {
        dir: tempfile::tempdir().unwrap(),
        source: there.to_owned(),
        there: world.source.clone(),
    };
    let package = back.pack(Vec::new()).await.unwrap();
    back.apply(&package).await.unwrap();
    assert_eq!(note_in(&back, &world.source, "feature/move"), NAME);
}

#[tokio::test]
async fn a_name_that_cannot_be_read_still_notes_the_branch() {
    let world = private_work(&[&[
        "config",
        "branch.feature/move.talia-private",
        "not a repository",
    ]]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    assert!(applied.unnamed_private);
    let note = note_in(&world, &world.there, "feature/move");
    assert_eq!(note, "unknown/unknown.private");
}

#[tokio::test]
async fn a_move_that_fails_leaves_no_note() {
    let world = private_work(&[NOTED]);
    let package = world.pack(Vec::new()).await.unwrap();
    let config = world.there.join(".git/config");
    let before = fs::read_to_string(&config).unwrap();
    write(&world.worktree(), "mine.txt", "not the move's\n");
    world.apply(&package).await.err().unwrap();
    let after = fs::read_to_string(&config).unwrap();
    // Git leaves the section's header when its last setting goes.
    assert!(!after.contains("talia-private"), "{before}\n{after}");
}

/// Only the note says here that the work is private.
#[tokio::test]
async fn private_work_that_arrived_is_not_pushed_without_the_private_remote() {
    let world = private_work(&[NOTED]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let folder = Path::new(&applied.worktree_path);
    let settings = GitSettings::new(environment(world.dir.path()));
    let driver = GitDriver::new(settings, Arc::new(CountingUuids::default()));
    let source = "refs/heads/feature/move";
    let looked =
        driver.refuse_private_commits(folder, source, Some("feature/move"), Some("origin"));
    let refused = looked.await.unwrap_err().to_string();
    assert!(refused.contains(NAME), "{refused}");
    let pushed = driver.push_current_branch(folder, Some("feature/move"), None);
    assert!(pushed.await.is_err());
    let remote = world.dir.path().join("remote.git");
    let heads = world.git(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(heads, "refs/heads/main");
}

/// What a push of the branch would do there: the refusal, if it is refused.
async fn push_refusal(world: &World, folder: &Path, branch: &str) -> Option<String> {
    let settings = GitSettings::new(environment(world.dir.path()));
    let driver = GitDriver::new(settings, Arc::new(CountingUuids::default()));
    let source = format!("refs/heads/{branch}");
    let looked = driver.refuse_private_commits(folder, &source, Some(branch), Some("origin"));
    looked.await.err().map(|error| error.to_string())
}

/// A branch with a commit of its own that git itself made from private work, as
/// an agent does in its terminal, is refused here, so it must be there too.
#[tokio::test]
async fn t165d_a_branch_made_by_hand_from_a_noted_one_stays_private_there() {
    let world = private_work(&[
        NOTED,
        &["switch", "--quiet", "-c", "by-hand"],
        &["commit", "--quiet", "--allow-empty", "-m", "more"],
    ]);
    let here = push_refusal(&world, &world.source, "by-hand").await;
    assert!(here.is_some(), "refused where it comes from");
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let folder = Path::new(&applied.worktree_path);
    let there = push_refusal(&world, folder, "by-hand").await;
    assert!(there.is_some(), "private commits may be pushed there");
}

#[tokio::test]
async fn t165d_a_branch_made_by_hand_from_the_private_remote_stays_private_there() {
    let world = private_work(&[
        REMOTE,
        &["update-ref", "refs/remotes/acme/pr", "HEAD"],
        &[
            "switch",
            "--quiet",
            "--no-track",
            "-c",
            "by-hand",
            "acme/pr",
        ],
        &["commit", "--quiet", "--allow-empty", "-m", "more"],
    ]);
    let here = push_refusal(&world, &world.source, "by-hand").await;
    assert!(here.is_some(), "refused where it comes from");
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let folder = Path::new(&applied.worktree_path);
    let there = push_refusal(&world, folder, "by-hand").await;
    assert!(there.is_some(), "private commits may be pushed there");
}

/// A thread on public work that had a subagent look at a private pull request.
#[tokio::test]
async fn t165d_a_private_subagent_does_not_make_the_threads_own_branch_private() {
    let world = private_work(&[]);
    let child = world.dir.path().join("child");
    let child_name = child.to_str().unwrap();
    let add = [
        "worktree", "add", "--quiet", "-b", "child", child_name, "main",
    ];
    world.git(&world.source, &add);
    world.git(
        &world.source,
        &["config", "branch.child.talia-private", NAME],
    );
    write(&child, "secret.txt", "of the private pull request\n");
    world.commit(&child, "Private");
    let here = push_refusal(&world, &world.source, "feature/move").await;
    assert_eq!(here, None, "pushed where it comes from");
    let moved = "t3code/moved/01234567/0-child";
    let extra = Extra {
        cwd: Some(child_name.to_owned()),
        branch: moved.to_owned(),
    };
    let package = world.pack(vec![extra]).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let folder = Path::new(&applied.worktree_path);
    assert!(push_refusal(&world, folder, moved).await.is_some());
    assert_eq!(push_refusal(&world, folder, "feature/move").await, None);
}

/// The same with the thread on `main`, which the other machine has too: what
/// the person commits there later is theirs to push.
#[tokio::test]
async fn t165d_a_private_subagent_leaves_main_there_alone() {
    let world = World::new();
    let child = world.dir.path().join("child");
    let child_name = child.to_str().unwrap();
    let add = ["worktree", "add", "--quiet", "-b", "child", child_name];
    world.git(&world.source, &add);
    world.git(
        &world.source,
        &["config", "branch.child.talia-private", NAME],
    );
    write(&child, "secret.txt", "of the private pull request\n");
    world.commit(&child, "Private");
    let extra = Extra {
        cwd: Some(child_name.to_owned()),
        branch: "t3code/moved/01234567/0-child".to_owned(),
    };
    let package = world.pack(vec![extra]).await.unwrap();
    world.apply(&package).await.unwrap();
    write(&world.there, "mine.txt", "public work of the person\n");
    world.commit(&world.there, "Mine");
    assert_eq!(push_refusal(&world, &world.there, "main").await, None);
}

/// Over a megabyte of settings, in a repository without anything private.
#[tokio::test]
async fn t165d_a_repository_with_many_branches_is_handed_off() {
    let world = private_work(&[]);
    let config = world.source.join(".git/config");
    let mut text = fs::read_to_string(&config).unwrap();
    for number in 0..24_000 {
        text.push_str(&format!(
            "[branch \"someone/feature-{number:06}\"]\n\tremote = origin\n"
        ));
    }
    fs::write(&config, text).unwrap();
    assert_eq!(
        push_refusal(&world, &world.source, "feature/move").await,
        None
    );
    if let Err(refused) = world.pack(Vec::new()).await {
        panic!("{}", refused.message);
    }
}

/// Bundles nobody's talia made: names that are no repository.
#[tokio::test]
async fn t165d_a_made_up_private_ref_writes_only_the_note() {
    for name in [
        "a/b/c.private",
        "x=y/z.private",
        "a'b/$(id).private",
        "nothing",
        "acme/app",
        "a\"b/c\".private",
    ] {
        let world = private_work(&[]);
        let package = world.pack(Vec::new()).await.unwrap();
        let prefix = format!("refs/t3code/handoff/{HANDOFF}");
        let bundle = world.dir.path().join("made.bundle");
        fs::write(&bundle, &package.bytes).unwrap();
        let bundle = bundle.to_str().unwrap();
        let all = format!("+{prefix}/*:{prefix}/*");
        world.git(&world.source, &["fetch", "--quiet", bundle, &all]);
        let marker = format!("{prefix}/private/{name}");
        world.git(&world.source, &["update-ref", &marker, &package.snapshot]);
        // One that is no part of this move.
        let other = "refs/heads/main2";
        world.git(&world.source, &["update-ref", other, &package.snapshot]);
        let format = "--format=%(refname)";
        let listed = world.git(&world.source, &["for-each-ref", format, &prefix]);
        let mut args = vec!["bundle", "create", "--quiet", bundle];
        args.extend(listed.lines());
        args.push(other);
        world.git(&world.source, &args);
        let bytes = fs::read(bundle).unwrap();
        let there = &world.there;
        world.git(there, &["config", "branch.main.pushRemote", "mine"]);
        let before = world.git(there, &["config", "--local", "--list"]);
        let refs = world.refs_there();
        let sent = Bundle {
            attachment_id: "pending-bundle".to_owned(),
            branch: package.branch.clone(),
            tip: package.tip.clone(),
            snapshot: package.snapshot.clone(),
        };
        let applied = world.apply_sent(&bytes, &sent, &[]).await.unwrap();
        assert!(applied.unnamed_private, "{name}");
        let after = world.git(there, &["config", "--local", "--list"]);
        let note = "branch.feature/move.talia-private=unknown/unknown.private";
        assert_eq!(after, format!("{before}\n{note}"), "{name}");
        let made = format!("refs/heads/feature/move {}\n", package.tip);
        assert_eq!(world.refs_there().replace(&made, ""), refs, "{name}");
    }
}

/// The branch is there with its own note and `pushRemote`; the move fails late.
#[tokio::test]
async fn t165d_a_failed_move_leaves_the_settings_of_a_branch_there() {
    for own in [
        Some("acme/other.private"),
        Some("unknown/unknown.private"),
        None,
    ] {
        let world = private_work(&[NOTED]);
        let there = &world.there;
        world.git(there, &["branch", "feature/move", "main"]);
        world.git(there, &["config", "branch.feature/move.pushRemote", "mine"]);
        if let Some(own) = own {
            let key = "branch.feature/move.talia-private";
            world.git(there, &["config", key, own]);
        }
        let before = world.git(there, &["config", "--local", "--list"]);
        let refs = world.refs_there();
        let package = world.pack(Vec::new()).await.unwrap();
        write(&world.worktree(), "mine.txt", "not the move's\n");
        world.apply(&package).await.err().unwrap();
        let after = world.git(there, &["config", "--local", "--list"]);
        assert_eq!(after, before, "{own:?}");
        assert_eq!(world.refs_there(), refs);
    }
}

/// A later move of the same thread, public by now, or the branch as sent: what
/// the person said of it there stays.
#[tokio::test]
async fn t165d_a_push_remote_there_is_kept_and_obeyed() {
    let world = private_work(&[NOTED]);
    let there = &world.there;
    world.git(there, &["branch", "feature/move", "main"]);
    let set = ["config", "branch.feature/move.pushRemote", "origin"];
    world.git(there, &set);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let folder = Path::new(&applied.worktree_path);
    let get = ["config", "--get", "branch.feature/move.pushRemote"];
    assert_eq!(world.git(folder, &get), "origin");
    assert_eq!(push_refusal(&world, folder, "feature/move").await, None);
}

fn child_of(world: &World, name: &str, how: &[&str]) -> (PathBuf, Extra) {
    let child = world.dir.path().join(name);
    let folder = child.to_str().unwrap();
    let mut add = vec!["worktree", "add", "--quiet"];
    let (options, start) = how.split_at(how.len() - 1);
    add.extend(options);
    add.push(folder);
    add.extend(start);
    world.git(&world.source, &add);
    write(&child, &format!("{name}.txt"), name);
    world.commit(&child, name);
    let extra = Extra {
        cwd: Some(folder.to_owned()),
        branch: format!("t3code/moved/01234567/{name}"),
    };
    (child, extra)
}

/// Each branch is judged by itself, a checkout on no branch too.
#[tokio::test]
async fn t165e_every_branch_arrives_with_what_it_is() {
    let world = private_work(&[
        REMOTE,
        &["update-ref", "refs/remotes/acme/pr", "HEAD"],
        &["branch", "other", "main"],
        &["config", "branch.other.talia-private", "else/where.private"],
    ]);
    let kids = [
        child_of(
            &world,
            "by-hand",
            &["--no-track", "-b", "by-hand", "acme/pr"],
        ),
        child_of(&world, "loose", &["--detach", "acme/pr"]),
        child_of(&world, "whose", &["other"]),
        child_of(&world, "plain", &["-b", "plain", "main"]),
    ];
    world.git(&world.source, &["reset", "--quiet", "--hard"]);
    world.git(&world.source, &["clean", "--quiet", "-fdx"]);
    world.git(&world.source, &["switch", "--quiet", "main"]);
    write(&world.source, "mine.txt", "public\n");
    let extras = kids.into_iter().map(|(_, extra)| extra).collect();
    let package = world.pack(extras).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    assert!(!applied.unnamed_private);
    let note = |name: &str| {
        let branch = format!("t3code/moved/01234567/{name}");
        note_in(&world, &world.there, &branch)
    };
    assert_eq!(note("by-hand"), NAME);
    assert_eq!(note("loose"), NAME);
    assert_eq!(note("whose"), "else/where.private");
    assert_eq!(note("plain"), "");
    assert_eq!(note_in(&world, &world.there, "main"), "");
}

/// The commands of a pack, without what the look's own reads are.
async fn commands(world: &World, trace: &Path) -> Vec<String> {
    let mut env = environment(world.dir.path());
    env.insert("GIT_TRACE".into(), trace.into());
    let ids = Arc::new(CountingUuids::default());
    let repo = Repo::new(GitDriver::new(GitSettings::new(env), ids).without_hooks());
    let thread = thread();
    let tip = world.git(&world.source, &["rev-parse", "HEAD"]);
    let request = PackRequest {
        thread: &thread,
        cwd: world.source.to_str().unwrap(),
        handoff_id: HANDOFF,
        confirming: false,
        extras: Vec::new(),
    };
    if let Err(refused) = pack_from(&repo, &world.source, &tip, request).await {
        panic!("{}", refused.message);
    }
    let text = fs::read_to_string(trace).unwrap();
    let built_in = text
        .lines()
        .filter_map(|line| line.split_once("trace: built-in: "));
    built_in.map(|(_, command)| command.to_owned()).collect()
}

/// Nothing private: only settings are read, never commits, refs or logs.
#[tokio::test]
async fn t165e_an_ordinary_repository_is_not_looked_into() {
    let forked: &[&[&str]] = &[
        &["remote", "add", "fork", "https://example.com/me/app.git"],
        &["config", "branch.feature/move.pushRemote", "fork"],
        &["update-ref", "refs/remotes/gone/pr", "HEAD"],
    ];
    for how in [&[] as &[&[&str]], forked] {
        let world = private_work(how);
        let trace = world.dir.path().join("trace");
        let commands = commands(&world, &trace).await;
        for command in &commands {
            println!("{command}");
        }
        let settings = commands.iter().filter(|it| it.contains("talia-private"));
        assert_eq!(settings.count(), 2, "the trace shows the look's reads");
        let looks = ["for-each-ref", "log -g", "rev-list --stdin"];
        for look in looks {
            assert!(!commands.iter().any(|it| it.contains(look)), "{look}");
        }
        // The ref that marks private work. `/private/` alone is in every path of
        // a Mac's temporary folder.
        let marked = format!("{HANDOFF}/private/");
        assert!(!commands.iter().any(|it| it.contains(&marked)));
    }
}

/// Settings that git itself stumbles over, in an ordinary repository.
#[tokio::test]
async fn t165e_an_ordinary_repository_with_an_odd_setting_is_handed_off() {
    let world = private_work(&[]);
    let config = world.source.join(".git/config");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("[branch \"odd\"]\n\ttalia-privates\n\tpushRemote\n");
    fs::write(&config, text).unwrap();
    let package = world.pack(Vec::new()).await;
    let package = package.unwrap_or_else(|refused| panic!("{}", refused.message));
    let applied = world.apply(&package).await.unwrap();
    assert!(!applied.unnamed_private);
    assert_eq!(note_in(&world, &world.there, "feature/move"), "");
}

/// Public work whose public remote is not called `origin`, beside a private
/// one: allowed where it comes from.
#[tokio::test]
#[ignore = "a limit: the move looks against origin, not where the branch goes"]
async fn t165e_public_work_without_an_origin_is_not_noted() {
    let ways: [&[&[&str]]; 2] = [
        &[&["remote", "rename", "origin", "public"], REMOTE],
        // The private repository is `origin`.
        &[
            &["remote", "rename", "origin", "public"],
            &["remote", "add", "origin", PRIVATE],
            &["config", "branch.feature/move.remote", "public"],
        ],
    ];
    let mut wrong = Vec::new();
    for (number, how) in ways.into_iter().enumerate() {
        let world = private_work(how);
        let there = if number == 0 { "acme/pr" } else { "origin/pr" };
        let private = world.git(
            &world.source,
            &["commit-tree", "main^{tree}", "-p", "main", "-m", "private"],
        );
        let full = format!("refs/remotes/{there}");
        world.git(&world.source, &["update-ref", &full, &private]);
        let settings = GitSettings::new(environment(world.dir.path()));
        let driver = GitDriver::new(settings, Arc::new(CountingUuids::default()));
        let source = "refs/heads/feature/move";
        let looked = driver.refuse_private_commits(
            &world.source,
            source,
            Some("feature/move"),
            Some("public"),
        );
        looked.await.unwrap();
        let package = world.pack(Vec::new()).await.unwrap();
        world.apply(&package).await.unwrap();
        let note = note_in(&world, &world.there, "feature/move");
        if !note.is_empty() {
            wrong.push((number, note));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A ref that names a branch the move does not bring touches no other branch.
#[tokio::test]
async fn t165e_a_made_up_branch_of_a_private_ref_is_not_noted() {
    let world = private_work(&[]);
    let package = world.pack(Vec::new()).await.unwrap();
    let prefix = format!("refs/t3code/handoff/{HANDOFF}");
    let bundle = world.dir.path().join("made.bundle");
    fs::write(&bundle, &package.bytes).unwrap();
    let bundle = bundle.to_str().unwrap();
    let all = format!("+{prefix}/*:{prefix}/*");
    world.git(&world.source, &["fetch", "--quiet", bundle, &all]);
    for branch in ["main", "x.talia-private=1", "feature/other"] {
        let marker = format!("{prefix}/private/{NAME}/{branch}");
        world.git(&world.source, &["update-ref", &marker, &package.snapshot]);
    }
    let format = "--format=%(refname)";
    let listed = world.git(&world.source, &["for-each-ref", format, &prefix]);
    let mut args = vec!["bundle", "create", "--quiet", bundle];
    args.extend(listed.lines());
    world.git(&world.source, &args);
    let bytes = fs::read(bundle).unwrap();
    let before = world.git(&world.there, &["config", "--local", "--list"]);
    let sent = Bundle {
        attachment_id: "pending-bundle".to_owned(),
        branch: package.branch.clone(),
        tip: package.tip.clone(),
        snapshot: package.snapshot.clone(),
    };
    let applied = world.apply_sent(&bytes, &sent, &[]).await.unwrap();
    assert!(applied.unnamed_private);
    let after = world.git(&world.there, &["config", "--local", "--list"]);
    let note = "branch.feature/move.talia-private=unknown/unknown.private";
    assert_eq!(after, format!("{before}\n{note}"));
}
