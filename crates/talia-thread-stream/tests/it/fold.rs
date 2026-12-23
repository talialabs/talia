//! Nothing is lost in a fold: every recorded thread, read folded, every fold
//! opened and the older history read to its start, put together as the client
//! does (`threadHistoryMerge.ts`), is the whole thread again.

use std::collections::HashSet;

use axum::routing::MethodRouter;
use serde_json::{Value, json};

use crate::http::{answer, packed, request, server};

/// What a client asks for with its ways to fold.
const FOLDS: [&str; 2] = ["deferWork=1", "deferWork=1&deferTurns=1"];

struct Server<'a> {
    router: &'a MethodRouter,
    /// Of a recorded request: the protocol and a session.
    headers: Value,
    thread: String,
}

impl Server<'_> {
    async fn get(&self, rest: &str) -> anyhow::Result<Option<Value>> {
        let thread = self.thread.replace('%', "%25").replace(':', "%3A");
        let path = format!("/api/orchestration/threads/{thread}{rest}");
        let request = request(&json!({ "path": path, "headers": self.headers }))?;
        let (head, body) = answer(self.router.clone(), request).await?;
        if head["status"] != 200 {
            return Ok(None);
        }
        Ok(Some(talia_json::from_str(&body)?))
    }

    async fn whole(&self) -> anyhow::Result<Vec<Value>> {
        let full = self.get("").await?;
        Ok(full.map_or_else(Vec::new, |full| {
            list(&full["projection"]["visibleTurnItems"])
        }))
    }
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn key(row: &Value) -> (String, String) {
    let part = |name: &str| text(&row[name]).to_owned();
    (part("sourceThreadId"), part("sourceItemId"))
}

fn ordinal(row: &Value) -> u64 {
    row["item"]["ordinal"].as_u64().unwrap_or_default()
}

fn escaped(id: &str) -> String {
    id.replace('%', "%25").replace(':', "%3A")
}

/// The rows a client holds.
struct Client {
    rows: Vec<Value>,
    folds: usize,
}

impl Client {
    /// Puts an older page before what is held. A row that both have, such as a
    /// stop sent along with its result, goes where the page has it.
    fn older(&mut self, page: Vec<Value>) {
        let named: HashSet<_> = page.iter().map(key).collect();
        self.rows.retain(|row| !named.contains(&key(row)));
        self.rows.splice(0..0, page);
    }

    /// Puts what was behind the row at `at` in its place.
    fn opened(&mut self, at: usize, page: Vec<Value>, next: &Value) -> anyhow::Result<()> {
        let anchor = self.rows[at].clone();
        let last = anchor["item"]["deferredWork"]["lastOrdinal"]
            .as_u64()
            .unwrap_or_default();
        for row in &page {
            let within = row["sourceThreadId"] == anchor["sourceThreadId"]
                && (ordinal(&anchor)..=last).contains(&ordinal(row));
            anyhow::ensure!(within, "{:?} is not behind {:?}", key(row), key(&anchor));
        }
        let after = self.rows[at + 1..].iter().take_while(|row| {
            row["sourceThreadId"] == anchor["sourceThreadId"]
                && row["visibility"] != "synthetic"
                && ordinal(row) <= last
        });
        let end = at + 1 + after.count();
        let named: HashSet<_> = page.iter().map(key).collect();
        let kept = self.rows[at..end].iter();
        let kept = kept.filter(|row| !named.contains(&key(row))).cloned();
        let mut section: Vec<Value> = page.into_iter().chain(kept).collect();
        for row in &mut section {
            if key(row) == key(&anchor) {
                *row = anchor.clone();
                if next.is_null() {
                    row["item"]
                        .as_object_mut()
                        .map(|item| item.shift_remove("deferredWork"));
                } else {
                    row["item"]["deferredWork"]["cursor"] = next.clone();
                }
            }
        }
        section.sort_by_key(ordinal);
        self.rows.splice(at..end, section);
        Ok(())
    }

