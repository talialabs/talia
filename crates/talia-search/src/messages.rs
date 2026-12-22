//! Message text matches, one per thread (`ThreadSearch.ts`, `searchMessages`).

use std::collections::HashMap;

use talia_store::plain_search_text;
use talia_store::rusqlite::{Connection, params_from_iter};

use crate::palette::fold::fold_search_query;
use crate::palette::message::MessageMatcher;
use crate::palette::thread::{MessageRank, Subject, rank_messages};
use crate::query::{Indexes, MessageSearch, message_search};
use crate::read::{Cancelled, Reader, required, text};
use crate::snippet::{snippet, without_webhook_token};
use crate::{SearchError, js, subjects};

/// What to search messages for.
pub(crate) struct Request {
    pub(crate) query: String,
    pub(crate) limit: usize,
    /// Applies before ranking, so other projects' stronger hits cannot use up
    /// the limit.
    pub(crate) project_ids: Option<Vec<String>>,
    /// Threads the caller already lists, which must not use up the limit.
    pub(crate) excluded_thread_ids: Vec<String>,
    /// Off for an agent's search, which has no use for the user's picks.
    pub(crate) picks: bool,
}

/// The best matching message of a thread.
#[derive(Clone, Debug)]
pub(crate) struct MessageHit {
    pub(crate) thread_id: String,
    pub(crate) project_id: String,
    pub(crate) message_id: String,
    pub(crate) from_user: bool,
    pub(crate) snippet: String,
    pub(crate) created_at: Option<String>,
    pub(crate) quality: f64,
    pub(crate) hits: usize,
}

struct Candidate {
    message_id: String,
    thread_id: String,
    project_id: String,
    from_user: bool,
    text: String,
    has_search_text: bool,
    created_at: Option<String>,
}

struct Best {
    row: Candidate,
    text: Vec<u16>,
    quality: f64,
    offset: usize,
    /// Matching messages of the thread at its best quality.
    hits: usize,
}

fn indexes(conn: &Connection) -> Result<Indexes, SearchError> {
    let mut found = Indexes {
        trigram: false,
        cjk: false,
    };
    let mut statement = conn.prepare_cached(
        "SELECT name FROM sqlite_master
         WHERE name IN ('orchestration_v2_message_search', 'orchestration_v2_message_cjk_search')",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        match required(row, 0)?.as_str() {
            "orchestration_v2_message_search" => found.trigram = true,
            _ => found.cjk = true,
        }
    }
    Ok(found)
}

fn candidates(
    conn: &Connection,
    search: &MessageSearch,
    project_ids: Option<&str>,
    excluded: &str,
    cancelled: &Cancelled,
) -> Result<Vec<Candidate>, SearchError> {
    let statement = search.statement(project_ids, excluded);
    let mut prepared = conn.prepare_cached(&statement.sql)?;
    let mut rows = prepared.query(params_from_iter(&statement.params))?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        cancelled.check()?;
        let source = required(row, 3)?;
        found.push(Candidate {
            message_id: required(row, 0)?,
            thread_id: required(row, 1)?,
            project_id: required(row, 2)?,
            from_user: match source.as_str() {
                "user" => true,
                "assistant" => false,
                other => return Err(SearchError::Decode(format!("message role {other}"))),
            },
            text: required(row, 4)?,
            has_search_text: row.get::<_, i64>(5)? == 1,
            created_at: text(row, 6)?,
        });
    }
    Ok(found)
}

