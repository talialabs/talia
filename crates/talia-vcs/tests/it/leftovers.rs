//! What the next cleanup does about a removal that ended half-way.

use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};
use talia_kernel::{Finishing, WorktreeRemoval};

use crate::cleanup::{due, own, server};
use crate::fixture::Server;

const METADATA_GONE: &str = "deleted git metadata an earlier cleanup left behind";
const FINISHED: &str = "finished an interrupted removal";
const CHANGES: &str = "which have changes since";
const WORKED: &str = "which somebody has worked with since";
const PUT_BACK: &str = "an interrupted removal had moved some of its files, which are put back";

fn file(server: &Server) -> String {
    format!("{}/../state/storage-cleanup-leftovers.json", server.base)
}

fn notes(server: &Server) -> Result<Vec<Value>> {
    match std::fs::read_to_string(file(server)) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(_) => Ok(Vec::new()),
    }
}

async fn finish(server: &Server, dry_run: bool) -> Result<Vec<(Finishing, String)>> {
    let finished = server.cleanup.finish(dry_run).await;
    let finished = finished.map_err(|error| anyhow!("{error}"))?;
    Ok(finished
        .into_iter()
        .map(|it| {
            assert_eq!(it.entry["path"], own(server, "wt"));
            (it.outcome, it.reason)
        })
        .collect())
}

fn identity(path: &str) -> Result<Value> {
    let found = std::fs::symlink_metadata(path)?;
    let born = found.created()?.duration_since(UNIX_EPOCH)?.as_nanos();
    Ok(json!(format!("{}:{}:{born}", found.dev(), found.ino())))
}

/// The note of a removal of `wt` as the server writes it right before the folder
/// moves, for a server that is killed at a moment of the test's choice.
fn killed(server: &Server) -> Result<Value> {
    let path = own(server, "wt");
    let metadata = format!("{}/repo/.git/worktrees/wt", server.root);
    let index = std::fs::symlink_metadata(format!("{metadata}/index"))?;
    let note = json!({
        "adminDir": metadata,
        "entry": { "path": path },
        "mine": {
            "path": path,
            "aside": format!("{path}.removing-0a1b2c"),
            "seen": {
                "folder": identity(&path)?,
                "metadata": identity(&metadata)?,
                "head": std::fs::read_to_string(format!("{metadata}/HEAD"))?,
                "index": [index.mtime(), index.mtime_nsec(), index.size()],
            },
        },
    });
    std::fs::write(file(server), json!([note]).to_string())?;
    Ok(note)
}

/// In the folder of the worktrees, with `$wt`, `$aside`, `$repo` and `$git`, the
/// metadata. `moved` does what a removal does before it deletes: it moves all
/// files into a new folder.
fn sh(server: &Server, line: &str) -> Result<()> {
    let folder = own(server, "");
    let root = &server.root;
    server
        .sh(&format!(
            "cd {folder}; wt={folder}wt; aside=$wt.removing-0a1b2c; repo={root}/repo; \
             git=$repo/.git/worktrees/wt; \
             moved() {{ mkdir $aside; find wt -mindepth 1 -maxdepth 1 -exec sh -c 'mv \"$@\" \"$0\"' $aside {{}} +; rmdir wt; }}; \
             rel() {{ perl -MCwd=abs_path -MFile::Spec -e 'print File::Spec->abs2rel(abs_path($ARGV[0]), abs_path($ARGV[1])), qq(\\n)' \"$1\" \"$2\"; }}; \
             {line}"
        ))
        .with_context(|| line.to_owned())
}

/// All the files are gone, and git could not delete its own.
#[tokio::test]
async fn metadata_that_git_could_not_delete_goes_with_the_next_cleanup() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    sh(&server, "chmod 555 $git/..")?;
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    assert!(matches!(outcome, WorktreeRemoval::Failed(_)), "{outcome:?}");
    sh(
        &server,
        "test ! -e $wt; test -d $git; test $(ls | wc -l) = 1; \
         test $(ls -A wt.removing-*) = .git",
    )?;
    let [note] = &notes(&server)?[..] else {
        panic!("{:?}", notes(&server));
    };
    assert_eq!(note["entry"], json!({ "path": path }));

    let failed = finish(&server, false).await?;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, Finishing::Failed, "{failed:?}");
    assert!(failed[0].1.contains("could not be deleted"), "{failed:?}");
    sh(&server, "chmod 755 $git/..")?;
    let gone = vec![(Finishing::Removed, METADATA_GONE.to_owned())];
    assert_eq!(finish(&server, true).await?, gone);
    sh(&server, "test -d $git")?;
    assert_eq!(notes(&server)?.len(), 1);
    assert_eq!(finish(&server, false).await?, gone);
    sh(
        &server,
        "test ! -e $git; test $(ls | wc -l) = 0; git -C $repo rev-parse -q --verify feature",
    )?;
    assert_eq!(finish(&server, false).await?, []);
    assert!(!Path::new(&file(&server)).exists());
    Ok(())
}

