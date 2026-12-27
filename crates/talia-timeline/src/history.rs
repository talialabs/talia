//! A page of the history before a window (`ProjectionStore.ts`,
//! `readThreadHistoryPage`): the newest rows before the cursor, cut for the
//! wire and bounded by what they cost there.
//!
//! As upstream, it reads an index of the rows first and in full only those of
//! the page ([`records::item_index`], [`records::hydrate`]). A page of a thread
//! that is no fork reads the index of the rows near its cursor alone
//! ([`window`]); what needs the whole index keeps it until the thread's next
//! event ([`HistoryCache`]).
//!
//! A client can leave finished work folded, and open one fold at a time
//! ([`folding`]).
//!
//! A jump far up gets a page around its target alone (`readDetachedHistoryPage`),
//! for a client that can hold a gap.

mod cache;
mod folding;
#[cfg(test)]
mod tests;
mod window;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub use cache::HistoryCache;
use cache::Index;
pub use folding::DELETED_STEPS;
use folding::Folding;
use window::Below;

use serde_json::{Map, Value};
use talia_model::{Message, MessageId, NodeId, RunId, Subagent, ThreadId, TurnItem};
use talia_store::rusqlite::Connection;
use talia_store::rusqlite::types::Value as Sql;

use crate::dedupe::{self, Records, SubagentBodies};
use crate::error::{Error, Result};
use crate::fold::{self, DeferredWork, Facts, FactsOf, Fold, Work};
use crate::item::{self, Item};
use crate::paging::{self, Cursor, Page, Prefix, encoded_bytes, is_human_user_message};
use crate::policy::{self, PagePolicy};
use crate::projection::VisibleItem;
use crate::read;
use crate::records;
use crate::response::{WireOptions, intern_top_ids};
use crate::rows::{self, id_list};
use crate::visibility;
use crate::wire;

/// What a client asked of `/history`.
#[derive(Clone, Debug)]
pub struct HistoryRequest {
    pub cursor: Cursor,
    /// A message or item the page is to reach.
    pub through_entry_id: Option<String>,
    /// Reach the first row of the thread.
    pub through_start: bool,
    /// Messages and what else a conversation shows, without the work.
    pub conversation_only: bool,
    /// The client can hold a gap between this page and the rows it has.
    pub detach: bool,
    pub work: Work,
}

/// A jump closer to the cursor than this loads with the rows between them.
const DETACH_MIN_ROWS: usize = 1_000;
/// How far past its target a detached page runs, in rows and in turns.
const DETACHED_LEAD_ROWS: usize = 350;
const DETACHED_USER_TURN_LIMIT: i64 = 20;
const DETACHED_LEAD_TURNS: usize = DETACHED_USER_TURN_LIMIT as usize - 3;
/// Where the page ends when the lead does not fit.
const DETACHED_TRAILING_ROWS: usize = 30;

/// `THREAD_HISTORY_DETACHED_PAGE_POLICY`.
const DETACHED_PAGE: PagePolicy = PagePolicy {
    max_user_turns: DETACHED_USER_TURN_LIMIT,
    max_items: policy::PAGE.max_turn_items,
    trim_unmatched_turn: false,
    ..policy::PAGE
};

/// What a conversation shows (`isConversationHistoryItem`).
fn is_conversation(item: &TurnItem) -> bool {
    !matches!(
        item,
        TurnItem::CommandExecution(_)
            | TurnItem::Reasoning(_)
            | TurnItem::FileChange(_)
            | TurnItem::DynamicTool(_)
    )
}

/// The policy of a page, which a jump to an entry widens
/// (`olderHistoryPagePolicy`).
fn page_policy(rows: &[VisibleItem], cursor: &Cursor, through: Option<&str>) -> PagePolicy {
    let older = policy::OLDER_PAGE;
    let Some(through) = through else {
        return older;
    };
    let end = cursor.end_index(rows);
    let target = rows.iter().position(|row| {
        let id = item::message_id(&row.item)
            .map_or_else(|| item::id(&row.item).as_str(), MessageId::as_str);
        id == through
    });
    let Some(target) = target.filter(|target| *target < end) else {
        return older;
    };
    // The page stops at the user turn that holds the target.
    let turns = rows[target..end]
        .iter()
        .filter(|row| item::is_user_turn(&row.item))
        .count() as i64;
    PagePolicy {
        max_user_turns: turns + i64::from(!item::is_user_turn(&rows[target].item)),
        max_items: 4_000,
        max_turn_items: 4_000,
        max_raw_turns: i64::MAX,
        max_encoded_bytes: 8 * 1024 * 1024,
        trim_unmatched_turn: false,
    }
}