/// The best word match per thread, then what the user wrote, since that is
/// what they remember asking, then the newest.
fn best_per_thread(
    query: &str,
    rows: Vec<Candidate>,
    cancelled: &Cancelled,
) -> Result<Vec<Best>, SearchError> {
    let matcher = MessageMatcher::new(query);
    let mut best: Vec<Best> = Vec::new();
    let mut by_thread: HashMap<String, usize> = HashMap::new();
    for row in rows {
        cancelled.check()?;
        // A thread shows a link as its text, so messages are matched as they
        // read. Webhook URL tokens are withheld before matching.
        let readable = match row.has_search_text {
            true => row.text.as_str().into(),
            false => std::borrow::Cow::Owned(plain_search_text(&row.text)),
        };
        let shown = js::units(&without_webhook_token(&readable));
        let Some(found) = matcher.grade(&shown) else {
            continue;
        };
        let hit = |row: Candidate, hits| Best {
            row,
            text: shown.clone(),
            quality: found.quality,
            offset: found.offset,
            hits,
        };
        let Some(&at) = by_thread.get(&row.thread_id) else {
            by_thread.insert(row.thread_id.clone(), best.len());
            best.push(hit(row, 1));
            continue;
        };
        let current = &best[at];
        if found.quality > current.quality {
            best[at] = hit(row, 1);
        } else if found.quality == current.quality {
            let hits = current.hits + 1;
            let newer = current.row.created_at.as_deref().unwrap_or("")
                < row.created_at.as_deref().unwrap_or("");
            if (row.from_user && !current.row.from_user)
                || (row.from_user == current.row.from_user && newer)
            {
                best[at] = hit(row, hits);
            } else {
                best[at].hits = hits;
            }
        }
    }
    Ok(best)
}

/// Ranked as clients rank them, with picks and use, before the limit cuts.
fn ranked(
    request: &Request,
    best: Vec<Best>,
    subjects: &HashMap<String, Subject>,
    now: f64,
) -> Vec<MessageHit> {
    let known: Vec<(&Best, &Subject)> = best
        .iter()
        .filter_map(|hit| Some((hit, subjects.get(&hit.row.thread_id)?)))
        .collect();
    let ranks: Vec<MessageRank<'_>> = known
        .iter()
        .map(|(hit, subject)| MessageRank {
            from_user: hit.row.from_user,
            quality: hit.quality,
            hits: hit.hits,
            created_at: hit.row.created_at.as_deref(),
            subject,
        })
        .collect();
    rank_messages(
        &ranks,
        &fold_search_query(&request.query),
        now,
        request.picks,
    )
    .into_iter()
    .take(request.limit)
    .map(|at| {
        let hit = known[at].0;
        MessageHit {
            thread_id: hit.row.thread_id.clone(),
            project_id: hit.row.project_id.clone(),
            message_id: hit.row.message_id.clone(),
            from_user: hit.row.from_user,
            snippet: snippet(&hit.text, hit.offset),
            created_at: hit.row.created_at.clone(),
            quality: hit.quality,
            hits: hit.hits,
        }
    })
    .collect()
}

pub(crate) async fn search(
    reader: &Reader,
    cancelled: &Cancelled,
    now: i64,
    request: Request,
) -> Result<Vec<MessageHit>, SearchError> {
    let query = request.query.clone();
    let project_ids = request
        .project_ids
        .as_ref()
        .map(talia_json::to_string)
        .transpose()?;
    let excluded = talia_json::to_string(&request.excluded_thread_ids)?;
    let token = cancelled.clone();
    let rows = reader
        .read(cancelled, move |conn| {
            let Some(search) = message_search(&query, indexes(conn)?) else {
                return Ok(Vec::new());
            };
            candidates(conn, &search, project_ids.as_deref(), &excluded, &token)
        })
        .await?;
    // Grading thousands of messages holds neither a reader nor the runtime.
    let query = request.query.clone();
    let token = cancelled.clone();
    let best = tokio::task::spawn_blocking(move || best_per_thread(&query, rows, &token))
        .await
        .map_err(|_| SearchError::Cancelled)??;
    if best.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = best.iter().map(|hit| hit.row.thread_id.clone()).collect();
    let subjects = reader
        .read(cancelled, move |conn| subjects::of_opens(conn, &ids))
        .await?;
    Ok(ranked(&request, best, &subjects, now as f64))
}
