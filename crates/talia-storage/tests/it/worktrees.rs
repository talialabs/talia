//! Which worktrees a sweep takes. What in a worktree's files keeps it is tested
//! where that is checked, in `talia-vcs`.

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use crate::fixture::{Server, rules};
use crate::folders::task_folder;

fn weekly() -> Value {
    rules(json!({ "worktreeAfterDays": 7 }))
}

/// Upstream's defaults: the user turns the cleanup on.
#[tokio::test]
async fn nothing_goes_until_a_rule_is_on() -> Result<()> {
    let server = Server::new(json!({})).await?;
    server
        .thread("old", 400, json!({ "archivedAt": server.iso(300) }))
        .await?;
    server.thread("gone", 400, json!({})).await?;
    server.delete("gone").await?;
    let report = server.run().await?;
    assert_eq!(report["trigger"], "manual");
    assert_eq!(report["entries"], json!([]));
    assert_eq!(
        report["counts"],
        json!({ "removed": 0, "kept": 0, "failed": 0 })
    );
    assert_eq!(
        (&report["omittedCount"], &report["bytesFreed"]),
        (&json!(0), &json!(0))
    );
    assert!(server.is_there("old") && server.is_there("gone"));
    Ok(())
}

/// The `/proc` of these tests is their own, or a stranger's program on the
/// machine would keep what they expect to go.
#[tokio::test]
async fn a_program_that_hides_its_folder_keeps_it() -> Result<()> {
    let server = Server::new(weekly()).await?;
    server.thread("old", 9, json!({})).await?;
    // A file is no link: like one that may not be read.
    server.sh("mkdir ../proc/7; cd ../proc/7; echo apport > comm; echo > cwd")?;
    let outcomes = server.outcomes().await?;
    let told = "kept: Cannot tell whether `apport` (process 7) runs in it";
    assert_eq!(outcomes["old"], told);
    assert!(server.is_there("old"));
    server.sh("rm -r ../proc/7")?;
    server.run().await?;
    assert!(!server.is_there("old"));
    Ok(())
}

#[tokio::test]
async fn unused_ones_go_and_say_why() -> Result<()> {
    let server = Server::new(weekly()).await?;
    server.thread("old", 9, json!({})).await?;
    server.thread("young", 1, json!({})).await?;
    server.thread("dirty", 9, json!({})).await?;
    server.sh("echo b > $BASE/worktrees/repo/dirty/b")?;
    let report = server.run().await?;
    let entries = report["entries"].as_array().expect("entries");
    let removed = &entries[0];
    assert!(removed["bytes"].as_u64() > Some(0));
    assert_eq!(report["bytesFreed"], removed["bytes"]);
    let mut removed = removed.clone();
    removed["bytes"] = json!(1);
    assert_eq!(
        removed,
        json!({
            "kind": "worktree", "outcome": "removed", "reason": "Inactive for 9 days",
            "path": server.at("old"), "projectPath": server.root.join("repo"),
            "threadId": "old", "threadTitle": "Thread old", "bytes": 1, "files": null,
        })
    );
    assert_eq!(
        report["counts"],
        json!({ "removed": 1, "kept": 2, "failed": 0 })
    );
    assert!(!server.is_there("old") && server.is_there("young") && server.is_there("dirty"));
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes["young"], "kept: Inactive for 1 of 7 days");
    assert_eq!(outcomes["dirty"], "kept: Has uncommitted changes (1 file)");
    // The thread stays as it was, so that its next turn makes the folder again.
    server.sh("cd repo; git rev-parse -q --verify old > /dev/null")
}