/// The subagents of the thread's own rows, in their listed order.
fn subagent_ids<'a>(rows: &'a [VisibleItem], thread_id: &ThreadId) -> Vec<&'a str> {
    rows.iter()
        .filter(|row| row.source_thread_id == *thread_id)
        .filter_map(|row| match &*row.item {
            TurnItem::Subagent(item) => Some(item.subagent_id.as_str()),
            _ => None,
        })
        .collect()
}

/// The message of a reply of the thread's own.
fn reply_id<'a>(row: &'a VisibleItem, thread_id: &ThreadId) -> Option<&'a str> {
    match &*row.item {
        TurnItem::AssistantMessage(item) if row.source_thread_id == *thread_id => {
            Some(item.message_id.as_str())
        }
        _ => None,
    }
}

/// What each subagent record costs, as stored.
fn subagent_sizes(
    conn: &Connection,
    thread_id: &ThreadId,
    ids: &[&str],
) -> Result<HashMap<String, usize>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut statement = conn.prepare_cached(
        "SELECT subagent_id, octet_length(payload_json)
         FROM orchestration_v2_projection_subagents
         WHERE thread_id = ?1 AND subagent_id IN (SELECT value FROM json_each(?2))",
    )?;
    let sizes = statement
        .query_map([thread_id.as_str(), &id_list(ids.iter().copied())], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .map(|row| row.map(|(id, bytes)| (id, usize::try_from(bytes).unwrap_or(0))))
        .collect::<std::result::Result<_, _>>()?;
    Ok(sizes)
}

/// The rows cut for the wire, newest first until they cost more than the page
/// may: the first too many stays, so that the selection sees there is more.
/// The cost of each is returned at its position. `messages` are what the
/// records cost that go out with the replies.
fn materialize(
    conn: &Connection,
    thread_id: &ThreadId,
    candidates: &[VisibleItem],
    policy: &PagePolicy,
    mut messages: HashMap<String, usize>,
) -> Result<(Vec<VisibleItem>, HashMap<u64, usize>)> {
    let sizes = subagent_sizes(conn, thread_id, &subagent_ids(candidates, thread_id))?;
    let mut counted: HashSet<String> = HashSet::new();
    let mut costs = HashMap::new();
    let mut loaded = Vec::new();
    let mut total = 0;
    for row in candidates.iter().rev() {
        let mut row = row.clone();
        row.item = wire::turn_item(&row.item, false);
        let subagent = match &*row.item {
            TurnItem::Subagent(item) if row.source_thread_id == *thread_id => {
                let id = item.subagent_id.as_str();
                counted
                    .insert(id.to_owned())
                    .then(|| sizes.get(id).copied().unwrap_or(0))
            }
            _ => None,
        };
        // Measured at the position it has in the page, counted from the end.
        let mut measured = row.clone();
        measured.position = loaded.len() as u64;
        // Each record goes out once.
        let message = reply_id(&row, thread_id).and_then(|id| messages.remove(id));
        let bytes = encoded_bytes(&measured) + subagent.or(message).unwrap_or(0);
        costs.insert(row.position, bytes);
        total += bytes;
        let full = !loaded.is_empty() && total > policy.max_encoded_bytes;
        loaded.push(row);
        if full {
            break;
        }
    }
    loaded.reverse();
    Ok((loaded, costs))
}

/// What came before the rows of a page.
fn prefix_of(before: &[VisibleItem]) -> Prefix {
    let started_runs: HashSet<RunId> = before
        .iter()
        .filter(|row| {
            matches!(
                *row.item,
                TurnItem::UserMessage(_) | TurnItem::Notification(_)
            )
        })
        .filter_map(|row| item::run_id(&row.item).cloned())
        .collect();
    Prefix {
        started_runs,
        has_user_turn: before.iter().any(|row| item::is_user_turn(&row.item)),
        has_human_user_message: before.iter().any(|row| is_human_user_message(&row.item)),
    }
}

