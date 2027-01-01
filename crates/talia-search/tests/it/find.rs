//! `orchestration.searchThread` and `searchThreadStream`.

use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest};
use tokio::runtime::Builder;

use crate::fixture::Server;

const UNARY: &str = "orchestration.searchThread";
const STREAM: &str = "orchestration.searchThreadStream";

fn recorded() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/thread-find.json"
    ))?)
}

async fn frames(server: &Server, request: &Value) -> Result<Vec<Value>, RpcError> {
    let mut frames: Vec<Value> = Vec::new();
    let request = RpcRequest::local(STREAM, request.clone());
    server.app.rpc.stream(request, &mut frames).await?;
    Ok(frames)
}

/// As text: the order of the keys counts too.
fn texts(frames: &[Value]) -> Vec<String> {
    frames.iter().map(talia_json::stringify).collect()
}

#[tokio::test]
async fn find_answers_as_upstream() -> Result<()> {
    let recorded = recorded()?;
    let provider = serde_json::from_value(recorded["provider"].clone())?;
    let server = Server::with_providers(&recorded["tables"], 0, vec![provider]).await?;
    let cases = recorded["cases"].as_array().cloned().unwrap_or_default();
    assert!(!cases.is_empty(), "nothing was recorded");
    let mut different = Vec::new();
    for case in &cases {
        let request = &case["request"];
        if let Some(tag) = case["error"].as_str() {
            let answer = frames(&server, request).await;
            let cause = match &answer {
                Err(RpcError::Fail(error)) => error["cause"]["cause"]["name"].as_str(),
                _ => None,
            };
            if cause != Some(tag) {
                different.push(format!("{request}: {answer:?}, upstream fails with {tag}"));
            }
            continue;
        }
        let theirs = texts(case["frames"].as_array().map_or(&[][..], Vec::as_slice));
        let ours = texts(&frames(&server, request).await?);
        if ours != theirs {
            different.push(format!("{request}:\n  {ours:?}\n  {theirs:?}"));
        }
        let last = server
            .app
            .rpc
            .call(RpcRequest::local(UNARY, request.clone()))
            .await?;
        if Some(&talia_json::stringify(&last)) != theirs.last() {
            different.push(format!("{request}: the unary answer {last}"));
        }
    }
    assert!(
        different.is_empty(),
        "{} of {} differ:\n{}",
        different.len(),
        cases.len(),
        different[..different.len().min(8)].join("\n")
    );
    Ok(())
}

/// An event of `thread:auth`, as each change of a thread writes one.
macro_rules! event {
    ($version:literal) => {
        concat!(
            "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
               stream_version, event_type, occurred_at, actor_kind, payload_json,
               metadata_json, application_event_version)
             VALUES ('event:later:",
            $version,
            "', 'thread', 'thread:auth', ",
            $version,
            ", 'turn-item.updated', '2026-09-28T00:00:00.000Z', 'server', '{}', '{}', 2);"
        )
    };
}