/// A removal that ended leaves no note, whether the folder went or stayed.
#[tokio::test]
async fn a_whole_removal_leaves_no_note() -> Result<()> {
    let server = server().await?;
    let path = own(&server, "wt");
    // Its files cannot be moved.
    sh(
        &server,
        "mkdir wt/ignored; touch wt/ignored/x; chmod 555 wt/ignored",
    )?;
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    assert!(matches!(outcome, WorktreeRemoval::Failed(_)), "{outcome:?}");
    sh(
        &server,
        "chmod 755 wt/ignored; test -e wt/a; test -e wt/ignored/x; test $(ls | wc -l) = 1",
    )?;
    assert_eq!(notes(&server)?, Vec::<Value>::new());
    let outcome = server.cleanup.remove(due(&server, &path)).await;
    assert!(matches!(outcome, WorktreeRemoval::Removed { .. }));
    assert_eq!(notes(&server)?, Vec::<Value>::new());
    Ok(())
}

/// What the server was doing when it was killed, what it says of that, and how
/// it is afterwards. A dry run says the same and does nothing.
#[tokio::test]
async fn a_killed_removal_is_finished_or_taken_back() -> Result<()> {
    const PARTLY: &str = "mkdir $aside; mv wt/a wt/.gitignore wt/d $aside";
    let states = [
        ("true", None, "test -e wt/a; test -d $git"),
        ("mkdir $aside", None, "test -e wt/a; test ! -e $aside"),
        (
            PARTLY,
            Some((Finishing::Kept, PUT_BACK)),
            "test -e wt/a; test -e wt/d/e/f; test ! -e $aside; test -z \"$(git -C wt status -s)\"",
        ),
        // Half of a folder too.
        (
            "mkdir -p $aside/d/e; mv wt/d/e/f $aside/d/e",
            Some((Finishing::Kept, PUT_BACK)),
            "test -e wt/d/e/f; test -e wt/d/g; test ! -e $aside",
        ),
        // All but for the folder itself.
        (
            "mkdir $aside; mv wt/a wt/.gitignore wt/d wt/.git $aside",
            Some((Finishing::Kept, PUT_BACK)),
            "test -e wt/a; test ! -e $aside; test -z \"$(git -C wt status -s)\"",
        ),
        (
            "moved",
            Some((Finishing::Removed, FINISHED)),
            "test ! -e wt; test ! -e $aside; test ! -e $git",
        ),
        // Before git forgot the worktree, after it, and between the last two steps.
        (
            "moved; rm -r $aside/a $aside/.gitignore $aside/d",
            Some((Finishing::Removed, METADATA_GONE)),
            "test ! -e wt; test ! -e $aside; test ! -e $git",
        ),
        (
            "moved; rm -r $aside/a $aside/.gitignore $aside/d $git",
            None,
            "test ! -e wt; test ! -e $aside",
        ),
        (
            "moved; rm -r $aside $git; mkdir $aside",
            None,
            "test ! -e wt; test ! -e $aside",
        ),
        // Some of it is deleted already.
        (
            "moved; rm -r $aside/a $aside/d",
            Some((Finishing::Removed, FINISHED)),
            "test ! -e wt; test ! -e $aside; test ! -e $git; \
             test $(git -C $repo worktree list | wc -l) = 1",
        ),
        // Another folder is there by now.
        (
            "moved; mkdir wt; echo new > wt/a",
            Some((Finishing::Removed, FINISHED)),
            "test $(cat wt/a) = new; test ! -e $aside",
        ),
        // The user made a worktree there again, and git gave it the old name.
        (
            "moved; git -C $repo worktree prune; \
             git -C $repo worktree add -q $wt feature; echo new > wt/a",
            Some((Finishing::Removed, FINISHED)),
            "test $(cat wt/a) = new; test ! -e $aside; git -C wt status -s | grep -q a",
        ),
        // The same in the folder itself, which was still there.
        (
            "mkdir $aside; find wt -mindepth 1 -maxdepth 1 -exec sh -c 'mv \"$@\" \"$0\"' $aside {} +; \
             git -C $repo worktree prune; git -C $repo worktree add -q $wt feature",
            Some((Finishing::Removed, FINISHED)),
            "test ! -e $aside; test -e wt/a; test -z \"$(git -C wt status -s)\"",
        ),
        // The user put all back, from a copy.
        (
            "moved; cp -a $aside wt",
            Some((Finishing::Removed, FINISHED)),
            "test ! -e $aside; test -e wt/a; test -z \"$(git -C wt status -s)\"",
        ),
        // A repository of its own.
        (
            "moved; git init -q wt",
            Some((Finishing::Removed, FINISHED)),
            "test ! -e $aside; test ! -e $git; test -d wt/.git",
        ),
    ];
    for (state, says, after) in states {
        for dry_run in [true, false] {
            let server = server().await?;
            sh(
                &server,
                "cd wt; mkdir -p d/e; echo f > d/e/f; echo g > d/g; git add .; git commit -qm d",
            )?;
            killed(&server)?;
            sh(&server, state)?;
            if dry_run {
                sh(&server, "find . $git | sort > $repo/before")?;
            }
            let said = finish(&server, dry_run).await?;
            let says = says.map(|(outcome, reason)| (outcome, reason.to_owned()));
            assert_eq!(said, Vec::from_iter(says), "{state}");
            if dry_run {
                sh(&server, "find . $git | sort | cmp - $repo/before")?;
                assert_eq!(notes(&server)?.len(), 1, "{state}");
            } else {
                sh(&server, after)?;
                assert_eq!(notes(&server)?, Vec::<Value>::new(), "{state}");
            }
        }
    }
    Ok(())
}