#[tokio::test]
async fn threads_with_work_keep_theirs() -> Result<()> {
    let server = Server::new(weekly()).await?;
    let limited = json!({
        "status": "failed", "lastErrorClass": "usage_limit", "latestRunStartedAt": server.iso(8),
        "latestRunCompletedAt": server.iso(7),
    });
    let armed = json!({
        "status": "failed", "lastErrorClass": "usage_limit",
        "limitRecovery": { "runId": "run", "resetAt": server.iso(-1), "autoResume": true },
    });
    // A limit that is long over holds nothing.
    let once = json!({ "status": "failed", "lastErrorClass": "usage_limit" });
    server.thread("once", 9, once).await?;
    let states = [
        ("runs", json!({ "status": "running", "activeRunId": "run" })),
        ("queued", json!({ "status": "queued" })),
        ("waits", json!({ "status": "waiting" })),
        ("limited", limited),
        ("armed", armed),
        ("sent", json!({ "latestUserMessageAt": server.iso(0) })),
    ];
    for (id, own) in &states {
        server.thread(id, 9, own.clone()).await?;
    }
    server.thread("terminal", 9, json!({})).await?;
    server.terminals.run("terminal", 0);
    server.thread("idle", 9, json!({})).await?;
    let inside = server.at("idle").join("src");
    server.terminals.idle.lock().expect("lock").push(inside);
    server.thread("script", 9, json!({})).await?;
    server
        .sql(
            "INSERT INTO pending_settle_scripts VALUES (?1, 'x')",
            "script",
        )
        .await?;
    server.thread("agent", 9, json!({})).await?;
    server.thread("ended", 9, json!({})).await?;
    for (session, thread) in [("live", "agent"), ("stored", "ended")] {
        let session = json!({ "id": session, "cwd": server.at(thread) });
        let sql = "INSERT INTO orchestration_v2_projection_provider_sessions
                     (provider_session_id, provider, status, updated_at, payload_json)
                   VALUES (json_extract(?1, '$.id'), 'claudeAgent', 'ready', 'x', ?1)";
        server.sql(sql, &session.to_string()).await?;
    }
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["agent"], "kept: Provider session is still open");
    assert_eq!(outcomes["ended"], "removed: Inactive for 9 days");
    for (id, _) in states {
        assert_eq!(
            outcomes[id], "kept: Thread is running or has pending work",
            "{id}"
        );
        assert!(server.is_there(id));
    }
    assert_eq!(outcomes["once"], "removed: Inactive for 9 days");
    assert_eq!(outcomes["terminal"], "kept: Open terminal");
    assert_eq!(outcomes["idle"], "kept: Open terminal");
    assert_eq!(outcomes["script"], "kept: Settle script is queued");
    assert!(server.is_there("terminal") && server.is_there("script"));
    Ok(())
}

/// The first look finds nothing; the one right before the removal does.
#[tokio::test]
async fn work_that_starts_during_the_checks_keeps_it() -> Result<()> {
    let server = Server::new(weekly()).await?;
    server.thread("old", 9, json!({})).await?;
    server.terminals.run("old", 1);
    assert_eq!(server.outcomes().await?["old"], "kept: Open terminal");
    assert!(server.is_there("old"));
    Ok(())
}

/// As after `talia import`, with the other server's agents at work in there.
#[tokio::test]
async fn what_another_server_has_stays_under_every_rule() -> Result<()> {
    let all = rules(json!({
        "worktreeAfterDays": 1, "worktreeSettledAfterDays": 1, "worktreeOnMerge": true,
        "worktreeOnDelete": true, "worktreeUnchanged": true, "worktreeKeepWhen": "tracked-changes",
        "browserArtifactsAfterDays": 1, "logsAfterDays": 1,
    }));
    let server = Server::new(all).await?;
    let other = server.root.join("other/worktrees/repo");
    server.sh("mkdir -p other/worktrees/repo")?;
    let settled = json!({ "settledAt": server.iso(50), "settledOverride": "settled" });
    for name in ["live", "deleted", "linked"] {
        let path = other.join(name);
        server.sh(&format!(
            "cd repo; git worktree add -q -b {name} {}",
            path.display()
        ))?;
        let mut own = settled.clone();
        own["worktreePath"] = json!(path);
        if name == "linked" {
            // Its name in the server's own folder leads there.
            server.sh(&format!(
                "ln -s {} $BASE/worktrees/repo/linked",
                path.display()
            ))?;
            own["worktreePath"] = json!(server.at(name));
        }
        server.thread(name, 90, own).await?;
    }
    server.delete("deleted").await?;
    server.pass(30);
    let outcomes = server.outcomes().await?;
    let outside = "kept: Outside the managed worktree folder";
    assert_eq!(outcomes["live"], outside);
    assert_eq!(outcomes["deleted"], outside);
    assert_eq!(outcomes["linked"], "kept: Worktree is a symbolic link");
    server.sh("cd other/worktrees/repo; test -e live/a; test -e deleted/a; test -e linked/a")
}

