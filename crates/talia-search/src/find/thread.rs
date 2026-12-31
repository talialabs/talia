//! Find in one thread (`ThreadFind.ts`): which entries hold the query, how
//! often each, and which occurrence is the active one.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use regress::Regex;
use serde::Serialize;
use talia_contracts::{
    OrchestrationV2SearchThreadInput as Input, OrchestrationV2SearchThreadInputStart as Start,
    OrchestrationV2TurnItemStatus as Status, TrimmedNonEmptyString,
};
use talia_kernel::ProviderSnapshot;
use talia_model::{RunId, ThreadId, TurnItem};
use talia_prims::stack::THREAD_STACK;
use talia_store::Json;
use talia_store::rusqlite::{Connection, OptionalExtension, Params};
use talia_timeline::{Item, VisibleItem, item};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use super::cards;
use super::links::regex;
use super::occurrences::Occurrences;
use super::segments::{self, Context, Skill};
use crate::{SearchError, js};

/// What is kept of a rendered thread for the next keystroke, as upstream
/// bounds it.
const KEPT_DOCUMENTS: usize = 8192;
const KEPT_BYTES: usize = 2 * 1024 * 1024;
/// How many searches' counts are kept, as upstream does.
const KEPT_SCANS: usize = 8;
/// After so long without a search nothing is kept, as upstream does.
const KEPT_FOR: Duration = Duration::from_secs(60);
/// How many entries are worth another thread, and the most threads that help
/// the searches of a server, all of them together.
const ENTRIES_A_THREAD: usize = 128;
const HELPERS: usize = 3;
/// How many entries a result lists around the active one.
const NAVIGATION: usize = 17;
const SKILLS: usize = 1000;
const SKILL_LENGTH: usize = 200;

static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"[\p{L}\p{N}]", "u"));

/// The occurrence shown.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Match {
    entry_id: String,
    run_id: Option<RunId>,
    occurrence: u64,
}

/// One entry with occurrences.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listed {
    entry_id: String,
    run_id: Option<RunId>,
    count: u64,
    start_index: u64,
}

/// `OrchestrationV2SearchThreadResult`, its members in the order upstream
/// writes them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Answer {
    #[serde(skip_serializing_if = "Option::is_none")]
    complete: Option<bool>,
    snapshot_sequence: u64,
    total_matches: u64,
    active_index: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    navigation: Option<Vec<Listed>>,
    r#match: Option<Match>,
}

/// One row of the timeline that find reads.
struct Row {
    entry_id: String,
    run_id: Option<RunId>,
    body: Body,
}

enum Body {
    Item(Item),
    /// An empty reply whose run shows a page or an app instead.
    Hidden,
    /// An answered question card.
    Card(Vec<String>),
}

/// Which row of the chat a document is.
#[derive(Clone)]
struct Entry {
    entry_id: String,
    run_id: Option<RunId>,
}

/// The text of a row as the chat shows it.
struct Document {
    entry: Entry,
    segments: Vec<Vec<u16>>,
}

/// A whole thread rendered, good until one of its sources changes.
pub(crate) struct Rendered {
    key: String,
    sequence: u64,
    sources: Vec<String>,
    documents: Vec<Arc<Document>>,
}

/// How often each entry of a thread holds a query, good until one of the
/// thread's sources changes. Not the text, so any thread's can be kept.
pub(crate) struct Scan {
    key: String,
    /// What the entries depend on: the key without the query.
    thread: String,
    sequence: u64,
    sources: Vec<String>,
    entries: Arc<Vec<Entry>>,
    counts: Vec<u64>,
}

#[derive(Default)]
struct Last {
    /// The last thread rendered.
    rendered: Option<Arc<Rendered>>,
    /// The last searches, the newest at the end.
    scans: VecDeque<Arc<Scan>>,
    /// Drops all of this when no search comes.
    end: Option<JoinHandle<()>>,
}

/// What the searches of a server share: what the last ones leave for the next
/// one, and the threads that help them.
#[derive(Clone)]
pub(crate) struct Kept {
    last: Arc<Mutex<Last>>,
    helpers: Arc<Semaphore>,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            last: Arc::default(),
            helpers: Arc::new(Semaphore::new(HELPERS)),
        }
    }
}