/// A query that was just counted, in the thread and in one that was forked
/// from it, after a message was added, edited and deleted.
#[tokio::test]
async fn a_changed_thread_is_read_again() -> Result<()> {
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let changes = [
        (
            concat!(
                "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
                   run_id, ordinal, type, status, updated_at, payload_json)
                 SELECT 'item:new', thread_id, run_id, ordinal, type, status, updated_at,
                   json_set(payload_json, '$.id', 'item:new', '$.messageId', 'message:new',
                     '$.text', 'a pineapple')
                 FROM orchestration_v2_projection_turn_items WHERE turn_item_id = 'item:1';",
                event!("1000")
            ),
            1,
        ),
        (
            concat!(
                "UPDATE orchestration_v2_projection_turn_items
                 SET payload_json = json_set(payload_json, '$.text', 'a pineapple, a pineapple')
                 WHERE turn_item_id = 'item:new';",
                event!("1001")
            ),
            2,
        ),
        (
            concat!(
                "DELETE FROM orchestration_v2_projection_turn_items
                 WHERE turn_item_id = 'item:new';",
                event!("1002")
            ),
            0,
        ),
    ];
    let threads = ["thread:auth", "thread:fork"];
    let ask =
        |thread: &str, query: &str| json!({ "threadId": thread, "query": query, "skills": [] });
    for thread in threads {
        for _ in 0..2 {
            let before = frames(&server, &ask(thread, "pineapple")).await?;
            assert_eq!(before.last().map(|f| &f["totalMatches"]), Some(&json!(0)));
            frames(&server, &ask(thread, "auth")).await?;
        }
    }
    for (at, (change, total)) in changes.iter().enumerate() {
        server.write(change).await?;
        // One that has not searched before.
        let other = Server::new(&recorded["tables"], 0).await?;
        for (change, _) in &changes[..=at] {
            other.write(change).await?;
        }
        for thread in threads {
            for query in ["pineapple", "auth"] {
                let ask = ask(thread, query);
                let after = frames(&server, &ask).await?;
                assert_eq!(texts(&after), texts(&frames(&other, &ask).await?));
                if query == "pineapple" {
                    let found = after.last().map(|f| &f["totalMatches"]);
                    assert_eq!(found, Some(&json!(total)), "{thread}");
                }
                // And once more, now that it is counted.
                let again = frames(&server, &ask).await?;
                assert_eq!(texts(&again), texts(&after[after.len() - 1..]));
            }
        }
    }
    Ok(())
}

/// Many entries are rendered on several threads: the first match and the order
/// are as on one.
#[tokio::test]
async fn a_long_thread_is_counted_in_its_order() -> Result<()> {
    const ADDED: u64 = 2000;
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    // The entry `n` holds the word `n % 3` times.
    server
        .write(
            "WITH RECURSIVE step(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM step WHERE n < 1999)
             INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
               run_id, ordinal, type, status, updated_at, payload_json)
             SELECT 'item:long:' || n, thread_id, run_id, 1000 + n, type, status, updated_at,
               json_set(payload_json, '$.id', 'item:long:' || n, '$.ordinal', 1000 + n,
                 '$.messageId', 'long:' || n,
                 '$.text', 'some *text*' || substr(' pineapple pineapple', 1, n % 3 * 10))
             FROM orchestration_v2_projection_turn_items, step WHERE turn_item_id = 'item:67';",
        )
        .await?;
    let counts: Vec<u64> = (0..ADDED).map(|n| n % 3).collect();
    let total: u64 = counts.iter().sum();
    let ask = |more: Value| {
        let mut ask = json!({ "threadId": "thread:auth", "query": "pineapple", "skills": [] });
        if let (Some(ask), Some(more)) = (ask.as_object_mut(), more.as_object()) {
            ask.extend(more.clone());
        }
        ask
    };
    let start = |n: u64| json!({ "start": { "entryId": format!("long:{n}"), "occurrence": 0 } });
    // From an entry without the word to the next that has it, then the count.
    let first = frames(&server, &ask(start(1500))).await?;
    assert_eq!(first.len(), 2);
    assert_eq!(first[0]["match"]["entryId"], "long:1501");
    assert_eq!(first[1]["totalMatches"], total);
    let nothing = json!({ "query": "no such words" });
    let nothing = frames(&server, &ask(nothing)).await?;
    assert_eq!(nothing.len(), 1);
    assert_eq!(nothing[0]["totalMatches"], 0);
    // Each entry's share, from the counts that are kept.
    for n in [0, 1, 2, 700, 1501, ADDED - 1] {
        let answer = frames(&server, &ask(start(n))).await?;
        assert_eq!(answer.len(), 1);
        let before: u64 = counts[..n as usize].iter().sum();
        assert_eq!(answer[0]["activeIndex"], before % total, "{n}");
        for listed in answer[0]["navigation"].as_array().context("a list")? {
            let entry = listed["entryId"].as_str().context("an entry")?;
            let entry: usize = entry.trim_start_matches("long:").parse()?;
            assert_eq!(listed["count"], counts[entry]);
            assert_eq!(listed["startIndex"], counts[..entry].iter().sum::<u64>());
        }
    }
    Ok(())
}