#[tokio::test]
async fn deleted_threads_leave_theirs_to_one_rule() -> Result<()> {
    let server = Server::new(weekly()).await?;
    server.thread("gone", 90, json!({})).await?;
    server.delete("gone").await?;
    assert_eq!(server.outcomes().await?["gone"], "kept: No rules apply");
    assert!(server.is_there("gone"));

    server.set(rules(json!({ "worktreeOnDelete": true })))?;
    let effect = "INSERT INTO orchestration_v2_effect_outbox
        (effect_id, command_id, thread_id, effect_type, payload_json, status, available_at,
         created_at, updated_at)
        VALUES ('e', 'c', ?1, 'provider-session.release', '{}', 'running', 'x', 'x', 'x')";
    server.sql(effect, "gone").await?;
    assert_eq!(
        server.outcomes().await?["gone"],
        "kept: Thread deletion is still pending"
    );
    server
        .sql(
            "UPDATE orchestration_v2_effect_outbox SET status = ?1",
            "succeeded",
        )
        .await?;
    // Another thread went on in the folder.
    let path = json!({ "worktreePath": server.at("gone"), "branch": "gone" });
    server.thread("other", 90, path).await?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["other"], "kept: No rules apply");
    assert!(!outcomes.contains_key("gone") && server.is_there("gone"));
    server.delete("other").await?;
    assert_eq!(
        server.outcomes().await?["other"],
        "removed: Thread was deleted"
    );
    assert!(!server.is_there("gone"));
    Ok(())
}

#[tokio::test]
async fn settled_threads_and_their_subagents() -> Result<()> {
    let server = Server::new(rules(json!({ "worktreeSettledAfterDays": 3 }))).await?;
    let settled = |days| json!({ "settledAt": server.iso(days), "settledOverride": "settled" });
    server.thread("long", 9, settled(5)).await?;
    server.thread("short", 9, settled(2)).await?;
    server.thread("open", 90, json!({})).await?;
    // Used after it was settled.
    server.thread("used", 1, settled(5)).await?;
    let child = |of: &str| {
        json!({ "lineage": {
            "parentThreadId": of, "relationshipToParent": "subagent", "rootThreadId": of,
        } })
    };
    server.thread("child", 9, child("long")).await?;
    server.thread("busy", 9, child("works")).await?;
    let parent = json!({
        "settledAt": server.iso(5), "status": "running", "worktreePath": null, "branch": null,
    });
    server.thread("works", 9, parent).await?;
    let mut shared = child("open");
    shared["worktreePath"] = json!(server.at("open"));
    shared["branch"] = json!("open");
    server.thread("shares", 90, shared).await?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["long"], "removed: Settled for 5 days");
    assert_eq!(outcomes["child"], "removed: Settled for 5 days");
    assert_eq!(outcomes["short"], "kept: Settled for 2 of 3 days");
    assert_eq!(outcomes["used"], "kept: Settled for 1 of 3 days");
    assert_eq!(outcomes["busy"], "kept: Not settled");
    let either = outcomes.get("open").or(outcomes.get("shares"));
    assert_eq!(either.map(String::as_str), Some("kept: Not settled"));
    assert_eq!(outcomes.len(), 6);
    assert!(server.is_there("open"));
    Ok(())
}

#[tokio::test]
async fn threads_that_do_not_belong_together_share_it() -> Result<()> {
    let server = Server::new(weekly()).await?;
    server.thread("one", 9, json!({})).await?;
    let same = json!({ "worktreePath": server.at("one"), "branch": "one" });
    server.thread("two", 9, same).await?;
    server.thread("around", 9, json!({})).await?;
    let inside = json!({ "worktreePath": server.at("around/inside"), "branch": "around" });
    server.sh("mkdir $BASE/worktrees/repo/around/inside")?;
    server.thread("inside", 9, inside).await?;
    let outcomes = server.outcomes().await?;
    let of_one = outcomes.get("one").or(outcomes.get("two"));
    assert_eq!(
        of_one.map(String::as_str),
        Some("kept: Shared by 2 threads")
    );
    assert_eq!(outcomes["around"], "kept: Shared by 2 threads");
    assert_eq!(outcomes["inside"], "kept: Shared by 2 threads");
    assert!(server.is_there("one") && server.is_there("around"));
    Ok(())
}