    /// Opens every fold, each to its first row. A fold that the server no
    /// longer has goes with its first row.
    async fn open_all(&mut self, server: &Server<'_>) -> anyhow::Result<()> {
        let mut at = 0;
        while at < self.rows.len() {
            let work = self.rows[at]["item"]["deferredWork"].clone();
            if work.is_null() {
                at += 1;
                continue;
            }
            self.folds += 1;
            let anchor = key(&self.rows[at]);
            let rest = format!(
                "/history?view=work&throughEntryId={}&cursor={}",
                escaped(&anchor.1),
                text(&work["cursor"])
            );
            let Some(page) = server.get(&rest).await? else {
                self.rows.remove(at);
                continue;
            };
            let turn = page["deferredTurn"] == true;
            // The client refuses a page of work alone for a fold of a turn.
            anyhow::ensure!(
                turn || work["deferredTurn"] != true,
                "{anchor:?} opened without its turn"
            );
            let next = &page["nextCursor"];
            anyhow::ensure!(*next != work["cursor"], "{anchor:?} does not open");
            self.opened(at, list(&page["items"]), next)?;
            at = self
                .rows
                .iter()
                .position(|row| key(row) == anchor)
                .ok_or_else(|| anyhow::anyhow!("{anchor:?} was lost"))?;
        }
        Ok(())
    }

    /// Reads the history before `cursor` to the thread's start.
    async fn read_older(
        &mut self,
        server: &Server<'_>,
        mut cursor: Value,
        flags: &str,
    ) -> anyhow::Result<()> {
        while let Some(before) = cursor.as_str() {
            let rest = format!("/history?cursor={before}&{flags}");
            let page = server.get(&rest).await?;
            let page = page.ok_or_else(|| anyhow::anyhow!("no page {rest}"))?;
            anyhow::ensure!(page["nextCursor"] != cursor, "{rest} leads nowhere");
            self.older(list(&page["items"]));
            cursor = page["nextCursor"].clone();
        }
        Ok(())
    }
}

/// Compares rows with their places, and says where they first differ.
fn same(case: &str, found: &[Value], expected: &[Value]) -> anyhow::Result<()> {
    let bare = |row: &Value| {
        let mut row = row.clone();
        if let Some(row) = row.as_object_mut() {
            row.shift_remove("position");
        }
        row
    };
    for (at, (found, expected)) in found.iter().zip(expected).enumerate() {
        anyhow::ensure!(
            key(found) == key(expected),
            "{case}: row {at} is {:?}, expected {:?}",
            key(found),
            key(expected)
        );
        let (found, expected) = (bare(found), bare(expected));
        anyhow::ensure!(
            found == expected,
            "{case}: row {at} is {found}, expected {expected}"
        );
    }
    anyhow::ensure!(
        found.len() == expected.len(),
        "{case}: {} rows, expected {}",
        found.len(),
        expected.len()
    );
    Ok(())
}

/// The threads of a recording that can be read, and headers to read them with.
fn threads(recording: &Value) -> (Vec<String>, Value) {
    let rows = &recording["rows"]["orchestration_v2_projection_threads"];
    let id = list(&rows[0]).iter().position(|name| name == "thread_id");
    let ids = rows.as_array().into_iter().flatten().skip(1);
    let ids = ids.map(|row| text(&row[id.unwrap_or_default()]).to_owned());
    // The first request of every recording is an ordinary one.
    (
        ids.collect(),
        recording["requests"][0]["request"]["headers"].clone(),
    )
}