/// The interrupt requests a page's results need and the page lacks: a client
/// reads a result without its request as a steer, and hides it.
fn missing_interrupt_requests(history: &[VisibleItem], page: &[VisibleItem]) -> Vec<VisibleItem> {
    let mut runs: HashSet<&RunId> = page
        .iter()
        .filter(|row| matches!(*row.item, TurnItem::RunInterruptResult(_)))
        .filter_map(|row| item::run_id(&row.item))
        .collect();
    for row in page {
        if matches!(*row.item, TurnItem::RunInterruptRequest(_))
            && let Some(run) = item::run_id(&row.item)
        {
            runs.remove(run);
        }
    }
    history
        .iter()
        .filter(|row| {
            matches!(*row.item, TurnItem::RunInterruptRequest(_))
                && item::run_id(&row.item).is_some_and(|run| runs.contains(run))
        })
        .cloned()
        .collect()
}

/// The first row of the thread, or of its conversation: how far `throughStart`
/// reaches.
fn first_entry(rows: &[VisibleItem], conversation_only: bool) -> Option<String> {
    rows.iter()
        .find(|row| {
            !conversation_only
                || matches!(
                    *row.item,
                    TurnItem::UserMessage(_)
                        | TurnItem::AssistantMessage(_)
                        | TurnItem::ProposedPlan(_)
                )
        })
        .map(|row| row.source_item_id.to_string())
}

/// The records a page's bodies may be left to.
struct PageRecords<'a> {
    messages: &'a [Message],
    subagents: &'a [Subagent],
}

impl Records for PageRecords<'_> {
    fn message_text(&self, id: &MessageId) -> Option<&str> {
        self.messages
            .iter()
            .find(|message| message.id == *id)
            .map(|message| message.text.as_str())
    }

    fn checkpoint_files(
        &self,
        _: &talia_model::CheckpointId,
    ) -> Option<&[talia_contracts::OrchestrationV2CheckpointFileSummary]> {
        None
    }

    fn subagent(&self, id: &NodeId) -> Option<SubagentBodies<'_>> {
        self.subagents
            .iter()
            .find(|subagent| subagent.id == *id)
            .map(SubagentBodies::from)
    }
}

/// The page's fields, from `snapshotSequence` on.
pub fn history_page(
    conn: &Connection,
    thread_id: &ThreadId,
    request: &HistoryRequest,
    options: WireOptions,
) -> Result<Map<String, Value>> {
    read_page(conn, None, thread_id, request, options, FIRST_STEP)
}

/// [`history_page`] by a reader that keeps the whole indexes it read.
pub fn history_page_cached(
    conn: &Connection,
    cache: &HistoryCache,
    thread_id: &ThreadId,
    request: &HistoryRequest,
    options: WireOptions,
) -> Result<Map<String, Value>> {
    read_page(conn, Some(cache), thread_id, request, options, FIRST_STEP)
}

/// How many rows the first window below a cursor holds; each next one holds
/// twice as many, or more when [`rows_needed`] says so.
const FIRST_STEP: Option<i64> = Some(policy::TURN_SNAPSHOT_ROW_LIMIT);