#[tokio::test]
async fn commits_that_are_on_the_projects_branch() -> Result<()> {
    let server = Server::new(rules(json!({ "worktreeUnchanged": true }))).await?;
    let archived = json!({ "archivedAt": server.iso(1) });
    server.thread("same", 1, archived.clone()).await?;
    server.thread("ahead", 1, archived).await?;
    server.sh("cd $BASE/worktrees/repo/ahead; git commit -q --allow-empty -m two")?;
    // A new worktree has no commits yet, so the thread has to be done.
    server.thread("open", 1, json!({})).await?;
    let outcomes = server.outcomes().await?;
    assert_eq!(
        outcomes["same"],
        "removed: No commits beyond the project branch"
    );
    assert_eq!(
        outcomes["ahead"],
        "kept: Has commits beyond the project branch"
    );
    assert_eq!(outcomes["open"], "kept: Not settled");
    Ok(())
}

#[tokio::test]
async fn a_project_has_rules_of_its_own() -> Result<()> {
    let mut settings = weekly();
    settings["projectSettingsOverrides"] =
        json!({ "repo": { "worktreeCleanup": { "mode": "off" } } });
    let server = Server::new(settings.clone()).await?;
    server.thread("old", 90, json!({})).await?;
    assert_eq!(server.outcomes().await?.len(), 0);
    let own = json!({ "mode": "custom", "rules": {
        "worktreeKeepWhen": "any-local-files", "worktreeAfterDays": 100,
        "worktreeSettledAfterDays": null, "worktreeOnMerge": false, "worktreeOnDelete": false,
        "worktreeUnchanged": false,
    } });
    settings["projectSettingsOverrides"]["repo"]["worktreeCleanup"] = own;
    server.set(settings)?;
    assert_eq!(
        server.outcomes().await?["old"],
        "kept: Inactive for 90 of 100 days"
    );
    server.pass(20);
    server.sh("cd $BASE/worktrees/repo/old; echo x > x; \
         echo x >> \"$(git rev-parse --git-common-dir)/info/exclude\"")?;
    assert_eq!(
        server.outcomes().await?["old"],
        "kept: Has ignored files (x)"
    );
    assert!(server.is_there("old"));
    Ok(())
}

/// `null` in a project's settings is the choice of `storageCleanup`'s rules, and
/// not that nothing was chosen (`resolveProjectOverrides`).
#[tokio::test]
async fn a_projects_null_is_a_choice_too() -> Result<()> {
    let mut settings = weekly();
    settings["worktreeCleanup"] = json!({ "mode": "off" });
    let server = Server::new(settings.clone()).await?;
    server.thread("old", 90, json!({})).await?;
    assert_eq!(server.outcomes().await?.len(), 0);

    let mut reports = server.reports();
    server.start().await?;
    reports.nth(2).await?;
    settings["projectSettingsOverrides"] = json!({ "repo": { "worktreeCleanup": null } });
    server.set(settings)?;
    // The change asks for a sweep.
    let report = reports.nth(3).await?;
    assert_eq!(report["entries"][0]["outcome"], "removed", "{report}");
    assert!(!server.is_there("old"));
    server.stop().await
}

/// Threads without a project, each with a folder of its own in `$BASE/scratch`.
async fn without_project(server: &Server, id: &str, days: i64, mut own: Value) -> Result<()> {
    server.sh(&format!("mkdir -p $BASE/scratch/{id}"))?;
    own["worktreePath"] = json!(server.base.join("scratch").join(id));
    if own.get("branch").is_none() {
        own["branch"] = Value::Null;
    }
    server.thread(id, days, own).await
}

