//! `t3_thread_read` (`OrchestratorMcpService.readThread`).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Map, Value};
use talia_kernel::RecordFilter;
use talia_model::{MessageId, RecordField, RunStatus, ThreadId, TurnItem};
use talia_timeline::VisibleItem;

use super::access::{Services, failed, id_argument, text};
use super::item::{Entry, json_bytes};
use super::rows::{self, Counted, Fields, Records, View};
use super::{MAX_RESULT_BYTES, links, output};
use crate::caller::Caller;
use crate::tool::{ToolError, ToolOutput};

const DEFAULT_LIMIT: usize = 10;
const DEFAULT_RUNS: usize = 1;
const DEFAULT_CHARS: usize = 500;
const TRUNCATED_NOTE: &str = "Some items are cut off (`textTruncated`). For the rest, raise `maxCharsPerItem`, or read again with that `itemId` and `textOffset=nextTextOffset`.";

/// Which items of the timeline are asked for.
struct Asked {
    item: Option<String>,
    after: Option<i64>,
    before: Option<i64>,
    limit: usize,
    /// Tool calls and the like too, not only what was said.
    activity: bool,
}

struct Page {
    rows: Vec<VisibleItem>,
    total: usize,
    has_more: bool,
    has_earlier: bool,
}

fn position(row: &VisibleItem) -> i64 {
    i64::try_from(row.position).unwrap_or(i64::MAX)
}

fn is_said(row: &VisibleItem) -> bool {
    matches!(
        row.item.as_ref(),
        TurnItem::UserMessage(_) | TurnItem::AssistantMessage(_) | TurnItem::ProposedPlan(_)
    )
}

impl Asked {
    fn newest_first(&self) -> bool {
        self.before.is_some() || self.after.is_none()
    }

    /// `getTimelinePage`.
    fn page(&self, rows: Vec<VisibleItem>) -> Page {
        let total = rows.len();
        let mut in_view = rows;
        in_view.retain(|row| match &self.item {
            None => self.activity || is_said(row),
            Some(id) => row.source_item_id.as_str() == id,
        });
        let first = in_view.first().map(position);
        let last = in_view.last().map(position);
        let before = self.before.unwrap_or(i64::MAX);
        let after = self.after.unwrap_or(-1);
        let mut rows = in_view;
        if self.item.is_none() {
            rows.retain(|row| position(row) > after && position(row) < before);
        }
        let matching = rows.len();
        if self.newest_first() {
            rows.drain(..matching.saturating_sub(self.limit));
        } else {
            rows.truncate(self.limit);
        }
        let start = rows.first().map_or(after + 1, position);
        Page {
            total,
            has_more: if self.newest_first() {
                // Without a bound nothing comes after the newest.
                self.before.is_some() && last.unwrap_or(-1) >= before
            } else {
                matching > rows.len()
            },
            has_earlier: first.is_some_and(|first| first < start),
            rows,
        }
    }
}

/// The items that fit one answer, from the end the caller pages toward, and
/// where they begin in the page (`timelineItemsWithinBudget`).
fn within_budget(
    envelope: usize,
    entries: &[Entry],
    chars: usize,
    offset: usize,
    newest_first: bool,
) -> (Vec<Value>, usize) {
    // A huge title must not leave the items one character each.
    let budget = MAX_RESULT_BYTES
        .saturating_sub(envelope)
        .max(MAX_RESULT_BYTES / 2);
    let mut items: Vec<Value> = Vec::new();
    let mut bytes = 0;
    let ordered: Box<dyn Iterator<Item = &Entry>> = if newest_first {
        Box::new(entries.iter().rev())
    } else {
        Box::new(entries.iter())
    };
    for entry in ordered {
        let item = entry.whole_page(chars, offset);
        bytes += json_bytes(&item) + usize::from(!items.is_empty());
        if bytes <= budget {
            items.push(item);
            continue;
        }
        if items.is_empty() {
            items.push(entry.page_within(chars, offset, budget));
        }
        break;
    }
    if newest_first {
        items.reverse();
        let start = entries.len() - items.len();
        return (items, start);
    }
    (items, 0)
}