/// Everything is where it was after the cleanup, and the note too.
#[tokio::test]
async fn what_cannot_be_decided_stays() -> Result<()> {
    let partly = "mkdir $aside; mv wt/a $aside";
    let states = [
        // The user has moved the rest away, and may put it together again.
        (
            format!("{partly}; mv wt mine"),
            "and the folder is not in its place",
        ),
        (
            format!("{partly}; mv wt mine; mkdir wt"),
            "and the folder is not in its place",
        ),
        // The same when files were on their way back.
        (
            "mkdir $aside; mv wt/a $aside; mv wt mine".to_owned(),
            "and the folder is not in its place",
        ),
        // Nor is a file replaced that came since.
        (format!("{partly}; echo new > wt/a"), "is there already"),
        (
            "mkdir $aside; mv wt/.gitignore wt/a $aside; echo new > wt/a".to_owned(),
            "is there already",
        ),
        // Another worktree's files, or not a worktree's.
        (
            "moved; echo 'gitdir: /elsewhere' > $aside/.git".to_owned(),
            "and the folder is not in its place",
        ),
        // Somebody worked in them there.
        ("moved; echo work >> $aside/a".to_owned(), CHANGES),
        ("moved; echo work > $aside/new".to_owned(), CHANGES),
        (
            "moved; echo work > $aside/ignored".to_owned(),
            "a new file (",
        ),
        (
            "moved; echo work >> $aside/a; git -C $aside add a".to_owned(),
            WORKED,
        ),
        (
            "moved; git -C $aside commit -q --allow-empty -m work; touch $git/index".to_owned(),
            WORKED,
        ),
        (
            "moved; git -C $aside checkout -q --detach".to_owned(),
            WORKED,
        ),
        (
            "moved; git -C $repo worktree repair $aside".to_owned(),
            WORKED,
        ),
        // Git cannot say.
        (
            "moved; git -C $repo worktree prune".to_owned(),
            "which git cannot compare",
        ),
        ("moved; mkdir -p wt/.git".to_owned(), "not_a_repository"),
        ("mv wt mine; ln -s mine $aside".to_owned(), "is no folder"),
        (
            "mv wt mine; ln -s mine wt".to_owned(),
            "outside the managed worktree folder",
        ),
    ];
    for (state, reason) in states {
        let server = server().await?;
        killed(&server)?;
        sh(
            &server,
            &format!("{state}; find . $git | sort > $repo/before"),
        )?;
        let before = notes(&server)?;
        let said = finish(&server, false).await?;
        assert_eq!(said.len(), 1, "{state}");
        assert!(said[0].0 != Finishing::Removed, "{said:?}");
        assert!(said[0].1.contains(reason), "{state}: {said:?}");
        sh(&server, "find . $git | sort | cmp - $repo/before")?;
        assert_eq!(notes(&server)?, before, "{state}");
    }
    Ok(())
}