pub async fn schedule(server: &Server, thread: &str, is_enabled: bool) -> Result<()> {
    let sql = format!(
        "INSERT INTO scheduled_tasks
           (task_id, title, prompt, project_id, thread_id, enabled, schedule_json,
            workspace_strategy_json, model_selection_json, runtime_mode, interaction_mode,
            created_by, creation_source, created_at, updated_at, last_run_status, run_count)
         VALUES (?1, 'x', 'x', 'repo', ?1, {}, '{{}}', '{{}}', '{{}}', 'x', 'x', 'user', 'web',
           'x', 'x', 'never', 0)",
        u8::from(is_enabled)
    );
    server.sql(&sql, thread).await
}

#[tokio::test]
async fn folders_of_threads_without_a_project() -> Result<()> {
    let server = Server::new(rules(json!({
        "worktreeAfterDays": 7, "worktreeOnDelete": true,
        "worktreeKeepWhen": "tracked-changes",
    })))
    .await?;
    let settled = json!({ "settledAt": server.iso(50), "settledOverride": "settled" });
    without_project(&server, "old", 9, json!({})).await?;
    without_project(&server, "settled", 90, settled).await?;
    without_project(&server, "young", 1, json!({})).await?;
    without_project(&server, "file", 9, json!({})).await?;
    without_project(&server, "scheduled", 9, json!({})).await?;
    without_project(&server, "paused", 9, json!({})).await?;
    without_project(&server, "named", 9, json!({ "branch": "main" })).await?;
    without_project(&server, "terminal", 9, json!({})).await?;
    for id in ["gone", "gone-file", "gone-named"] {
        let own = match id {
            "gone-named" => json!({ "branch": "main" }),
            _ => json!({}),
        };
        without_project(&server, id, 9, own).await?;
        server.delete(id).await?;
    }
    schedule(&server, "scheduled", true).await?;
    schedule(&server, "paused", false).await?;
    server.terminals.run("terminal", 0);
    server.sh("cd $BASE/scratch; echo x > file/notes.md; echo x > gone-file/notes.md")?;

    let outcomes = server.outcomes().await?;
    let outside = "kept: Outside the managed worktree folder";
    let expected = [
        ("old", "removed: Inactive for 9 days"),
        ("settled", "removed: Inactive for 90 days"),
        ("paused", "removed: Inactive for 9 days"),
        ("gone", "removed: Thread was deleted"),
        ("young", "kept: Inactive for 1 of 7 days"),
        // No turn brings it back, so it stays whatever the setting says.
        ("file", "kept: Has local files (notes.md)"),
        ("gone-file", "kept: Has local files (notes.md)"),
        ("scheduled", "kept: Thread has a scheduled task"),
        ("named", outside),
        ("gone-named", outside),
        ("terminal", "kept: Open terminal"),
    ];
    for (id, outcome) in expected {
        assert_eq!(outcomes[id], outcome, "{id}");
        let folder = server.base.join("scratch").join(id);
        assert_eq!(folder.exists(), outcome.starts_with("kept"), "{id}");
    }
    assert_eq!(outcomes.len(), expected.len());
    Ok(())
}

/// Two rules ask git, which knows nothing of such a folder.
#[tokio::test]
async fn rules_about_commits_do_not_reach_them() -> Result<()> {
    let rule = json!({ "worktreeOnMerge": true, "worktreeUnchanged": true });
    let server = Server::new(rules(rule.clone())).await?;
    without_project(&server, "old", 9, json!({})).await?;
    without_project(&server, "gone", 9, json!({})).await?;
    server.delete("gone").await?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["old"], "kept: No rules apply");
    assert_eq!(outcomes["gone"], "kept: No rules apply");
    let mut timed = rule;
    timed["worktreeAfterDays"] = json!(20);
    server.set(rules(timed))?;
    let outcomes = server.outcomes().await?;
    assert_eq!(outcomes["old"], "kept: Inactive for 9 of 20 days");
    server.sh("test -d $BASE/scratch/old; test -d $BASE/scratch/gone")
}