/// Pages cut from a window, for the tests to see that there are some.
#[cfg(test)]
static WINDOWED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn read_page(
    conn: &Connection,
    cache: Option<&HistoryCache>,
    thread_id: &ThreadId,
    request: &HistoryRequest,
    options: WireOptions,
    // `None` reads the whole index.
    first_step: Option<i64>,
) -> Result<Map<String, Value>> {
    let thread = records::thread(conn, thread_id)?;
    if thread.deleted_at.is_some() {
        return Err(Error::NotFound(thread_id.clone()));
    }
    let sequence = read::snapshot_sequence(conn, thread_id)?;
    let kept = match cache {
        Some(cache) => cache.current(conn, thread_id)?,
        None => None,
    };
    let folding = match request.work {
        Work::Folded(fold) => Some(fold),
        Work::Whole | Work::Opened => None,
    };
    let latest_run = match folding {
        Some(Fold::Turns) => fold::latest_started_run(conn, thread_id)?,
        _ => None,
    };
    let no_rows = Selection {
        conn,
        thread_id,
        history: &[],
        requests: &[],
        below: None,
        trusted: None,
        folding: None,
        sequence,
        conversation: request.conversation_only,
        options,
    };
    // A jump looks for its target anywhere, and an index already held answers
    // as fast.
    let near = kept.is_none()
        && first_step.is_some()
        && request.cursor.source_thread_id == thread_id.as_str();
    let inherits = visibility::inherited_fork(&thread).is_some();
    if near
        && request.work == Work::Opened
        && let Some(fields) = no_rows.opened_near(request)?
    {
        return Ok(fields);
    }
    // Without folds a fork's page may reach the rows of other threads.
    if near
        && request.work != Work::Opened
        && request.through_entry_id.is_none()
        && !request.through_start
        && (folding.is_some() || !inherits)
        && let Some(mut step) = first_step
        && let Some(upper) = window::cursor_ordinal(conn, thread_id, &request.cursor)?
    {
        loop {
            let trusted = window::rows_below(conn, thread_id, upper, step)?;
            let (mut lower, mut higher) = (trusted, upper);
            if folding.is_some()
                && let Some((first, last)) =
                    folding::whole_runs(conn, thread_id, trusted.unwrap_or(0), upper)?
            {
                lower = lower.map(|lower| lower.min(first));
                higher = higher.max(last);
            }
            let window = window::read(conn, thread_id, lower, higher)?;
            // A cursor whose row is hidden falls back to its place in the
            // whole. A fork's page needs an own turn under the cursor: whether
            // an inherited one is there is not known here.
            if !window.holds(&request.cursor)
                || (inherits && !window.has_user_turn_before(&request.cursor))
            {
                break;
            }
            let facts = match folding {
                Some(_) => Facts::read(conn, thread_id, lower.unwrap_or(0)..=higher)?,
                None => FactsOf::new(),
            };
            let selection = Selection {
                history: &window.rows,
                requests: &window.requests,
                below: window.below.as_ref(),
                trusted,
                folding: folding.map(|fold| Folding {
                    fold,
                    facts: &facts,
                    limit: policy::INLINE_WORK_ITEM_LIMIT as usize,
                    retain: None,
                    latest_run: latest_run.as_deref(),
                }),
                ..no_rows
            };
            match selection.page(&request.cursor, &policy::OLDER_PAGE, None)? {
                // A page that ends at a fork's first own row goes on into the
                // inherited ones.
                Cut::Page(fields)
                    if inherits
                        && lower.is_none()
                        && fields.get("hasMoreHistory") != Some(&true.into()) =>
                {
                    break;
                }
                Cut::Page(fields) => {
                    #[cfg(test)]
                    WINDOWED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return Ok(fields);
                }
                Cut::Wider { rows } => {
                    step = rows.clamp(step.saturating_mul(2), step.saturating_mul(32));
                }
                Cut::Unreached => break,
            }
        }
    }

    let index: Arc<Index> = match (kept, cache) {
        (Some(kept), _) => kept,
        (None, Some(cache)) => cache.read(conn, thread_id)?,
        (None, None) => Arc::new(Index::read(conn, thread_id)?),
    };
    let projection = &index.projection;
    let history = &projection.visible_turn_items;
    let selection = Selection {
        history,
        requests: history,
        ..no_rows
    };
    if request.work == Work::Opened {
        return selection.opened(
            index.facts(conn)?,
            &request.cursor,
            request.through_entry_id.as_deref(),
        );
    }
    let through = request
        .through_start
        .then(|| first_entry(history, request.conversation_only))
        .flatten()
        .or_else(|| request.through_entry_id.clone());
    let selection = Selection {
        folding: match folding {
            None => None,
            Some(fold) => Some(Folding {
                fold,
                facts: index.facts(conn)?,
                // A jump that leaves no gap loads every row on its way, so all
                // the work there stays folded. The pages around a gap fold as
                // others do: they share rows.
                limit: if through.is_none() || request.detach {
                    policy::INLINE_WORK_ITEM_LIMIT as usize
                } else {
                    1
                },
                retain: through.as_deref(),
                latest_run: latest_run.as_deref(),
            }),
        },
        ..selection
    };
    // A fork shows rows of other threads, which a client cannot place beside a
    // gap.
    let forked = matches!(
        projection.thread.forked_from,
        Some(talia_contracts::OrchestrationV2AppThreadForkedFrom::Run(_))
    );
    if request.detach
        && !forked
        && let Some(through) = &through
        && let Some(fields) = selection.around(&projection.turn_items, &request.cursor, through)?
    {
        return Ok(fields);
    }
    let policy = page_policy(history, &request.cursor, through.as_deref());
    match selection.page(&request.cursor, &policy, None)? {
        Cut::Page(fields) => Ok(fields),
        Cut::Wider { .. } | Cut::Unreached => Ok(Map::new()),
    }
}