/// The metadata of a worktree goes only if it is still that worktree's, and
/// nobody has a use for it.
#[tokio::test]
async fn metadata_that_somebody_may_need_stays() -> Result<()> {
    const COPY: &str = "cp -a wt copy; rm -r wt; mv copy wt";
    // All the files are deleted, and `.git` says so.
    let ended = |state: &str| format!("mkdir $aside; cp wt/.git $aside; {state}");
    let states = [
        // Killed before anything moved; then the user moved the worktree.
        "mv wt mine".to_owned(),
        // It was registered elsewhere, or belongs to another one by now.
        ended("mv wt mine; git -C $repo worktree repair $(pwd)/mine"),
        ended("mv wt mine; git -C $repo worktree lock $wt"),
        ended("mv wt mine; echo ref: refs/heads/other > $git/HEAD"),
        ended("mv wt mine; echo > $git/index"),
        ended("mv wt mine; cp -a $git copy; rm -r $git; mv copy $git"),
        // The user put the worktree back, from a copy.
        ended(COPY),
        ended(&format!("{COPY}; rm $git/gitdir")),
        ended(&format!("{COPY}; rm $git/index")),
        ended(&format!("{COPY}; rm wt/.git; ln -s $git wt/.git")),
        ended(&format!(
            "{COPY}; echo \"gitdir: $(rel $git wt)\" > wt/.git"
        )),
        ended(&format!("{COPY}; rel wt/.git $git > $git/gitdir")),
        ended("rm -r wt; git -C $repo worktree prune; git -C $repo worktree add -q $wt feature"),
        ended(
            "rm -r wt $git; git -C $repo branch other; \
             git -C $repo worktree add -q $repo/../wt other",
        ),
    ];
    for state in states {
        let server = server().await?;
        killed(&server)?;
        sh(
            &server,
            &format!(
                "{state}; test -d $git; find . $git ! -path '*.removing-*' | sort > $repo/before"
            ),
        )?;
        assert_eq!(finish(&server, false).await?, [], "{state}");
        sh(
            &server,
            "find . $git | sort | cmp - $repo/before; test ! -e $aside",
        )?;
        assert_eq!(notes(&server)?, Vec::<Value>::new(), "{state}");
    }
    Ok(())
}

/// Nor does a repository's own `.git` folder, whatever a note says.
#[tokio::test]
async fn only_the_metadata_of_a_linked_worktree_goes() -> Result<()> {
    let server = server().await?;
    let mut note = killed(&server)?;
    let repository = format!("{}/repo/.git", server.root);
    let index = std::fs::symlink_metadata(format!("{repository}/index"))?;
    note["adminDir"] = json!(repository);
    note["mine"]["seen"] = json!({
        "folder": note["mine"]["seen"]["folder"],
        "metadata": identity(&repository)?,
        "head": std::fs::read_to_string(format!("{repository}/HEAD"))?,
        "index": [index.mtime(), index.mtime_nsec(), index.size()],
    });
    std::fs::write(file(&server), json!([note]).to_string())?;
    sh(
        &server,
        "rm -r wt; mkdir $aside; echo \"gitdir: $repo/.git\" > $aside/.git",
    )?;
    assert_eq!(finish(&server, false).await?, []);
    sh(&server, "git -C $repo rev-parse -q --verify feature")
}

/// Deleting the files takes its time. Git goes through them before that, and
/// somebody makes the worktree anew then.
#[tokio::test]
async fn metadata_that_was_made_anew_meanwhile_stays() -> Result<()> {
    let server = server().await?;
    killed(&server)?;
    let hook = "unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX; if rm $top/wait; then \
         git -C $top/repo worktree prune && git -C $top/repo worktree add -q $wt feature && \
         echo staged > $wt/s && git -C $wt add s; fi >&2; cat";
    sh(
        &server,
        &format!(
            "moved; top=$repo/..; touch $top/wait; \
             printf '%s\n' '#!/bin/sh' \"top=$top wt=$wt\" '{hook}' > $top/hook; \
             chmod 755 $top/hook; git -C $repo config filter.hook.clean $top/hook; \
             echo 'a filter=hook' > $repo/.git/info/attributes"
        ),
    )?;
    assert_eq!(finish(&server, false).await?[0].0, Finishing::Removed);
    sh(
        &server,
        "test ! -e $repo/../wait; test ! -e $aside; git -C wt status -s | grep -q '^A  s'",
    )
}