/// What is kept goes after a minute without a search.
#[tokio::test]
async fn a_minute_without_a_search_drops_the_counts() -> Result<()> {
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let ask = json!({ "threadId": "thread:auth", "query": "auth", "skills": [] });
    // Counted anew: the first match, then the count.
    assert_eq!(frames(&server, &ask).await?.len(), 2);
    for (seconds, answers) in [(59, 1), (59, 1), (61, 2), (0, 1)] {
        // The clock jumps. It runs again before the next search, whose reading
        // the clock knows nothing of.
        tokio::time::pause();
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        tokio::time::resume();
        assert_eq!(frames(&server, &ask).await?.len(), answers, "{seconds}");
    }
    Ok(())
}

/// Messages nested so deep that 2 MiB of stack, what a thread has by itself,
/// are not enough to render them.
#[test]
fn a_long_thread_may_hold_deeply_nested_messages() -> Result<()> {
    let runtime = talia_prims::stack::runtime(Builder::new_multi_thread())?;
    runtime.block_on(async {
        let recorded = recorded()?;
        let server = Server::new(&recorded["tables"], 0).await?;
        server
            .write(
                "WITH RECURSIVE step(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM step WHERE n < 599)
                 INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
                   run_id, ordinal, type, status, updated_at, payload_json)
                 SELECT 'item:deep:' || n, thread_id, run_id, 1000 + n, type, status, updated_at,
                   json_set(payload_json, '$.id', 'item:deep:' || n, '$.ordinal', 1000 + n,
                     '$.messageId', 'deep:' || n,
                     '$.text', replace(hex(zeroblob(CASE n % 10 WHEN 5 THEN 900 ELSE 1 END)),
                       '00', '> ') || 'pineapple')
                 FROM orchestration_v2_projection_turn_items, step WHERE turn_item_id = 'item:67';",
            )
            .await?;
        let ask = json!({ "threadId": "thread:auth", "query": "pineapple", "skills": [] });
        let answer = frames(&server, &ask).await?;
        assert_eq!(answer.last().map(|f| &f["totalMatches"]), Some(&json!(600)));
        Ok(())
    })
}

/// More searches at once than there are threads to help them.
#[tokio::test]
async fn many_searches_at_once_answer_as_one_by_one() -> Result<()> {
    const LONG: &str = "
        WITH RECURSIVE step(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM step WHERE n < 999)
        INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
          run_id, ordinal, type, status, updated_at, payload_json)
        SELECT 'item:many:' || n, thread_id, run_id, 1000 + n, type, status, updated_at,
          json_set(payload_json, '$.id', 'item:many:' || n, '$.ordinal', 1000 + n,
            '$.messageId', 'many:' || n, '$.text', 'step ' || n)
        FROM orchestration_v2_projection_turn_items, step WHERE turn_item_id = 'item:67';";
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let other = Server::new(&recorded["tables"], 0).await?;
    server.write(LONG).await?;
    other.write(LONG).await?;
    // Each asks for other words, so that none finds what another counted.
    let request = |n: usize| {
        let ask = json!({ "threadId": "thread:auth", "query": format!("step {n}"), "skills": [] });
        RpcRequest::local(UNARY, ask)
    };
    let mut searches = tokio::task::JoinSet::new();
    for n in 10..22 {
        let (rpc, request) = (server.app.rpc.clone(), request(n));
        searches.spawn(async move { (n, rpc.call(request).await) });
    }
    while let Some(done) = searches.join_next().await {
        let (n, together) = done?;
        let alone = other.app.rpc.call(request(n)).await?;
        let together = talia_json::stringify(&together?);
        assert_eq!(together, talia_json::stringify(&alone), "{n}");
    }
    Ok(())
}

