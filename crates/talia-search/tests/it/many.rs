//! What a letter typed into the palette costs with a long history of settled
//! threads. Measured by hand, in release mode:
//!
//!   CARGO_PROFILE_TEST_OPT_LEVEL=3 cargo test -p talia-search --test it many \
//!     -- --ignored --nocapture

use std::time::Instant;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use talia_app::RpcRequest;

use crate::fixture::Server;

const WORDS: [&str; 24] = [
    "release", "train", "repair", "refresh", "search", "palette", "deploy", "worker", "queue",
    "import", "export", "thread", "sidebar", "theme", "login", "token", "cache", "index", "report",
    "merge", "review", "branch", "folder", "upload",
];
const TYPED: [&str; 9] = [
    "re",
    "rel",
    "rele",
    "relea",
    "releas",
    "release",
    "release t",
    "release tr",
    "zzzz",
];

fn time(minutes: usize) -> String {
    let (day, minute) = (minutes / 1440, minutes % 1440);
    format!(
        "2026-{:02}-{:02}T{:02}:{:02}:00.000Z",
        1 + day / 28 % 8,
        1 + day % 28,
        minute / 60,
        minute % 60
    )
}

fn link(number: usize, title: &str) -> Value {
    json!({
        "host": "github.com", "repository": "acme/widgets", "number": number,
        "url": format!("https://github.com/acme/widgets/pull/{number}"),
        "source": "manual", "linkedAt": time(number), "stack": null,
        "snapshot": {
            "state": "merged", "title": title, "headBranch": format!("feat/pr-{number}"),
            "baseBranch": "main", "isDraft": false, "updatedAt": time(number),
            "syncedAt": time(number),
        },
    })
}

/// `count` settled threads with a branch, pull requests, an issue, open stats
/// and eight messages each.
fn tables(count: usize) -> Value {
    let word = |n: usize| WORDS[n * 7 % WORDS.len()];
    let mut threads = Vec::with_capacity(count);
    let mut messages = Vec::with_capacity(count * 8);
    for n in 0..count {
        let id = format!("thread:{n:06}");
        let at = time(n * 25);
        let title = format!("{} {} {} {n}", word(n), word(n / 5 + 1), word(n / 11 + 2));
        let links: Vec<Value> = (0..n % 4)
            .map(|k| {
                link(
                    n * 4 + k,
                    &format!("{} the {}", word(n + k), word(n / 3 + k)),
                )
            })
            .collect();
        let payload = json!({
            "createdBy": "user", "creationSource": "web", "id": id, "projectId": "project:a",
            "title": title, "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "gpt-5" },
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": format!("feat/{}-{}-{n}", word(n), word(n / 7)),
            "worktreePath": format!("/work/trees/{}-{n}", word(n)),
            "linkedPullRequest": null, "branchPullRequest": null, "pullRequests": links,
            "issues": [{
                "tracker": "linear", "host": "linear.app", "scope": "ENG",
                "key": format!("ENG-{n}"), "projectId": "project:a",
                "url": format!("https://linear.app/acme/issue/ENG-{n}"), "source": "manual",
                "linkedAt": at, "displayKey": format!("ENG-{n}"), "title": "Cannot sign in",
            }],
            "opens": {
                "openedAt": 1_780_000_000_000_i64 + n as i64, "score": n % 5,
                "scoredAt": 1_780_000_000_000_i64, "picks": [],
            },
            "activeProviderThreadId": null,
            "lineage": {
                "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id,
            },
            "forkedFrom": null, "createdAt": at, "updatedAt": at, "archivedAt": null,
            "settledOverride": "settled", "settledAt": at, "lastVisitedAt": at, "deletedAt": null,
        });
        threads.push(json!([
            id,
            "project:a",
            title,
            "codex",
            "full-access",
            "default",
            at,
            at,
            payload.to_string(),
            "codex",
            "[]"
        ]));
        for m in 0..8 {
            let role = ["user", "assistant"][m % 2];
            let message = format!("message:{n:06}:{m}");
            let written = time(n * 25 + m);
            let text = format!("{} the {} ", word(n + m), word(n / 3 + m)).repeat(20);
            let payload = json!({
                "createdBy": (if m % 2 == 0 { "user" } else { "agent" }),
                "creationSource": "web", "id": message, "threadId": id, "runId": null,
                "nodeId": null, "role": role, "text": text, "attachments": [],
                "streaming": false, "createdAt": written, "updatedAt": written,
            });
            messages.push(json!([
                message,
                id,
                role,
                0,
                written,
                written,
                payload.to_string()
            ]));
        }
    }
    json!([
        {
            "table": "projection_projects",
            "columns": ["project_id", "title", "workspace_root", "scripts_json", "created_at",
                "updated_at"],
            "rows": [["project:a", "Widgets", "/work/a", "[]", time(0), time(0)]],
        },
        {
            "table": "orchestration_v2_projection_threads",
            "columns": ["thread_id", "project_id", "title", "default_provider", "runtime_mode",
                "interaction_mode", "created_at", "updated_at", "payload_json",
                "provider_instance_id", "fork_run_ids_json"],
            "rows": threads,
        },
        {
            "table": "orchestration_v2_projection_messages",
            "columns": ["message_id", "thread_id", "role", "streaming", "created_at",
                "updated_at", "payload_json"],
            "rows": messages,
        },
    ])
}

/// Resident now and at its highest since `forget_peak`, in KiB.
fn memory() -> Result<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let field = |name: &str| -> Result<u64> {
        let line = status.lines().find(|line| line.starts_with(name));
        let value = line.and_then(|line| line.split_whitespace().nth(1));
        Ok(value.context("a memory field")?.parse()?)
    };
    Ok((field("VmRSS:")?, field("VmHWM:")?))
}

fn forget_peak() -> Result<()> {
    Ok(std::fs::write("/proc/self/clear_refs", "5")?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measurement, not a check"]
async fn each_letter_with_many_settled_threads() -> Result<()> {
    for count in [200, 2_000, 10_000] {
        let server = Server::new(&tables(count), 1_790_553_600_000).await?;
        if let Ok(kept) = std::env::var("TALIA_KEEP_MANY") {
            server.copy_to(format!("{kept}/{count}.sqlite")).await?;
        }
        // The last round writes before each letter, as a server at work does:
        // the rows are read again, and the unchanged ones kept as they were.
        for round in 0..4 {
            let mut line = Vec::new();
            for typed in TYPED {
                if round == 3 {
                    server
                        .write("UPDATE projection_projects SET updated_at = updated_at")
                        .await?;
                }
                let payload = json!({
                    "query": typed,
                    "olderSettledBefore": "2026-12-01T00:00:00.000Z",
                    "titlesOnly": true,
                });
                forget_peak()?;
                let (before, _) = memory()?;
                let start = Instant::now();
                let answer = server
                    .app
                    .rpc
                    .call(RpcRequest::local("orchestration.searchThreads", payload))
                    .await
                    .map_err(|error| anyhow::anyhow!("{error:?}"))?;
                let took = start.elapsed().as_secs_f64() * 1000.0;
                let found = answer["threads"].as_array().context("rows")?.len();
                let (_, peak) = memory()?;
                line.push(format!(
                    "{typed:?} {took:.1} ms +{} KiB ({found})",
                    peak.saturating_sub(before)
                ));
            }
            println!("{count} round {round}: {}", line.join(", "));
        }
        println!("{count}: resident {} KiB", memory()?.0);
    }
    Ok(())
}