/// Who has the files aside for a project or a thread keeps them.
#[tokio::test]
async fn files_that_the_server_uses_stay() -> Result<()> {
    for is_thread in [true, false] {
        let server = server().await?;
        killed(&server)?;
        sh(&server, "moved")?;
        let aside = format!("{}.removing-0a1b2c", own(&server, "wt"));
        let reason = if is_thread {
            let used = server.thread("t", "project", Some(&aside), "completed");
            used.await?;
            "a thread uses it"
        } else {
            let up = "../".repeat(server.root.matches('/').count());
            let relative = format!("{up}{}", aside.trim_start_matches('/'));
            server.project("second", &relative, &json!([])).await?;
            "contains a project checkout"
        };
        let said = finish(&server, false).await?;
        assert_eq!(said[0].0, Finishing::Kept, "{said:?}");
        assert!(said[0].1.contains(reason), "{said:?}");
        sh(&server, "test -e $aside/a; test -d $git")?;
    }
    Ok(())
}

/// The user is told of what stays, in words that do not invite to delete it.
#[tokio::test]
async fn files_aside_are_named_as_that() -> Result<()> {
    let server = server().await?;
    sh(
        &server,
        "rm -r wt; cd ..; mkdir -p repo/one.removing-0a1b2c repo/two.removing-3d4e5f \
         three.removing-0a1b2c/d repo/four.removing-it .replaced-five-1/folder/d; \
         echo x > three.removing-0a1b2c/d/x; printf thread > .replaced-five-1/thread; \
         echo 'gitdir: /elsewhere' > repo/two.removing-3d4e5f/.git; \
         find . -type d -exec touch -t $(date -v-2d +%Y%m%d%H%M 2>/dev/null || date -d '2 days ago' +%Y%m%d%H%M) {} +",
    )?;
    let found = server.cleanup.unused().await;
    let found = found.map_err(|error| anyhow!("{error}"))?.into_iter();
    let is_aside = |reason: &str| reason.contains("moved these files ");
    let top = format!("{}/worktrees/", server.base);
    let mut found: Vec<_> = found
        .map(|it| (it.path.replace(&top, ""), is_aside(&it.reason)))
        .collect();
    found.sort();
    let expected = [
        (".replaced-five-1", true),
        ("repo/four.removing-it", false),
        ("repo/one.removing-0a1b2c", true),
        ("repo/two.removing-3d4e5f", true),
        ("three.removing-0a1b2c", true),
    ];
    assert_eq!(found, expected.map(|(path, is)| (path.to_owned(), is)));
    Ok(())
}

#[tokio::test]
async fn a_program_in_the_files_keeps_them() -> Result<()> {
    // Nor does anything come back to a folder in which one runs by now.
    for (state, runs_in, then) in [
        ("moved", "wt.removing-0a1b2c", Finishing::Removed),
        ("mkdir $aside; mv wt/a $aside", "wt", Finishing::Kept),
    ] {
        let server = server().await?;
        killed(&server)?;
        sh(&server, state)?;
        let mut sleeps = std::process::Command::new("sleep");
        let mut child = sleeps
            .arg("60")
            .current_dir(own(&server, runs_in))
            .spawn()?;
        let said = finish(&server, false).await;
        child.kill().and_then(|()| child.wait())?;
        let said = said?;
        assert_eq!(said[0].0, Finishing::Kept);
        assert!(said[0].1.contains("runs in it"), "{said:?}");
        sh(&server, "test -e $aside/a")?;
        let said = finish(&server, false).await?;
        assert_eq!(said[0].0, then, "{said:?}");
        sh(&server, "test ! -e $aside")?;
    }
    Ok(())
}