#[tokio::test]
async fn a_dry_run_leaves_the_folders_and_says_which() -> Result<()> {
    let server = Server::with(weekly(), true).await?;
    without_project(&server, "old", 9, json!({})).await?;
    server.thread("tree", 9, json!({})).await?;
    let outcomes = server.outcomes().await?;
    let would = "kept: Would be removed: inactive for 9 days";
    assert_eq!(outcomes["old"], would);
    assert_eq!(outcomes["tree"], would);
    assert!(server.is_there("tree"));
    server.sh("test -d $BASE/scratch/old")
}

/// The rule that would remove it, not the time that it also was idle for.
#[tokio::test]
async fn a_dry_run_gives_the_reason_of_the_rule_about_commits() -> Result<()> {
    let server = Server::with(rules(json!({ "worktreeUnchanged": true })), true).await?;
    let archived = json!({ "archivedAt": server.iso(1) });
    server.thread("same", 1, archived.clone()).await?;
    server.thread("ahead", 1, archived).await?;
    server.sh("cd $BASE/worktrees/repo/ahead; git commit -q --allow-empty -m two")?;
    let outcomes = server.outcomes().await?;
    assert_eq!(
        outcomes["same"],
        "kept: Would be removed: no commits beyond the project branch"
    );
    assert_eq!(
        outcomes["ahead"],
        "kept: Has commits beyond the project branch"
    );
    assert!(server.is_there("same"));
    Ok(())
}

#[tokio::test]
async fn a_dry_run_names_each_checkout_of_a_task() -> Result<()> {
    let server = Server::with(rules(json!({ "worktreeOnDelete": true })), true).await?;
    server.thread("task", 1, json!({})).await?;
    server.sh(
        "git init -q repo/api; git -C repo/api commit -q --allow-empty -m one; \
         git -C repo/api worktree add -q -b task $BASE/worktrees/repo/task/api",
    )?;
    task_folder(&server, &server.at("task").to_string_lossy(), false).await?;
    server.delete("task").await?;
    let outcomes = server.outcomes().await?;
    for name in ["task", "task/api"] {
        assert_eq!(outcomes[name], "kept: Would be removed: thread was deleted");
    }
    assert!(server.at("task/api/.git").exists());
    Ok(())
}

/// A thread without a branch that named another folder never had it.
#[tokio::test]
async fn a_deleted_thread_without_a_branch_has_no_worktree() -> Result<()> {
    let server = Server::new(rules(json!({ "worktreeOnDelete": true }))).await?;
    server.thread("gone", 9, json!({})).await?;
    let payload = "UPDATE orchestration_v2_projection_threads
        SET deleted_at = 'x', payload_json = json_set(payload_json, '$.branch', NULL)
        WHERE thread_id = ?1";
    server.sql(payload, "gone").await?;
    assert_eq!(server.outcomes().await?.len(), 0);
    assert!(server.is_there("gone"));
    Ok(())
}

/// Git could not delete its metadata in one cleanup, and the next does, whatever
/// the rules are by then. The report names the thread it was of.
#[tokio::test]
async fn what_a_removal_left_goes_with_the_next_cleanup() -> Result<()> {
    let server = Server::new(weekly()).await?;
    server.thread("old", 9, json!({})).await?;
    server.sh("chmod 555 repo/.git/worktrees")?;
    let outcomes = server.outcomes().await?;
    assert!(outcomes["old"].starts_with("failed: "), "{outcomes:?}");
    assert!(!server.is_there("old"));
    let again = server.outcomes().await?;
    let stays = "failed: Git metadata at ";
    assert!(again["old"].starts_with(stays), "{again:?}");
    server.sh("chmod 755 repo/.git/worktrees; test -d repo/.git/worktrees/old")?;

    server.set(json!({}))?;
    let report = server.run().await?;
    let [entry] = &report["entries"].as_array().context("no entries")?[..] else {
        panic!("{report}");
    };
    assert_eq!(entry["threadId"], "old");
    assert_eq!(entry["outcome"], "removed");
    assert_eq!(
        entry["reason"],
        "Deleted git metadata an earlier cleanup left behind"
    );
    assert_eq!(entry["path"], json!(server.at("old")));
    server.sh("test ! -e repo/.git/worktrees/old")?;
    assert_eq!(server.outcomes().await?.len(), 0);
    Ok(())
}