fn number(arguments: &Map<String, Value>, key: &str) -> Option<i64> {
    let number = arguments.get(key)?.as_f64()?;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the schema allows whole numbers"
    )]
    Some(number as i64)
}

fn count(arguments: &Map<String, Value>, key: &str) -> Option<usize> {
    number(arguments, key).and_then(|it| usize::try_from(it).ok())
}

impl Services {
    /// The thread a read names, also by a copied id with raw colons
    /// (`loadReadableThread`).
    async fn readable(&self, caller: &Caller, thread_id: &str) -> Result<Value, ToolError> {
        let mut shell = self.shell(thread_id).await.map_err(failed)?;
        if shell.is_none()
            && let Some(stored) = links::readable_delegated_task(thread_id)
        {
            shell = self.shell(&stored).await.map_err(failed)?;
        }
        match shell {
            Some(shell) => Ok(shell),
            None => {
                let message = format!("Thread {thread_id} is no longer available.");
                Err(self.not_found(caller, thread_id, &message).await)
            }
        }
    }

    /// The runs a read shows, with the turns behind them and open requests.
    async fn records(&self, id: &ThreadId, runs: usize) -> Result<Records, ToolError> {
        let reads = self.reads()?;
        let filter = RecordFilter {
            runtime_request_statuses: Some(vec!["pending"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Runs, RecordField::RuntimeRequests];
        let found = reads.thread_records(id, &fields, filter).await;
        let mut found = found.map_err(failed)?;
        // The newest runs, and every run that still goes on. Here because the
        // read's own filter for the newest ones is not built.
        let mut ordinals: Vec<_> = found.runs.iter().map(|run| run.ordinal).collect();
        ordinals.sort_unstable_by(|left, right| right.cmp(left));
        ordinals.truncate(runs);
        found.runs.retain(|run| {
            let goes_on = matches!(
                run.status,
                RunStatus::Preparing
                    | RunStatus::Starting
                    | RunStatus::Running
                    | RunStatus::Waiting
            );
            goes_on || ordinals.contains(&run.ordinal)
        });
        let attempts: Vec<_> = found
            .runs
            .iter()
            .filter_map(|run| run.active_attempt_id.clone())
            .collect();
        if !found.runs.is_empty() {
            let filter = RecordFilter {
                provider_turn_attempt_ids: Some(attempts),
                ..RecordFilter::default()
            };
            let turns = reads.thread_records(id, &[RecordField::ProviderTurns], filter);
            found.provider_turns = turns.await.map_err(failed)?.provider_turns;
        }
        Ok(Records::of(&found))
    }

    /// The messages behind the rows, by the thread they are stored in.
    async fn messages(
        &self,
        rows: &[VisibleItem],
    ) -> Result<HashMap<ThreadId, Vec<Value>>, ToolError> {
        let mut wanted: HashMap<ThreadId, Vec<MessageId>> = HashMap::new();
        for row in rows {
            let id = match row.item.as_ref() {
                TurnItem::UserMessage(item) => &item.message_id,
                TurnItem::AssistantMessage(item) => &item.message_id,
                _ => continue,
            };
            let ids = wanted.entry(row.source_thread_id.clone()).or_default();
            ids.push(id.clone());
        }
        let mut messages = HashMap::new();
        for (thread, ids) in wanted {
            let filter = RecordFilter {
                message_ids: Some(ids),
                ..RecordFilter::default()
            };
            let reads = self.reads()?;
            let found = reads.thread_records(&thread, &[RecordField::Messages], filter);
            let found = found.await.map_err(failed)?;
            let found = found.messages.iter();
            let found = found.filter_map(|it| talia_contracts::stored::to_value(it).ok());
            messages.insert(thread, found.collect());
        }
        Ok(messages)
    }

    pub(super) async fn read_thread(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let _turn = self.history_read().await?;
        self.caller(caller).await?;
        let named = id_argument(arguments, "threadId").unwrap_or_default();
        let shell = self.readable(caller, named).await?;
        let id = text(&shell, "id").unwrap_or_default().to_owned();
        let id = ThreadId::try_from(id).map_err(failed)?;

        let asked = Asked {
            item: id_argument(arguments, "itemId").map(str::to_owned),
            after: number(arguments, "afterPosition"),
            before: number(arguments, "beforePosition"),
            limit: count(arguments, "limit").unwrap_or(DEFAULT_LIMIT),
            activity: text(&Value::Object(arguments.clone()), "view") == Some("activity"),
        };
        let run_limit = count(arguments, "runLimit");
        let implied = if asked.item.is_some() || asked.after.is_some() {
            0
        } else {
            DEFAULT_RUNS
        };
        let records = self.records(&id, run_limit.unwrap_or(implied)).await?;
        let newest_first = asked.newest_first();
        let (before, paged) = (asked.before, asked.after.is_some() || asked.item.is_some());
        let of = id.clone();
        let read = self.store.get().read(move |conn| {
            let runs: i64 = conn.query_row(
                "SELECT COUNT(*) FROM orchestration_v2_projection_runs WHERE thread_id = ?",
                [of.as_str()],
                |row| row.get(0),
            )?;
            // The page is chosen without what the items hold, and only its own
            // rows are read in full: a long thread is tens of megabytes.
            let index = talia_timeline::read::history_projection(conn, &of)?;
            let mut page = asked.page(index.visible_turn_items);
            talia_timeline::hydrate(conn, &mut page.rows)?;
            Ok::<_, talia_timeline::Error>((usize::try_from(runs).unwrap_or(0), page))
        });
        let (run_count, page) = read.await.map_err(failed)?;
        let messages = self.messages(&page.rows).await?;

        let total = i64::try_from(page.total).unwrap_or(i64::MAX);
        let first_page = !paged && before.is_none_or(|before| before >= total);
        let view = View {
            caller,
            environment_id: self.environment_id().await?,
            now: self.env.get().clock.now_millis(),
        };
        let counted = Counted {
            runs: run_count,
            items: page.total,
            first_page,
        };
        let thread = rows::detail(&view, &records, &shell, &counted);
        let shown_runs = run_limit.unwrap_or(if first_page { DEFAULT_RUNS } else { 0 });
        let recent_runs = records.recent_runs(shown_runs);

        let mut envelope = Fields::default();
        envelope
            .set("thread", thread.clone())
            .set("recentRuns", recent_runs.clone())
            .set("nextPosition", Value::Null)
            .set("hasMore", false)
            .maybe("earlierPosition", page.has_earlier.then_some(0))
            .set("note", TRUNCATED_NOTE)
            .set("items", Vec::<Value>::new());
        let no_messages = Vec::new();
        let entries: Vec<Entry> = page
            .rows
            .iter()
            .map(|row| {
                let messages = messages.get(&row.source_thread_id);
                Entry::new(row, messages.unwrap_or(&no_messages))
            })
            .collect();
        let chars = count(arguments, "maxCharsPerItem").unwrap_or(DEFAULT_CHARS);
        let offset = match arguments.contains_key("itemId") {
            true => count(arguments, "textOffset").unwrap_or(0),
            false => 0,
        };
        let envelope = json_bytes(&envelope.into_value());
        let (items, start) = within_budget(envelope, &entries, chars, offset, newest_first);

        let earlier = (page.has_earlier || start > 0)
            .then(|| items.first().map(|item| item["position"].clone()))
            .flatten();
        let next = items.last().map(|item| item["position"].clone());
        let cut = items.iter().any(|item| item["textTruncated"] == true);
        let more = page.has_more || (!newest_first && items.len() < page.rows.len());
        let mut result = Fields::default();
        result
            .set("thread", thread)
            .set("recentRuns", recent_runs)
            .set("items", items)
            .set("nextPosition", next)
            .set("hasMore", more)
            .maybe("earlierPosition", earlier)
            .maybe("note", cut.then_some(TRUNCATED_NOTE));
        Ok(output("t3_thread_read", &result.into_value()))
    }
}