/// A note can be older than the settings, or a copy, or another server's.
#[tokio::test]
async fn a_note_alone_deletes_nothing() -> Result<()> {
    let server = server().await?;
    let note = killed(&server)?;
    sh(
        &server,
        "moved; mkdir ../../elsewhere; cp -r $aside ../../elsewhere/wt.removing-0a1b2c; \
         cp -r $aside notes; cp -r $aside shared.removing-0a1b2c",
    )?;
    let base = &server.base;
    let paths = [
        (
            format!("{base}/elsewhere/wt"),
            "wt.removing-0a1b2c",
            "outside the managed",
        ),
        (
            own(&server, "wt"),
            "../notes",
            "is not a folder of its removal",
        ),
        (
            own(&server, "shared"),
            "shared.removing-0a1b2c",
            "imported from",
        ),
    ];
    for (path, aside, reason) in paths {
        let mut other = note.clone();
        let aside = Path::new(&path).with_file_name(aside);
        other["mine"]["path"] = path.into();
        other["mine"]["aside"] = json!(aside);
        std::fs::write(file(&server), json!([other]).to_string())?;
        let said = finish(&server, false).await?;
        assert!(said[0].0 != Finishing::Removed, "{said:?}");
        assert!(said[0].1.contains(reason), "{said:?}");
    }
    // As T3 Code writes them.
    let theirs = json!([{ "adminDir": note["adminDir"], "entry": note["entry"] }]);
    std::fs::write(file(&server), theirs.to_string())?;
    assert_eq!(finish(&server, false).await?, []);
    assert_eq!(json!(notes(&server)?), theirs);
    // What cannot be read may hold notes: nothing replaces it.
    std::fs::write(file(&server), "[{")?;
    assert!(server.cleanup.finish(false).await.is_err());
    assert_eq!(std::fs::read_to_string(file(&server))?, "[{");
    // Data in a worktree of the server's own code is a copy of real data.
    std::fs::write(file(&server), json!([note]).to_string())?;
    server.sh("echo 'gitdir: elsewhere' > ../.git")?;
    assert_eq!(finish(&server, false).await?, []);
    server.sh("rm ../.git")?;
    sh(
        &server,
        "test -e $aside/a; test -e notes/a; test -e shared.removing-0a1b2c/a; test -d $git",
    )?;
    assert_eq!(finish(&server, false).await?[0].0, Finishing::Removed);
    Ok(())
}

/// A power cut can leave the record without a byte.
#[tokio::test]
async fn an_empty_record_stops_no_later_cleanup() -> Result<()> {
    let server = server().await?;
    killed(&server)?;
    sh(
        &server,
        "moved; touch -t $(date -v-2d +%Y%m%d%H%M 2>/dev/null || date -d '2 days ago' +%Y%m%d%H%M) $aside",
    )?;
    std::fs::write(file(&server), "")?;
    assert_eq!(finish(&server, false).await?, []);
    // Nothing is deleted for it, and the user is told of the files.
    sh(&server, "test -e $aside/a; test -d $git")?;
    let unused = server.cleanup.unused().await;
    let unused = unused.map_err(|error| anyhow!("{error}"))?;
    let aside = format!("{}.removing-0a1b2c", own(&server, "wt"));
    assert!(unused.iter().any(|it| it.path == aside), "{unused:?}");
    Ok(())
}

/// Neither half of it is lost when the next cleanup ends half-way too.
#[tokio::test]
async fn finishing_can_end_half_way_as_well() -> Result<()> {
    let server = server().await?;
    sh(
        &server,
        "mkdir -p wt/z; echo z > wt/z/z; git -C wt add .; git -C wt commit -qm z",
    )?;
    killed(&server)?;
    sh(&server, "moved; chmod 555 $aside/z $git/..")?;
    let said = finish(&server, false).await?;
    assert_eq!(said[0].0, Finishing::Failed, "{said:?}");
    // Still known as whole.
    sh(&server, "test -e $aside/.git; chmod 755 $aside/z")?;
    let said = finish(&server, false).await?;
    assert_eq!(said[0].0, Finishing::Failed, "{said:?}");
    sh(
        &server,
        "test $(ls -A $aside) = .git; test -d $git; chmod 755 $git/..",
    )?;
    let gone = vec![(Finishing::Removed, METADATA_GONE.to_owned())];
    assert_eq!(finish(&server, false).await?, gone);
    sh(&server, "test ! -e $git")
}