impl Kept {
    fn last(&self) -> MutexGuard<'_, Last> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts the time without a search from now.
    fn searched(&self) {
        let kept = self.clone();
        let end = tokio::spawn(async move {
            tokio::time::sleep(KEPT_FOR).await;
            *kept.last() = Last::default();
        });
        if let Some(earlier) = self.last().end.replace(end) {
            earlier.abort();
        }
    }

    fn scan(&self, key: &str) -> Option<Arc<Scan>> {
        self.last().scans.iter().find(|s| s.key == key).cloned()
    }

    /// Keeps `scan` as the newest one, and the text it was counted in.
    fn put(&self, mut scan: Scan, rendered: Option<Arc<Rendered>>) {
        let mut last = self.last();
        last.rendered = rendered;
        last.scans.retain(|kept| kept.key != scan.key);
        // The searches of one thread share its entries.
        let same = last
            .scans
            .iter()
            .find(|kept| kept.thread == scan.thread && kept.sequence == scan.sequence);
        if let Some(same) = same {
            scan.entries = same.entries.clone();
        }
        last.scans.push_back(Arc::new(scan));
        if last.scans.len() > KEPT_SCANS {
            last.scans.pop_front();
        }
    }

    /// Makes `scan` the newest one again.
    fn used(&self, scan: &Arc<Scan>) {
        let mut last = self.last();
        if let Some(at) = last.scans.iter().position(|kept| Arc::ptr_eq(kept, scan)) {
            last.scans.remove(at);
            last.scans.push_back(scan.clone());
        }
    }
}

enum Rows {
    Read(Vec<Row>),
    Kept(Arc<Rendered>),
}

/// What one search has to go on with.
pub(crate) enum Loaded {
    Text(Text),
    /// This very query was counted before.
    Counted(Arc<Scan>),
}

/// What one search read of the database.
pub(crate) struct Text {
    sequence: u64,
    cwd: Option<String>,
    skills: Vec<Skill>,
    key: String,
    scan_key: String,
    sources: Vec<String>,
    rows: Rows,
}

fn given_skills(input: &Input) -> Option<Vec<Skill>> {
    let skills = input.skills.as_ref()?;
    Some(
        skills
            .iter()
            .map(|skill| Skill {
                name: skill.name.clone(),
                display_name: skill.display_name.clone().flatten(),
            })
            .collect(),
    )
}

fn head(text: &str) -> String {
    let units = js::units(text);
    js::string(&units[..units.len().min(SKILL_LENGTH)])
}

/// The skills of the provider the thread talks to, for a client that sent none
/// (`resolveSearchThreadInput`).
fn provider_skills(conn: &Connection, input: &Input, providers: &[ProviderSnapshot]) -> Vec<Skill> {
    let Ok(records) = talia_timeline::thread_records(conn, &input.thread_id, &[]) else {
        return Vec::new();
    };
    let thread = records.thread;
    let cwd = thread
        .worktree_path
        .as_ref()
        .map(ToString::to_string)
        .or_else(|| {
            conn.query_row(
                "SELECT workspace_root FROM projection_projects WHERE project_id = ?1",
                [thread.project_id.as_str()],
                |row| row.get::<_, String>(0),
            )
            .ok()
        });
    let target = input
        .provider_instance_id
        .as_ref()
        .unwrap_or(&thread.provider_instance_id);
    let Some(provider) = providers.iter().find(|p| p.instance_id == *target) else {
        return Vec::new();
    };
    let of_folder = cwd.as_deref().and_then(|cwd| {
        let snapshots = provider.workspace_snapshots.as_ref()?;
        let snapshot = snapshots.iter().find(|s| s.cwd.as_str() == cwd)?;
        Some(&snapshot.skills)
    });
    of_folder
        .unwrap_or(&provider.skills)
        .iter()
        .take(SKILLS)
        .map(|skill| Skill {
            name: head(skill.name.as_str()),
            display_name: skill
                .display_name
                .as_ref()
                .and_then(Option::as_ref)
                .map(|shown| head(shown.as_str())),
        })
        .collect()
}

