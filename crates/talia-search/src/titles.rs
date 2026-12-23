//! Title, branch, pull request and project matches: an agent's search, and the
//! older settled threads a client's search brings back (`ThreadSearch.ts`,
//! `searchThreads`, `searchOlderSettled` and `rankTitles`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use talia_store::rusqlite::Connection;

use crate::SearchError;
use crate::kept::Older;
use crate::messages::{self, MessageHit};
use crate::palette::fold::fold_search_query;
use crate::palette::thread::{Subject, ThreadQuery, rank, score};
use crate::read::{Cancelled, Reader};
use crate::subjects::{
    Candidate, OlderSettled, latest_user_messages, older_settled_ids, title_candidates,
};

/// An agent's search returns this many without a limit of its own, and looks at
/// this many message hits.
const DEFAULT_LIMIT: usize = 50;
/// Title rows a client gets per search: the best ones, since a common word can
/// match every thread.
const OLDER_SETTLED_TITLE_ROWS: usize = 15;

/// The candidates that match, best first, as their positions.
fn rank_titles(
    conn: &Connection,
    candidates: &[Arc<Candidate>],
    normalized: &str,
    now: f64,
    picks: bool,
    cancelled: &Cancelled,
) -> Result<Vec<usize>, SearchError> {
    let query = ThreadQuery::new(normalized);
    let matched = rank(candidates, |candidate, typos| {
        score(
            &query,
            &candidate.subject,
            candidate.fields(),
            now,
            typos,
            picks,
        )
    });
    let first: Vec<usize> = matched.into_iter().map(|(at, _)| at).collect();
    cancelled.check()?;
    if first.len() <= 1 {
        return Ok(first);
    }
    // Only matched threads are asked what the user last wrote.
    let ids: Vec<String> = first
        .iter()
        .map(|&at| candidates[at].thread_id.clone())
        .collect();
    let latest = latest_user_messages(conn, &ids)?;
    if latest
        .values()
        .all(|row| row.at.is_none() && !row.any_user_role)
    {
        return Ok(first);
    }
    let subjects: Vec<(usize, Subject)> = first
        .into_iter()
        .map(|at| {
            let candidate = &candidates[at];
            let subject = match latest.get(&candidate.thread_id) {
                Some(latest) => candidate.subject_with(latest),
                None => candidate.subject.clone(),
            };
            (at, subject)
        })
        .collect();
    cancelled.check()?;
    Ok(rank(&subjects, |(at, subject), typos| {
        score(&query, subject, candidates[*at].fields(), now, typos, picks)
    })
    .into_iter()
    .map(|(position, _)| subjects[position].0)
    .collect())
}

/// What an agent's search found (`ThreadSearchHit`).
pub(crate) enum Hit {
    Title {
        thread_id: String,
        project_id: String,
        title: String,
    },
    Message {
        hit: MessageHit,
        title: String,
    },
}

struct Titles {
    /// The best title matches, up to the limit.
    hits: Vec<Hit>,
    /// Every thread matched by its title.
    matched: Vec<String>,
    /// The title of each searchable thread.
    all: HashMap<String, String>,
}

/// Titles first, then message matches for the threads the titles miss.
pub(crate) async fn search_threads(
    reader: &Reader,
    cancelled: &Cancelled,
    now: i64,
    query: &str,
    limit: Option<usize>,
    project_id: Option<&str>,
) -> Result<Vec<Hit>, SearchError> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    let normalized = fold_search_query(query);
    let project = project_id.map(str::to_owned);
    let token = cancelled.clone();
    let titles = reader
        .read(cancelled, move |conn| {
            let candidates = title_candidates(conn, project.as_deref())?;
            // An agent's search has no use for the user's palette picks.
            let ranked = rank_titles(conn, &candidates, &normalized, now as f64, false, &token)?;
            let hits = ranked
                .iter()
                .take(limit)
                .map(|&at| Hit::Title {
                    thread_id: candidates[at].thread_id.clone(),
                    project_id: candidates[at].project_id.clone(),
                    title: candidates[at].title.clone(),
                })
                .collect();
            let matched = ranked
                .iter()
                .map(|&at| candidates[at].thread_id.clone())
                .collect();
            let all = candidates
                .iter()
                .map(|candidate| (candidate.thread_id.clone(), candidate.title.clone()))
                .collect();
            Ok(Titles { hits, matched, all })
        })
        .await?;
    // The message slots are for threads the titles miss: a weaker title match
    // found again by its messages would push out a better one.
    let found = messages::search(
        reader,
        cancelled,
        now,
        messages::Request {
            query: query.to_owned(),
            limit: DEFAULT_LIMIT,
            project_ids: project_id.map(|id| vec![id.to_owned()]),
            excluded_thread_ids: titles.matched,
            picks: false,
        },
    )
    .await?;
    let found: Vec<Hit> = found
        .into_iter()
        .filter_map(|hit| {
            let title = titles.all.get(&hit.thread_id)?.clone();
            Some(Hit::Message { hit, title })
        })
        .collect();
    // A fifth of the slots stay for message matches, as the palette keeps its
    // "In messages" section.
    let message_slots = found.len().min(limit / 5);
    let mut hits = titles.hits;
    hits.truncate(limit - message_slots);
    hits.extend(found);
    hits.truncate(limit);
    Ok(hits)
}

/// A client's search for the settled threads its shell may not hold.
pub(crate) struct OlderSearch {
    pub(crate) query: String,
    pub(crate) older: OlderSettled,
    /// The caller's name for this environment, which its palette also matches.
    pub(crate) environment_label: Option<String>,
    /// The threads the message search found, in its order.
    pub(crate) message_thread_ids: Vec<String>,
}

/// The best title matches among the older settled threads, then the older ones
/// among the message matches.
pub(crate) async fn older_settled(
    reader: &Reader,
    kept: &Older,
    cancelled: &Cancelled,
    now: i64,
    search: OlderSearch,
) -> Result<Vec<String>, SearchError> {
    let token = cancelled.clone();
    let kept = kept.clone();
    // Taken before the snapshot: a write in between only reads again.
    let version = reader.version();
    reader
        .read(cancelled, move |conn| {
            let normalized = fold_search_query(&search.query);
            let label = search.environment_label.as_deref();
            let candidates = kept.candidates(conn, version, &search.older, label)?;
            let ranked = rank_titles(conn, &candidates, &normalized, now as f64, true, &token)?;
            let mut ids: Vec<String> = ranked
                .iter()
                .take(OLDER_SETTLED_TITLE_ROWS)
                .map(|&at| candidates[at].thread_id.clone())
                .collect();
            let mut seen: HashSet<&str> = ids.iter().map(String::as_str).collect();
            let rest: Vec<String> = search
                .message_thread_ids
                .iter()
                .filter(|id| seen.insert(id.as_str()))
                .cloned()
                .collect();
            if rest.is_empty() {
                return Ok(ids);
            }
            let older: HashSet<String> = older_settled_ids(conn, &search.older, &rest)?
                .into_iter()
                .collect();
            ids.extend(rest.into_iter().filter(|id| older.contains(id)));
            Ok(ids)
        })
        .await
}