/// The id a jump names a row by: its message's, or its own.
fn entry_id(item: &TurnItem) -> &str {
    item::message_id(item).map_or_else(|| item::id(item).as_str(), MessageId::as_str)
}

/// Where a detached page around `through` may end, the better place first
/// (`readDetachedHistoryPage`). Empty when the target is near the cursor or not
/// before it. `items` are the thread's own, by ordinal.
fn detached_ends<'a>(
    items: &'a [Item],
    cursor: &Cursor,
    thread_id: &ThreadId,
    through: &str,
) -> Vec<&'a Item> {
    if cursor.source_thread_id != thread_id.as_str() {
        return Vec::new();
    }
    let by_id = |id: &str| items.iter().find(|row| item::id(row).as_str() == id);
    let from = by_id(&cursor.source_item_id)
        .map(|row| item::ordinal(row))
        .or(cursor.ordinal);
    let target = items
        .iter()
        .find(|row| {
            matches!(
                &***row,
                TurnItem::UserMessage(_) | TurnItem::AssistantMessage(_)
            ) && entry_id(row) == through
        })
        .or_else(|| by_id(through))
        .map(|row| item::ordinal(row));
    let (Some(from), Some(target)) = (from, target) else {
        return Vec::new();
    };
    if target >= from {
        return Vec::new();
    }
    let start = items.partition_point(|row| item::ordinal(row) <= target);
    let end = items.partition_point(|row| item::ordinal(row) < from);
    let between = &items[start..end.max(start)];
    if between.len() <= DETACH_MIN_ROWS {
        return Vec::new();
    }
    let lead = &between[DETACHED_LEAD_ROWS];
    let near = &between[DETACHED_TRAILING_ROWS];
    // Ending where a turn starts keeps the gap between turns.
    let turns: Vec<&Item> = between[..=DETACHED_LEAD_ROWS]
        .iter()
        .filter(|row| item::is_user_turn(row))
        .take(DETACHED_LEAD_TURNS)
        .collect();
    let primary = match turns.last() {
        Some(&turn)
            if turns.len() == DETACHED_LEAD_TURNS
                || between.partition_point(|row| item::ordinal(row) < item::ordinal(turn)) * 2
                    >= DETACHED_LEAD_ROWS =>
        {
            turn
        }
        _ => lead,
    };
    let mut ends = vec![primary];
    if item::id(near) != item::id(primary) {
        ends.push(near);
    }
    ends
}

/// Numbers the rows of a page from its first.
fn renumber(rows: &mut [VisibleItem]) {
    for (position, row) in rows.iter_mut().enumerate() {
        row.position = position as u64;
    }
}

/// What a selection came to.
enum Cut {
    Page(Map<String, Value>),
    /// The page was to reach an entry, and did not.
    Unreached,
    /// The rows given do not reach far enough down. This many might.
    Wider {
        rows: i64,
    },
}

/// How many rows a page is of when `read` rows came to `shown`. Where turns fold
/// it is of many times the rows it shows, and a window that only doubled would
/// read most of them several times.
fn rows_needed(read: usize, shown: &[VisibleItem], policy: &PagePolicy) -> i64 {
    let turns = shown.iter().filter(|row| item::is_user_turn(&row.item));
    let of = |most: i64, found: usize| {
        let read = i64::try_from(read).unwrap_or(i64::MAX);
        read.saturating_mul(most) / (found.max(1) as i64)
    };
    let rows = of(policy.max_turn_items, shown.len()).min(of(policy.max_user_turns, turns.count()));
    // A little more, for turns further down that are longer.
    rows.saturating_add(rows / 10)
}

/// The rows of a page, and what is said of the rest.
struct Rows {
    rows: Vec<VisibleItem>,
    next: Option<Cursor>,
    has_more: bool,
    has_earlier_user_message: bool,
    /// The page is alone, with a gap after it.
    detached: bool,
    /// The page is of an opened turn, whose replies the client has no records of.
    opened_turn: bool,
}

/// What every page of one read is cut from.
#[derive(Clone, Copy)]
struct Selection<'a> {
    conn: &'a Connection,
    thread_id: &'a ThreadId,
    /// The history, or its rows from some place up, as `below` says.
    history: &'a [VisibleItem],
    /// Rows among which every interrupt request of the history is.
    requests: &'a [VisibleItem],
    below: Option<&'a Below>,
    /// The lowest ordinal that a page may reach. `history` begins further down
    /// where a run that folds does.
    trusted: Option<i64>,
    folding: Option<Folding<'a>>,
    sequence: u64,
    conversation: bool,
    options: WireOptions,
}