/// The last sequence of the thread and every thread it shows rows of.
fn revision(conn: &Connection, sources: &[String]) -> Result<u64, SearchError> {
    let sources = talia_json::to_string(sources)?;
    let sequence: i64 = conn
        .prepare_cached(
            "WITH RECURSIVE source_threads(thread_id) AS (
               SELECT value FROM json_each(?1)
               UNION
               SELECT json_extract(t.payload_json, '$.forkedFrom.threadId')
               FROM orchestration_v2_projection_threads t
               JOIN source_threads s ON s.thread_id = t.thread_id
               WHERE json_extract(t.payload_json, '$.forkedFrom.type') = 'run'
             )
             SELECT COALESCE(MAX(sequence), 0) FROM orchestration_events
             INDEXED BY idx_orchestration_events_agent_stream_sequence
             WHERE application_event_version = 2 AND aggregate_kind = 'thread'
               AND stream_id IN (SELECT thread_id FROM source_threads)",
        )?
        .query_row([sources], |row| row.get(0))?;
    Ok(u64::try_from(sequence).unwrap_or_default())
}

fn is_blank(text: &str) -> bool {
    talia_prims::js::trim(text).is_empty()
}

/// The items a statement gives the `payload_json` of, by their ids.
fn items_by_id(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<HashMap<String, Item>, SearchError> {
    let mut statement = conn.prepare_cached(sql)?;
    let items = statement.query_map(params, |row| {
        let Json(item) = row.get::<_, Json<TurnItem>>(0)?;
        Ok((item::id(&item).as_str().to_owned(), Item::new(item)))
    })?;
    Ok(items.collect::<Result<_, _>>()?)
}

/// Puts what find reads in the place of the stand-ins that
/// [`talia_timeline::read::history_projection`] gives. What commands printed,
/// what was thought and what was edited is most of a long thread and none of
/// it is searched, so it stays unread. A tool's output is read only in a run
/// whose empty reply it may hide.
fn read_in_full(
    conn: &Connection,
    visible: &mut [VisibleItem],
    sources: &str,
) -> Result<(), SearchError> {
    fn put(visible: &mut [VisibleItem], full: &HashMap<String, Item>) {
        for row in visible {
            if let Some(item) = full.get(item::id(&row.item).as_str()) {
                row.item = item.clone();
            }
        }
    }
    let shown = items_by_id(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
           INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
         WHERE thread_id IN (SELECT value FROM json_each(?1))
           AND type IN ('user_message', 'assistant_message', 'proposed_plan',
             'user_input_request', 'compaction')",
        [sources],
    )?;
    put(visible, &shown);
    let empty_replies: HashSet<&str> = visible
        .iter()
        .filter_map(|row| match &*row.item {
            TurnItem::AssistantMessage(message) if is_blank(&message.text) => {
                message.run_id.as_ref().map(RunId::as_str)
            }
            _ => None,
        })
        .collect();
    if empty_replies.is_empty() {
        return Ok(());
    }
    let runs = talia_json::to_string(&empty_replies.into_iter().collect::<Vec<_>>())?;
    let tools = items_by_id(
        conn,
        "SELECT payload_json FROM orchestration_v2_projection_turn_items
           INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
         WHERE thread_id IN (SELECT value FROM json_each(?1)) AND type = 'dynamic_tool'
           AND run_id IN (SELECT value FROM json_each(?2))",
        [sources, &runs],
    )?;
    put(visible, &tools);
    Ok(())
}

/// The visible rows find searches: messages, plans and answered question
/// cards.
fn rows(visible: &[VisibleItem], none_selected: Option<&str>) -> Vec<Row> {
    let mut empty_replies: HashSet<&RunId> = HashSet::new();
    let mut compacted: HashSet<&RunId> = HashSet::new();
    for row in visible {
        match &*row.item {
            TurnItem::AssistantMessage(message) if is_blank(&message.text) => {
                empty_replies.extend(message.run_id.as_ref());
            }
            TurnItem::Compaction(item) => compacted.extend(item.run_id.as_ref()),
            _ => {}
        }
    }
    // An answered card shows the answer, so the message that carried it must
    // not match again.
    let mut answered: HashMap<String, Option<&RunId>> = HashMap::new();
    let mut cards: HashMap<usize, Vec<String>> = HashMap::new();
    let mut embedded: HashSet<&RunId> = HashSet::new();
    for (position, row) in visible.iter().enumerate() {
        match &*row.item {
            TurnItem::UserInputRequest(item) => {
                let Some(Some(answer)) = &item.question_answer else {
                    continue;
                };
                let key = format!("async-answer:{}", answer.request_id.as_str());
                answered.insert(key, item.run_id.as_ref());
                let replaced = item
                    .run_id
                    .as_ref()
                    .is_some_and(|run| compacted.contains(run));
                if !(replaced && cards::resumes_by_compacting(answer)) {
                    let segments = cards::segments(answer, &item.questions, none_selected);
                    cards.insert(position, segments);
                }
            }
            TurnItem::DynamicTool(item) => {
                let Some(run) = item.run_id.as_ref().filter(|r| empty_replies.contains(r)) else {
                    continue;
                };
                let output = item.output.clone().flatten().unwrap_or_default();
                let tool = item.tool_name.as_ref().map(TrimmedNonEmptyString::as_str);
                if cards::embeds_result(tool, &output, item.status == Status::Completed) {
                    embedded.insert(run);
                }
            }
            _ => {}
        }
    }
    visible
        .iter()
        .enumerate()
        .filter_map(|(position, row)| {
            let item = || Body::Item(row.item.clone());
            let (entry_id, run_id, body) = match &*row.item {
                TurnItem::UserMessage(message) => {
                    let id = message.message_id.as_str();
                    // What a retry sent again is shown once, where it was first said.
                    let retried = matches!(message.retry_of_run_id, Some(Some(_)));
                    if retried || answered.get(id) == Some(&message.run_id.as_ref()) {
                        return None;
                    }
                    (id, &message.run_id, item())
                }
                TurnItem::AssistantMessage(message) => {
                    let hidden = is_blank(&message.text)
                        && message
                            .run_id
                            .as_ref()
                            .is_some_and(|r| embedded.contains(r));
                    let body = if hidden { Body::Hidden } else { item() };
                    (message.message_id.as_str(), &message.run_id, body)
                }
                TurnItem::ProposedPlan(plan) => (plan.id.as_str(), &plan.run_id, item()),
                TurnItem::UserInputRequest(request) => {
                    let body = Body::Card(cards.remove(&position)?);
                    (request.id.as_str(), &request.run_id, body)
                }
                _ => return None,
            };
            Some(Row {
                entry_id: entry_id.to_owned(),
                run_id: run_id.clone(),
                body,
            })
        })
        .collect()
}

/// Reads what a search needs, all of one state of the database.
pub(crate) fn load(
    conn: &Connection,
    input: &Input,
    providers: &[ProviderSnapshot],
    kept: &Kept,
) -> Result<Loaded, SearchError> {
    let thread_id: &ThreadId = &input.thread_id;
    let skills = given_skills(input).unwrap_or_else(|| provider_skills(conn, input, providers));
    let cwd: Option<Option<String>> = conn
        .query_row(
            "SELECT COALESCE(json_extract(t.payload_json, '$.worktreePath'), p.workspace_root)
             FROM orchestration_v2_projection_threads t
             JOIN projection_projects p ON p.project_id = t.project_id
             WHERE t.thread_id = ?1 AND t.deleted_at IS NULL AND p.deleted_at IS NULL",
            [thread_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(cwd) = cwd else {
        return Err(SearchError::NoThread);
    };
    let listed: Vec<(&str, Option<&str>)> = skills
        .iter()
        .map(|skill| (skill.name.as_str(), skill.display_name.as_deref()))
        .collect();
    let key =
        talia_json::to_string(&(thread_id.as_str(), &cwd, listed, &input.none_selected_label))?;
    let scan_key = talia_json::to_string(&(&key, input.query.as_str(), &input.theme))?;
    // Counts do not say where a search snippet's hit is: that takes the text.
    let near = input.start.as_ref().is_some_and(|s| s.near.is_some());
    if let Some(scan) = kept.scan(&scan_key).filter(|_| !near)
        && revision(conn, &scan.sources)? == scan.sequence
    {
        kept.used(&scan);
        return Ok(Loaded::Counted(scan));
    }
    let previous = kept.last().rendered.clone();
    if let Some(previous) = previous.filter(|rendered| rendered.key == key)
        && revision(conn, &previous.sources)? == previous.sequence
    {
        return Ok(Loaded::Text(Text {
            sequence: previous.sequence,
            cwd,
            skills,
            key,
            scan_key,
            sources: previous.sources.clone(),
            rows: Rows::Kept(previous),
        }));
    }
    let mut visible = talia_timeline::read::history_projection(conn, thread_id)?.visible_turn_items;
    let mut sources = vec![thread_id.as_str().to_owned()];
    for row in &visible {
        let source = row.source_thread_id.as_str();
        if !sources.iter().any(|known| known == source) {
            sources.push(source.to_owned());
        }
    }
    read_in_full(conn, &mut visible, &talia_json::to_string(&sources)?)?;
    let label = input.none_selected_label.as_deref();
    Ok(Loaded::Text(Text {
        sequence: revision(conn, &sources)?,
        cwd,
        skills,
        key,
        scan_key,
        sources,
        rows: Rows::Read(rows(&visible, label)),
    }))
}

fn render(row: &Row, context: Context<'_>) -> Document {
    let segments = match &row.body {
        Body::Card(segments) => segments.clone(),
        Body::Hidden => Vec::new(),
        Body::Item(item) => match &**item {
            TurnItem::UserMessage(m) => segments::message(true, &m.text, false, context),
            TurnItem::AssistantMessage(m) => {
                segments::message(false, &m.text, m.streaming, context)
            }
            TurnItem::ProposedPlan(plan) => segments::plan(&plan.markdown, context),
            _ => Vec::new(),
        },
    };
    Document {
        entry: Entry {
            entry_id: row.entry_id.clone(),
            run_id: row.run_id.clone(),
        },
        segments: segments.iter().map(|text| js::units(text)).collect(),
    }
}

fn is_word(unit: u16) -> bool {
    WORD.find_from_utf16(&[unit], 0).next().is_some()
}

/// How many letters and digits `a` and `b` share walking from `a_at` and
/// `b_at`, skipping the rest.
fn shared_run(a: &[u16], a_at: isize, b: &[u16], b_at: isize, step: isize) -> usize {
    let word = |text: &[u16], mut at: isize| loop {
        let unit = *usize::try_from(at).ok().and_then(|at| text.get(at))?;
        if is_word(unit) {
            return Some((at, unit));
        }
        at += step;
    };
    let (mut a_at, mut b_at, mut shared) = (a_at, b_at, 0);
    loop {
        let Some((at, unit)) = word(a, a_at) else {
            return shared;
        };
        // Past the end of `b` nothing is equal.
        match word(b, b_at) {
            Some((other, found)) if found == unit => {
                shared += 1;
                a_at = at + step;
                b_at = other + step;
            }
            _ => return shared,
        }
    }
}

/// Where find starts in the start's entry: the occurrence whose surroundings
/// share the most with those of the search snippet the user came from.
fn start_occurrence(
    document: &Document,
    occurrences: &Occurrences,
    query: &str,
    start: &Start,
) -> u64 {
    let Some(near) = &start.near else {
        return start.occurrence;
    };
    let (before, after) = (js::units(&near.before), js::units(&near.after));
    let whole = document.segments.join(&u16::from(b'\n'));
    let symbols_only = WORD.find(query).is_none();
    let mut previous_end = 0;
    let (mut best, mut most) = (0, 0);
    let mut current = 0_u64;
    let mut base = 0;
    for text in &document.segments {
        for (offset, length) in occurrences.find(text) {
            let at = base + offset;
            let end = at + length;
            let this = current;
            current += 1;
            if symbols_only {
                let between = whole.get(previous_end..at).unwrap_or_default();
                let same = this > 0 && WORD.find_from_utf16(between, 0).next().is_none();
                previous_end = end;
                if same {
                    continue;
                }
            }
            let shared = shared_run(
                &before,
                before.len() as isize - 1,
                &whole,
                at as isize - 1,
                -1,
            ) + shared_run(&after, 0, &whole, end as isize, 1);
            if shared > most {
                (best, most) = (this, shared);
            }
        }
        base += text.len() + 1;
    }
    best
}

/// `selectMatch` and `resultForSelection`, of the entries and how often each
/// holds the query.
fn answer(
    entries: &[Entry],
    counts: &[u64],
    input: &Input,
    start: Option<(&str, u64)>,
    sequence: u64,
) -> Answer {
    let total: u64 = counts.iter().sum();
    let mut requested = input.index.unwrap_or(0);
    if input.index.is_none()
        && let Some((entry, occurrence)) = start
        && let Some(at) = entries.iter().position(|e| e.entry_id == entry)
    {
        let before: u64 = counts[..at].iter().sum();
        requested = before + occurrence.min(counts[at]);
        if requested >= total {
            requested = 0;
        }
    }
    let active = match input.index {
        None if total > 0 => {
            let offset = i128::from(input.offset.unwrap_or(0));
            u64::try_from((i128::from(requested) + offset).rem_euclid(i128::from(total)))
                .unwrap_or_default()
        }
        _ => requested.min(total.saturating_sub(1)),
    };
    let mut occurrence = active;
    let selected = entries.iter().zip(counts).find(|&(_, &count)| {
        if occurrence < count {
            return true;
        }
        occurrence -= count;
        false
    });
    let selected = selected.map(|(entry, _)| entry);

    let mut found: Vec<(&Entry, u64, u64)> = Vec::new();
    let mut start_index = 0;
    for (entry, &count) in entries.iter().zip(counts).filter(|&(_, &count)| count > 0) {
        found.push((entry, count, start_index));
        start_index += count;
    }
    let shown: Vec<&(&Entry, u64, u64)> = if found.len() <= NAVIGATION {
        found.iter().collect()
    } else {
        let at = selected
            .and_then(|selected| found.iter().position(|e| e.0.entry_id == selected.entry_id))
            .map_or(-1, |at| at as isize);
        let length = found.len() as isize;
        (0..NAVIGATION as isize)
            .map(|i| &found[(at + i - NAVIGATION as isize / 2).rem_euclid(length) as usize])
            .collect()
    };
    let navigation = shown
        .into_iter()
        .map(|(entry, count, start_index)| Listed {
            entry_id: entry.entry_id.clone(),
            run_id: entry.run_id.clone(),
            count: *count,
            start_index: *start_index,
        })
        .collect();
    Answer {
        complete: None,
        snapshot_sequence: sequence,
        total_matches: total,
        active_index: active,
        navigation: Some(navigation),
        r#match: selected.map(|selected| Match {
            entry_id: selected.entry_id.clone(),
            run_id: selected.run_id.clone(),
            occurrence,
        }),
    }
}

/// How many threads besides its own a search of so many entries has use for.
fn helpers(entries: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let threads = (entries / ENTRIES_A_THREAD).min(cores).min(HELPERS + 1);
    threads.saturating_sub(1)
}

/// Searches what was read. The first match may be sent before the rest of the
/// thread is counted; the last thing sent is the whole answer. Stops between
/// rows once `gone`. Runs on a thread of the runtime's blocking pool.
pub(crate) fn scan(
    loaded: Loaded,
    input: &Input,
    kept: &Kept,
    gone: impl Fn() -> bool + Sync,
    mut send: impl FnMut(Answer),
) -> Result<(), SearchError> {
    let start = input.start.as_ref();
    let loaded = match loaded {
        Loaded::Text(text) => text,
        Loaded::Counted(scan) => {
            let from = start.map(|start| (start.entry_id.as_str(), start.occurrence));
            let (entries, counts) = (&scan.entries, &scan.counts);
            kept.searched();
            send(answer(entries, counts, input, from, scan.sequence));
            return Ok(());
        }
    };
    let query = input.query.as_str();
    let occurrences = Occurrences::new(query);
    let context = Context {
        cwd: loaded.cwd.as_deref(),
        skills: &loaded.skills,
    };
    let length = match &loaded.rows {
        Rows::Read(rows) => rows.len(),
        Rows::Kept(rendered) => rendered.documents.len(),
    };
    let entry_of = |at: usize| match &loaded.rows {
        Rows::Read(rows) => rows[at].entry_id.as_str(),
        Rows::Kept(rendered) => rendered.documents[at].entry.entry_id.as_str(),
    };
    let counted: Vec<OnceLock<(Arc<Document>, u64)>> =
        (0..length).map(|_| OnceLock::new()).collect();
    let count = |at: usize| {
        counted[at].get_or_init(|| {
            let document = match &loaded.rows {
                Rows::Read(rows) => Arc::new(render(&rows[at], context)),
                Rows::Kept(rendered) => rendered.documents[at].clone(),
            };
            let count = occurrences.count(&document.segments) as u64;
            (document, count)
        })
    };
    let at_start = |at: usize| start.filter(|s| s.entry_id.as_str() == entry_of(at));
    // Where the search starts, and from there once around.
    let anchor = (0..length).find(|&at| at_start(at).is_some()).unwrap_or(0);
    let next = AtomicUsize::new(0);
    // Counts one more entry. False when none is left, or nobody waits.
    let count_next = || {
        if gone() {
            return false;
        }
        let step = next.fetch_add(1, Ordering::Relaxed);
        if step < length {
            count((anchor + step) % length);
        }
        step < length
    };
    let first_match = |step: usize| {
        let at = (anchor + step) % length;
        let (document, found) = count(at);
        let occurrence = match at_start(at) {
            Some(start) if step == 0 => {
                start_occurrence(document, &occurrences, query, start).min(*found)
            }
            _ => 0,
        };
        (occurrence < *found).then(|| Answer {
            complete: Some(false),
            snapshot_sequence: loaded.sequence,
            total_matches: 1,
            active_index: 0,
            navigation: None,
            r#match: Some(Match {
                entry_id: document.entry.entry_id.clone(),
                run_id: document.entry.run_id.clone(),
                occurrence,
            }),
        })
    };
    // A long thread is counted on several threads. This one also looks for the
    // first match, in what is counted: waiting for an entry that another thread
    // is at would cost a core.
    let count_next = &count_next;
    std::thread::scope(|scope| {
        for _ in 0..helpers(length) {
            // The other searches have them all: this one goes on alone.
            let Ok(turn) = kept.helpers.try_acquire() else {
                break;
            };
            // Rendering goes as deep as a message is nested.
            let helper = std::thread::Builder::new()
                .name("talia-find".to_owned())
                .stack_size(THREAD_STACK)
                .spawn_scoped(scope, move || {
                    let _turn = turn;
                    while count_next() {}
                });
            if let Err(error) = helper {
                tracing::warn!(%error, "no thread to help a search");
                break;
            }
        }
        let wanted = input.index.is_none() && input.offset.unwrap_or(0) == 0 && length > 0;
        let mut looked = if wanted { 0 } else { length + 1 };
        loop {
            let more = count_next();
            while looked <= length {
                if more && counted[(anchor + looked) % length].get().is_none() {
                    break;
                }
                if gone() {
                    return;
                }
                looked += 1;
                if let Some(first) = first_match(looked - 1) {
                    send(first);
                    looked = length + 1;
                }
            }
            if !more {
                break;
            }
        }
    });
    // An entry without a count: the search was given up.
    let counted: Vec<(Arc<Document>, u64)> = counted
        .into_iter()
        .map(OnceLock::into_inner)
        .collect::<Option<_>>()
        .ok_or(SearchError::Cancelled)?;
    let (documents, counts): (Vec<Arc<Document>>, Vec<u64>) = counted.into_iter().unzip();

    // A start from a search snippet is found in the rendered text.
    let from = start.map(|start| {
        let entry_id = start.entry_id.as_str();
        let found = start
            .near
            .as_ref()
            .and_then(|_| documents.iter().find(|d| d.entry.entry_id == entry_id))
            .map(|document| start_occurrence(document, &occurrences, query, start));
        (entry_id, found.unwrap_or(start.occurrence))
    });
    let entries: Vec<Entry> = documents.iter().map(|d| d.entry.clone()).collect();
    let answer = answer(&entries, &counts, input, from, loaded.sequence);

    let size: usize = documents
        .iter()
        .flat_map(|document| &document.segments)
        .map(|segment| segment.len() * size_of::<u16>())
        .sum();
    let rendered = (documents.len() <= KEPT_DOCUMENTS && size <= KEPT_BYTES).then(|| {
        Arc::new(Rendered {
            key: loaded.key.clone(),
            sequence: loaded.sequence,
            sources: loaded.sources.clone(),
            documents,
        })
    });
    kept.put(
        Scan {
            key: loaded.scan_key,
            thread: loaded.key,
            sequence: loaded.sequence,
            sources: loaded.sources,
            entries: Arc::new(entries),
            counts,
        },
        rendered,
    );
    kept.searched();
    send(answer);
    Ok(())
}