/// Who has the folder has it alone.
#[tokio::test]
async fn it_waits_for_who_has_the_folder() -> Result<()> {
    let server = server().await?;
    killed(&server)?;
    sh(&server, "mkdir $aside; mv wt/a $aside")?;
    let lease = server.leases.open_terminal(&own(&server, "wt")).await;
    let cleanup = std::sync::Arc::clone(&server.cleanup);
    let finishing = tokio::spawn(async move { cleanup.finish(false).await.map(|it| it.len()) });
    for _ in 0..50 {
        sh(&server, "test ! -e wt/a")?;
        tokio::task::yield_now().await;
    }
    drop(lease);
    let finished = finishing.await?.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(finished, 1);
    sh(&server, "test -e wt/a")
}

/// Beside any worktree a thread has or had, in every folder for worktrees. What
/// only looks like one is a folder as any other.
#[tokio::test]
async fn what_the_server_moved_is_named_beside_every_worktree() -> Result<()> {
    let server = Server::new(json!({
        "worktreesDirectory": "~/now", "previousWorktreesDirectories": ["~/before"],
    }))
    .await?;
    server.sh("git init -q repo; cd repo; echo a > a; git add .; git commit -q -m one")?;
    server.project("project", "repo", &json!([])).await?;
    let home = server.home.display();
    let base = &server.base;
    let roots = [
        format!("{base}/worktrees"),
        format!("{home}/now"),
        format!("{home}/before"),
    ];
    let mut expected = Vec::new();
    for (index, root) in roots.iter().enumerate() {
        let used = format!("{root}/deep/er/one-two");
        // All that is left when only the new checkout had files of its own.
        let changed = "deep/er/.replaced-one-two-7";
        server.sh(&format!(
            "git -C repo worktree add -q --detach {used}; cd {root}; mkdir -p repo; \
             for it in repo/.replaced-one-two-0a1b2c3d deep/er/.replaced-one-two-9; do \
             mkdir -p $it/folder; echo x > $it/folder/x; printf thread > $it/thread; done; \
             mkdir -p {changed}/changed/node_modules; printf thread > {changed}/thread; \
             echo x > {changed}/changed/node_modules/x; \
             mkdir deep/er/.replaced-by-hand-1 repo/.replaced-by-hand-1 \
             deep/er/one-two.removing-0a1b2c; \
             find . -type d -exec touch -t $(date -v-2d +%Y%m%d%H%M 2>/dev/null || date -d '2 days ago' +%Y%m%d%H%M) {{}} +"
        ))?;
        let thread = format!("thread-{index}");
        server
            .thread(&thread, "project", Some(&used), "completed")
            .await?;
        expected.push((format!("{root}/{changed}"), true));
        expected.push((format!("{root}/deep/er/.replaced-one-two-9"), true));
        expected.push((format!("{root}/deep/er/one-two.removing-0a1b2c"), true));
        expected.push((format!("{root}/repo/.replaced-by-hand-1"), false));
        expected.push((format!("{root}/repo/.replaced-one-two-0a1b2c3d"), true));
    }
    // Of the server that the data was imported from only what lies beside a worktree
    // of a thread here: an undo works there too.
    let other = format!("{}/other/worktrees", server.root);
    server.sh(&format!(
        "mkdir -p {other}/repo; cd {other}/repo; git -C {}/repo worktree add -q --detach $PWD/one-two; \
         mkdir -p .replaced-one-two-7/kept its/folder; printf thread > .replaced-one-two-7/thread; \
         find .. -type d -exec touch -t $(date -v-2d +%Y%m%d%H%M 2>/dev/null || date -d '2 days ago' +%Y%m%d%H%M) {{}} +",
        server.root
    ))?;
    let used = format!("{other}/repo/one-two");
    let thread = server.thread("thread-other", "project", Some(&used), "completed");
    thread.await?;
    expected.push((format!("{other}/repo/.replaced-one-two-7"), true));
    let found = server.cleanup.unused().await;
    let found = found.map_err(|error| anyhow!("{error}"))?.into_iter();
    let is_kept = |reason: &str| reason.contains(" moved these files ");
    let mut found: Vec<_> = found
        .map(|it| {
            assert_eq!(
                is_kept(&it.reason) && !it.path.contains(".removing-"),
                it.reason.starts_with("An undo ")
            );
            assert!(
                !it.path.ends_with("er/.replaced-one-two-7") || it.bytes.is_some(),
                "its size"
            );
            (it.path, is_kept(&it.reason))
        })
        .collect();
    found.sort();
    expected.sort();
    assert_eq!(found, expected);
    Ok(())
}