impl Selection<'_> {
    /// The page around `through` alone, when the rows between it and the cursor
    /// are many.
    fn around(
        &self,
        items: &[Item],
        cursor: &Cursor,
        through: &str,
    ) -> Result<Option<Map<String, Value>>> {
        for end in detached_ends(items, cursor, self.thread_id, through) {
            let cursor = Cursor {
                snapshot_sequence: 0,
                source_thread_id: self.thread_id.as_str().to_owned(),
                source_item_id: item::id(end).as_str().to_owned(),
                position: 0,
                ordinal: Some(item::ordinal(end)),
                inclusive: false,
                deferred_turn: false,
                deferred_subagents: None,
            };
            if let Cut::Page(page) = self.page(&cursor, &DETACHED_PAGE, Some(through))? {
                return Ok(Some(page));
            }
        }
        Ok(None)
    }

    /// The page before `cursor`. With `reach`, only a page that holds that
    /// entry, marked as one with a gap after it.
    fn page(&self, cursor: &Cursor, policy: &PagePolicy, reach: Option<&str>) -> Result<Cut> {
        let Self {
            conn,
            thread_id,
            history,
            requests,
            below,
            trusted,
            folding,
            sequence,
            conversation,
            options: _,
        } = *self;
        let under = below.map(Below::prefix);
        let under = under.as_ref();
        let kept = folding
            .map(|folding| folding::kept(conn, history, &folding, cursor, policy, under))
            .transpose()?;
        let (shown, end, folds) = match &kept {
            Some(kept) => (&*kept.rows, kept.end, Some(&kept.folds)),
            None => (history, cursor.end_index(history), None),
        };
        // Without its row the cursor falls back to a place, which only the
        // whole index has.
        if below.is_some() && kept.is_some() && !shown.iter().any(|row| cursor.names(row)) {
            return Ok(Cut::Unreached);
        }
        let page: Page = paging::select_older(shown, end, sequence, policy, |_| 0, under);
        // The selection has to stop by itself above the lowest row given:
        // what it would take below it is unknown.
        if below.is_some()
            && page.oldest_scanned.as_ref().is_none_or(|oldest| {
                shown
                    .first()
                    .is_some_and(|lowest| lowest.source_item_id == oldest.source_item_id)
                    || trusted.is_some_and(|trusted| (item::ordinal(&oldest.item) as i64) < trusted)
            })
        {
            return Ok(Cut::Wider {
                rows: match folding {
                    Some(_) => rows_needed(cursor.end_index(history), &page.items, policy),
                    None => 0,
                },
            });
        }
        // The selection renumbers its rows; here they keep their place in history.
        let place: HashMap<(&ThreadId, &str), u64> = history
            .iter()
            .map(|row| {
                (
                    (&row.source_thread_id, row.source_item_id.as_str()),
                    row.position,
                )
            })
            .collect();
        let at = |row: &VisibleItem| {
            place
                .get(&(&row.source_thread_id, row.source_item_id.as_str()))
                .copied()
                .unwrap_or(row.position)
        };
        let mut candidates: Vec<VisibleItem> = page.items.clone();
        for row in &mut candidates {
            row.position = at(row);
        }
        let end = candidates.last().map_or(0, |row| row.position + 1);
        let has_user_turns = conversation
            && (below.is_some_and(|below| below.user_turn)
                || history
                    .iter()
                    .any(|row| row.position < end && item::is_user_turn(&row.item)));
        let oldest = candidates.first().map(|row| row.position);
        if has_user_turns {
            candidates.retain(|row| is_conversation(&row.item));
        }
        self.load(&mut candidates, folds)?;
        let (items, costs) = materialize(conn, thread_id, &candidates, policy, HashMap::new())?;
        let before_start = items.first().map(|row| row.position).or(oldest);
        let before: &[VisibleItem] = match before_start {
            Some(start) => &history[..history.partition_point(|row| row.position < start)],
            None => &[],
        };
        let mut prefix = prefix_of(before);
        if let Some(under) = under {
            prefix
                .started_runs
                .extend(under.started_runs.iter().cloned());
            prefix.has_user_turn |= under.has_user_turn;
            prefix.has_human_user_message |= under.has_human_user_message;
        }
        let bounded = paging::select_older(
            &items,
            items.len(),
            sequence,
            policy,
            |row| costs.get(&row.position).copied().unwrap_or(0),
            Some(&prefix),
        );
        // The cursor of the bounded rows is taken before they are renumbered.
        let next = if bounded.has_more_history {
            bounded.next_cursor
        } else {
            page.next_cursor
        };

        let requests = if bounded
            .items
            .iter()
            .any(|row| matches!(*row.item, TurnItem::RunInterruptResult(_)))
        {
            let mut requests = missing_interrupt_requests(requests, &bounded.items);
            for row in &mut requests {
                row.item = wire::turn_item(&row.item, false);
            }
            requests
        } else {
            Vec::new()
        };
        let mut rows: Vec<VisibleItem> = requests.into_iter().chain(bounded.items).collect();
        renumber(&mut rows);
        if conversation {
            rows.retain(|row| is_conversation(&row.item));
        }
        if let Some(reach) = reach
            && !rows
                .iter()
                .any(|row| item::id(&row.item).as_str() == reach || entry_id(&row.item) == reach)
        {
            return Ok(Cut::Unreached);
        }

        let has_more = bounded.has_more_history || page.has_more_history;
        self.fields(Rows {
            rows,
            next,
            has_more,
            has_earlier_user_message: has_more
                && if bounded.has_more_history {
                    bounded.has_earlier_user_message
                } else {
                    page.has_earlier_user_message
                },
            detached: reach.is_some(),
            opened_turn: false,
        })
        .map(Cut::Page)
    }

    /// Puts the stored items in, those that folds stand behind saying so.
    fn load(
        &self,
        rows: &mut [VisibleItem],
        folds: Option<&HashMap<u64, DeferredWork>>,
    ) -> Result<()> {
        records::hydrate(self.conn, rows)?;
        if let Some(folds) = folds.filter(|folds| !folds.is_empty()) {
            for row in rows {
                if let Some(work) = folds.get(&row.position) {
                    item::set_deferred_work(Arc::make_mut(&mut row.item), work.clone());
                }
            }
        }
        Ok(())
    }

    /// The page of an opened fold from the rows between its first one and the
    /// cursor, `None` when they are not all found there.
    fn opened_near(&self, request: &HistoryRequest) -> Result<Option<Map<String, Value>>> {
        let Self {
            conn, thread_id, ..
        } = *self;
        let cursor = &request.cursor;
        let Some(anchor) = request.through_entry_id.as_deref() else {
            return Ok(None);
        };
        let first = Cursor {
            source_item_id: anchor.to_owned(),
            ..cursor.clone()
        };
        let (Some(mut lower), Some(mut upper)) = (
            window::cursor_ordinal(conn, thread_id, &first)?,
            window::cursor_ordinal(conn, thread_id, cursor)?,
        ) else {
            return Ok(None);
        };
        // Which replies stayed is known from the whole run alone.
        if cursor.deferred_turn
            && let Some((first, last)) = folding::whole_run_of(conn, anchor)?
        {
            lower = lower.min(first);
            upper = upper.max(last);
        }
        let window = window::read(conn, thread_id, Some(lower), upper)?;
        if !window.holds(cursor) || !window.holds(&first) {
            return Ok(None);
        }
        let facts = Facts::read(conn, thread_id, lower..=upper)?;
        let selection = Selection {
            history: &window.rows,
            ..*self
        };
        selection.opened(&facts, cursor, Some(anchor)).map(Some)
    }

    /// The page before `cursor` of the fold whose first row is `anchor`.
    fn opened(
        &self,
        facts: &FactsOf,
        cursor: &Cursor,
        anchor: Option<&str>,
    ) -> Result<Map<String, Value>> {
        let Self {
            conn,
            thread_id,
            sequence,
            ..
        } = *self;
        let policy = &policy::OLDER_PAGE;
        let behind = folding::opened(conn, self.history, facts, cursor, anchor)?;
        let place: HashMap<&str, u64> = behind
            .iter()
            .map(|row| (row.source_item_id.as_str(), row.position))
            .collect();
        let page = paging::select_older(&behind, behind.len(), sequence, policy, |_| 0, None);
        let mut candidates = page.items;
        for row in &mut candidates {
            if let Some(position) = place.get(row.source_item_id.as_str()) {
                row.position = *position;
            }
        }
        self.load(&mut candidates, None)?;
        let messages = if cursor.deferred_turn {
            let replies = candidates.iter().filter_map(|row| reply_id(row, thread_id));
            folding::message_sizes(conn, thread_id, &replies.collect::<Vec<_>>())?
        } else {
            HashMap::new()
        };
        let (items, costs) = materialize(conn, thread_id, &candidates, policy, messages)?;
        let bounded = paging::select_older(
            &items,
            items.len(),
            sequence,
            policy,
            |row| costs.get(&row.position).copied().unwrap_or(0),
            None,
        );
        let next = if bounded.has_more_history {
            bounded.next_cursor
        } else {
            page.next_cursor
        };
        let mut rows = bounded.items;
        renumber(&mut rows);
        self.fields(Rows {
            rows,
            next: next.map(|next| Cursor {
                deferred_turn: cursor.deferred_turn,
                deferred_subagents: Some(cursor.deferred_subagents != Some(false)),
                ..next
            }),
            has_more: bounded.has_more_history || page.has_more_history,
            has_earlier_user_message: false,
            detached: false,
            opened_turn: cursor.deferred_turn,
        })
    }

    /// A page as it goes out, with the records of the subagents in it.
    fn fields(&self, page: Rows) -> Result<Map<String, Value>> {
        let Self {
            conn,
            thread_id,
            options,
            ..
        } = *self;
        let Rows { mut rows, .. } = page;
        let ids = subagent_ids(&rows, thread_id);
        let mut subagents: Vec<Subagent> = if ids.is_empty() {
            Vec::new()
        } else {
            rows::named_all(
                conn,
                "SELECT payload_json FROM orchestration_v2_projection_subagents
             WHERE thread_id = :thread
               AND subagent_id IN (SELECT value FROM json_each(:ids))
             ORDER BY COALESCE(started_at, ''), subagent_id ASC",
                &[
                    (":thread", Sql::Text(thread_id.as_str().to_owned())),
                    (":ids", Sql::Text(id_list(ids.iter().copied()))),
                ],
            )?
        };
        let messages: Vec<Message> = if page.opened_turn {
            let ids: Vec<&str> = rows
                .iter()
                .filter_map(|row| reply_id(row, thread_id))
                .collect();
            rows::named_all(
                conn,
                "SELECT payload_json FROM orchestration_v2_projection_messages
             WHERE thread_id = :thread
               AND message_id IN (SELECT value FROM json_each(:ids))
             ORDER BY created_at ASC, message_id ASC",
                &[
                    (":thread", Sql::Text(thread_id.as_str().to_owned())),
                    (":ids", Sql::Text(id_list(ids))),
                ],
            )?
        } else {
            Vec::new()
        };

        if options.compact_item_bodies {
            for row in &mut rows {
                if let Some(compacted) = wire::compact_item(&row.item) {
                    row.item = Arc::new(compacted);
                }
            }
            for subagent in &mut subagents {
                if let Some(compacted) = wire::compact_subagent(subagent) {
                    *subagent = compacted;
                }
            }
        }
        if options.dedupe_bodies && !(subagents.is_empty() && messages.is_empty()) {
            let records = PageRecords {
                messages: &messages,
                subagents: &subagents,
            };
            for row in &mut rows {
                if let Some(deduped) = dedupe::turn_item(&row.item, &records) {
                    row.item = Arc::new(deduped);
                }
            }
        }

        let mut fields = Map::new();
        fields.insert("snapshotSequence".into(), self.sequence.into());
        fields.insert("items".into(), serde_json::to_value(&rows)?);
        fields.insert(
            "nextCursor".into(),
            page.next.map(|cursor| cursor.encode()).into(),
        );
        fields.insert("hasMoreHistory".into(), page.has_more.into());
        if !subagents.is_empty() {
            fields.insert("subagents".into(), serde_json::to_value(&subagents)?);
        }
        if !messages.is_empty() {
            fields.insert("messages".into(), serde_json::to_value(&messages)?);
        }
        if page.opened_turn {
            fields.insert("deferredTurn".into(), true.into());
        }
        if page.detached {
            fields.insert("detached".into(), true.into());
        } else if page.has_earlier_user_message {
            fields.insert("hasEarlierUserMessage".into(), true.into());
        }
        if options.compact_ids {
            intern_top_ids(&mut fields);
        }
        Ok(fields)
    }
}