/// Reads every thread of `before` folded, and what is behind the folds and
/// before the window from `after`, where more happened.
async fn put_together(name: &str, before: &str, after: Option<&str>) -> anyhow::Result<usize> {
    let before: Value = talia_json::from_str(before)?;
    let (ids, headers) = threads(&before);
    let (_directory, first) = server(&before).await?;
    let later = match after {
        Some(after) => {
            let after: Value = talia_json::from_str(after)?;
            Some((server(&after).await?, threads(&after).1))
        }
        None => None,
    };
    let mut folds = 0;
    for thread in ids {
        let at_first = Server {
            router: &first,
            headers: headers.clone(),
            thread: thread.clone(),
        };
        let then = match &later {
            Some(((_, router), headers)) => Server {
                router,
                headers: headers.clone(),
                thread: thread.clone(),
            },
            None => Server {
                headers: headers.clone(),
                thread: thread.clone(),
                ..at_first
            },
        };
        let whole = at_first.whole().await?;
        let Some(last) = whole.last() else {
            continue;
        };
        let last = talia_timeline::paging::Cursor {
            snapshot_sequence: 0,
            source_thread_id: text(&last["sourceThreadId"]).to_owned(),
            source_item_id: text(&last["sourceItemId"]).to_owned(),
            position: whole.len() as u64,
            ordinal: None,
            inclusive: true,
            deferred_turn: false,
            deferred_subagents: None,
        };
        let still: HashSet<_> = then.whole().await?.iter().map(key).collect();
        for flags in FOLDS {
            let case = format!("{name}: {thread} with {flags}");
            // As a client opens the thread.
            let window = at_first.get(&format!("/bounded?{flags}")).await?;
            let window = window.ok_or_else(|| anyhow::anyhow!("{case}: no window"))?;
            let mut client = Client {
                rows: list(&window["projection"]["visibleTurnItems"]),
                folds: 0,
            };
            client
                .read_older(&then, window["historyCursor"].clone(), flags)
                .await?;
            // Opening asks what the client was given, however late.
            client.open_all(&then).await?;
            // The client drops the rows of an undone run as it hears of it.
            let stays = |row: &Value| still.contains(&key(row));
            client.rows.retain(stays);
            let expected: Vec<Value> = whole.iter().filter(|row| stays(row)).cloned().collect();
            same(&case, &client.rows, &expected)?;
            folds += client.folds;

            if later.is_some() {
                continue;
            }
            // Jumps fold work of any length: to the start, and to rows inside.
            let quarter = whole.len() / 4;
            for target in [0, quarter, quarter * 3] {
                let target = &whole[target];
                let jump = format!(
                    "/history?cursor={}&{flags}&throughEntryId={}",
                    last.encode(),
                    escaped(text(&target["sourceItemId"]))
                );
                let case = format!("{case}: a jump to {:?}", key(target));
                let page = at_first.get(&jump).await?;
                let page = page.ok_or_else(|| anyhow::anyhow!("{case}: no page"))?;
                let mut client = Client {
                    rows: list(&page["items"]),
                    folds: 0,
                };
                client
                    .read_older(&at_first, page["nextCursor"].clone(), flags)
                    .await?;
                client.open_all(&at_first).await?;
                same(&case, &client.rows, &whole)?;
                folds += client.folds;
            }
        }
    }
    Ok(folds)
}

macro_rules! put_together {
    ($($test:ident: $file:literal $(then $after:literal)?, $folds:expr;)*) => {
        $(
            #[tokio::test]
            async fn $test() -> anyhow::Result<()> {
                if !talia_timeline::FOLDING {
                    return Ok(());
                }
                let before = packed(include_bytes!(concat!("../http/folded-", $file, ".json.gz")))?;
                #[allow(unused_mut, unused_assignments)]
                let mut after: Option<String> = None;
                $(after = Some(packed(include_bytes!(
                    concat!("../http/folded-", $after, ".json.gz")
                ))?);)?
                let folds = put_together($file, &before, after.as_deref()).await?;
                anyhow::ensure!(folds >= $folds, "only {folds} folds");
                Ok(())
            }
        )*
    };
}

put_together! {
    mixed: "mixed", 8;
    replies: "replies", 8;
    blocked: "blocked", 4;
    attempts: "attempts", 8;
    helpers: "helpers", 8;
    live: "live", 6;
    agents: "agents", 6;
    many: "many", 20;
    family: "family", 20;
    changing: "changing", 6;
    kinds: "kinds", 12;
    converted: "converted", 12;
    a_fork_after_its_source_went_on: "family" then "family-later", 10;
    after_a_new_turn: "changing" then "changing-later", 6;
    after_turns_were_undone: "changing" then "changing-undone", 4;
}

macro_rules! recorded_threads {
    ($($test:ident: $file:literal,)*) => {
        $(
            #[tokio::test]
            async fn $test() -> anyhow::Result<()> {
                let recording = include_str!(concat!("../http/", $file, ".json"));
                put_together($file, recording, None).await.map(|_| ())
            }
        )*
    };
}

recorded_threads! {
    synthetic: "synthetic",
    history: "history",
    detached: "detached",
    claude_message_steering: "claudeAgent-message_steering",
    claude_multi_turn: "claudeAgent-multi_turn",
    claude_subagent: "claudeAgent-subagent",
    claude_thread_rollback: "claudeAgent-thread_rollback",
    claude_tool_call_read_only: "claudeAgent-tool_call_read_only",
    codex_proposed_plan: "codex-proposed_plan",
    codex_subagent_v2_nested: "codex-subagent_v2_nested",
    kiro_fork_from_turn: "kiro-kiro_fork_from_turn",
}