/// A client that knows what a retry sent again does not show it, so nothing leads there. This is
/// what upstream's redesign does (`ThreadFind.ts`); the pinned one does not store it.
#[tokio::test]
async fn what_a_retry_sent_again_is_not_found() -> Result<()> {
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let request = json!({ "threadId": "thread:auth", "query": "pineapple", "skills": [] });
    server
        .write(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = json_set(payload_json, '$.text', 'a pineapple')
             WHERE turn_item_id = 'item:1';",
        )
        .await?;
    let first = frames(&server, &request).await?;
    let total = |frames: &[Value]| frames.last().map(|last| last["totalMatches"].clone());
    assert_eq!(total(&first), Some(json!(1)));
    server
        .write(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = json_set(payload_json, '$.retryOfRunId', 'run:before')
             WHERE turn_item_id = 'item:1';
             INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
               stream_version, event_type, occurred_at, actor_kind, payload_json,
               metadata_json, application_event_version)
             VALUES ('event:later', 'thread', 'thread:auth', 1000, 'turn-item.updated',
               '2026-09-28T00:00:00.000Z', 'server', '{}', '{}', 2);",
        )
        .await?;
    let again = frames(&server, &request).await?;
    assert_eq!(total(&again), Some(json!(0)));
    Ok(())
}

/// The steps that no search shows are most of a long thread: they are not
/// read, neither the thread's own nor those of the thread it was forked from.
/// Here reading one would fail.
#[tokio::test]
async fn what_is_not_searched_is_not_read() -> Result<()> {
    let recorded = recorded()?;
    let whole = Server::new(&recorded["tables"], 0).await?;
    let unreadable = Server::new(&recorded["tables"], 0).await?;
    unreadable
        .write(
            "UPDATE orchestration_v2_projection_turn_items
             SET payload_json = '{}' WHERE type = 'reasoning';
             INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
               run_id, ordinal, type, status, updated_at, payload_json)
             SELECT 'item:unread:' || type.value || ':' || message.turn_item_id,
               message.thread_id, message.run_id, message.ordinal, type.value, 'completed',
               message.updated_at, '{}'
             FROM orchestration_v2_projection_turn_items AS message,
               json_each('[\"command_execution\",\"file_change\"]') AS type
             WHERE message.type = 'user_message';",
        )
        .await?;
    for thread in ["thread:auth", "thread:fork"] {
        let request = json!({ "threadId": thread, "query": "auth", "skills": [] });
        let found = frames(&whole, &request).await?;
        assert_ne!(
            found.last().map(|last| &last["totalMatches"]),
            Some(&json!(0))
        );
        assert_eq!(texts(&frames(&unreadable, &request).await?), texts(&found));
    }
    Ok(())
}

/// A stored message that nests without end neither ends the server nor hides
/// what the thread says beside it.
#[tokio::test]
async fn a_thread_with_a_deeply_nested_message_is_searched() -> Result<()> {
    let recorded = recorded()?;
    let server = Server::new(&recorded["tables"], 0).await?;
    let request = json!({ "threadId": "thread:auth", "query": "auth", "skills": [] });
    let before = frames(&server, &request).await?;
    server
        .write(
            "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id,
               run_id, ordinal, type, status, updated_at, payload_json)
             SELECT 'item:deep', thread_id, run_id, 1000, type, status, updated_at,
               json_set(payload_json, '$.id', 'item:deep', '$.ordinal', 1000,
                 '$.messageId', 'reply:deep', '$.text',
                 replace(hex(zeroblob(50000)), '0', '> ') || 'buried *words*')
             FROM orchestration_v2_projection_turn_items
             WHERE type = 'assistant_message' AND thread_id = 'thread:auth' LIMIT 1;
             INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
               stream_version, event_type, occurred_at, actor_kind, payload_json,
               metadata_json, application_event_version)
             VALUES ('event:deep', 'thread', 'thread:auth', 1000, 'turn-item.updated',
               '2026-09-28T00:00:00.000Z', 'server', '{}', '{}', 2);",
        )
        .await?;
    let deep = json!({ "threadId": "thread:auth", "query": "buried words", "skills": [] });
    let found = frames(&server, &deep).await?;
    assert_eq!(
        found.last().map(|last| &last["totalMatches"]),
        Some(&json!(1))
    );
    let after = frames(&server, &request).await?;
    let total = |frames: &[Value]| frames.last().map(|last| last["totalMatches"].clone());
    assert_eq!(total(&after), total(&before));
    Ok(())
}
