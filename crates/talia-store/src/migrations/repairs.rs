//! Upstream's migrations 50, 64 and 66, which rewrite rows in JavaScript: the
//! pull request links of older threads, and the times of threads that one
//! client settled all at once.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, Row, params};
use serde_json::{Value, json};
use url::Url;

use super::column_exists;
use super::data::text;
use crate::error::{Error, Result};

/// The largest whole number that a JavaScript number holds exactly.
const SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

struct Key {
    host: String,
    repository: String,
    number: i64,
}

/// What `parseChangeRequestUrl` reads out of a link.
struct Claim {
    host: String,
    repository: String,
    number: i64,
    /// With the port, where the key is made of it.
    authority: Option<String>,
}

fn pattern(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

macro_rules! regex {
    ($text:expr) => {{
        static REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| pattern($text));
        REGEX.as_ref()
    }};
}

fn canonical_repository_key(key: &str) -> String {
    let ssh =
        regex!(r"^(?:ssh\.dev\.azure\.com|vs-ssh\.visualstudio\.com)/v3/([^/]+)/([^/]+)/([^/]+)$");
    let old = regex!(r"^([^.]+)\.visualstudio\.com/(?:defaultcollection/)?([^/]+)/_git/([^/]+)$");
    let mut key = key.to_owned();
    for named in [ssh, old].into_iter().flatten() {
        key = named
            .replace(&key, "dev.azure.com/$1/$2/_git/$3")
            .into_owned();
    }
    key
}

fn is_host_of(hostname: &str, apex: &str, label: &str) -> bool {
    hostname == apex
        || hostname.ends_with(&format!(".{apex}"))
        || hostname.split('.').any(|part| part == label)
}

fn claim(host: &str, pattern: Option<&Regex>, path: &str) -> Option<Claim> {
    let found = pattern?.captures(path)?;
    let number: u64 = found.get(2)?.as_str().parse().ok()?;
    (number > 0 && number as f64 <= SAFE_INTEGER).then(|| Claim {
        host: host.to_owned(),
        repository: found[1].to_lowercase(),
        number: i64::try_from(number).unwrap_or_default(),
        authority: None,
    })
}

fn parse_change_request_url(target: &str) -> Option<Claim> {
    let url = Url::parse(target).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_lowercase();
    let path = url.path();
    let authority = || match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.clone(),
    };
    if host == "git.cafe" || host == "staging.git.cafe" {
        let pulls = regex!(r"^/([^/]+/[^/]+)/pulls?/([0-9]+)(?:/|$)");
        if let Some(found) = claim(&host, pulls, path) {
            return Some(found);
        }
    } else {
        if is_host_of(&host, "github.com", "github") {
            let pull = regex!(r"^/([^/]+/[^/]+)/pull/([0-9]+)(?:/|$)");
            if let Some(found) = claim(&host, pull, path) {
                return Some(found);
            }
        }
        let forgejo = regex!(r"^/([^/]+(?:/[^/]+)+)/pulls/([0-9]+)(?:/|$)");
        if forgejo.is_some_and(|forgejo| forgejo.is_match(path)) {
            return claim(&host, forgejo, path).map(|found| Claim {
                authority: Some(authority()),
                ..found
            });
        }
        let gitlab = regex!(r"^/([^/]+(?:/[^/]+)+)/-/merge_requests/([0-9]+)(?:/|$)");
        if gitlab.is_some_and(|gitlab| gitlab.is_match(path)) {
            return claim(&host, gitlab, path);
        }
        if is_host_of(&host, "bitbucket.org", "bitbucket") {
            let pull = regex!(r"^/([^/]+/[^/]+)/pull-requests/([0-9]+)(?:/|$)");
            if let Some(found) = claim(&host, pull, path) {
                return Some(found);
            }
        }
    }
    let azure = regex!(r"^/((?:[^/]+/)*_git/[^/]+)/pullrequest/([0-9]+)(?:/|$)");
    let found = claim(&host, azure, path)?;
    Some(match url.port() {
        Some(_) => Claim {
            authority: Some(authority()),
            ..found
        },
        None => found,
    })
}

/// `legacyThreadPullRequestKey`, frozen for migrations 50 and 64.
fn legacy_key(repository: &str, number: i64, url: &str) -> Key {
    let parsed = parse_change_request_url(url).filter(|parsed| parsed.number == number);
    if let Some(parsed) = parsed {
        let canonical = canonical_repository_key(&format!("{}/{}", parsed.host, parsed.repository));
        if parsed.authority.is_some() || canonical.starts_with("dev.azure.com/") {
            let host = parsed.authority.as_deref().unwrap_or(&parsed.host);
            let whole = format!(
                "{}/{}",
                host.trim().to_lowercase(),
                parsed.repository.trim().to_lowercase()
            );
            let canonical = canonical_repository_key(&whole);
            let (host, repository) = canonical.split_once('/').unwrap_or((&canonical, ""));
            return Key {
                host: host.to_owned(),
                repository: repository.to_owned(),
                number,
            };
        }
    }
    let host = Url::parse(url).ok();
    let host = host.as_ref().map(|url| url.host_str().unwrap_or_default());
    let host = host.unwrap_or("unknown").trim().to_lowercase();
    Key {
        host: if host.is_empty() {
            "unknown".to_owned()
        } else {
            host
        },
        repository: repository.trim().to_lowercase(),
        number,
    }
}

/// The repository, number and link of a `linkedPullRequest`, when it has all.
fn linked(json: &str) -> Option<(String, i64, String)> {
    let value = talia_json::parse(json).ok()?;
    let repository = value["repository"].as_str()?;
    let number = value["number"].as_f64()?;
    let url = value["url"].as_str()?;
    let whole = number.fract() == 0.0 && (1.0..=SAFE_INTEGER).contains(&number);
    (whole && !repository.trim().is_empty() && !url.trim().is_empty())
        .then(|| (repository.to_owned(), number as i64, url.to_owned()))
}

/// Migration 50: the link of a thread of the first generation becomes a row.
pub(super) fn link_legacy_pull_requests(conn: &Connection) -> Result<()> {
    if !column_exists(conn, "projection_threads", "linked_pull_request_json")? {
        return Ok(());
    }
    let rows = conn
        .prepare(
            "SELECT thread_id, updated_at, linked_pull_request_json FROM projection_threads \
             WHERE linked_pull_request_json IS NOT NULL",
        )?
        .query_map([], |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut insert = conn.prepare(
        "INSERT OR IGNORE INTO projection_thread_pull_requests (thread_id, host, repository, \
         number, url, source, linked_at, snapshot_json, stack_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, 'manual', ?6, NULL, NULL)",
    )?;
    for (thread, updated_at, json) in rows {
        let Some((repository, number, url)) = json.as_deref().and_then(linked) else {
            continue;
        };
        let key = legacy_key(&repository, number, &url);
        insert.execute(params![
            thread,
            key.host,
            key.repository,
            key.number,
            url,
            updated_at
        ])?;
    }
    Ok(())
}

/// The `pullRequests` that stand for a `linkedPullRequest` of the second
/// generation. One that upstream cannot decode stops its migration too.
fn links(of: &str, json: Option<&str>, linked_at: Option<&str>) -> Result<String> {
    let bad = || {
        Error::Migration(format!(
            "the linked pull request of {of} is not one that upstream reads"
        ))
    };
    let value = talia_json::parse(json.ok_or_else(bad)?).map_err(|_| bad())?;
    let field = |name: &str| {
        let text = value[name].as_str().map(str::trim);
        text.filter(|text| !text.is_empty()).ok_or_else(bad)
    };
    field("projectId")?;
    let (repository, url) = (field("repository")?, field("url")?);
    let number = value["number"].as_f64().ok_or_else(bad)?;
    if number.fract() != 0.0 || !(1.0..=SAFE_INTEGER).contains(&number) {
        return Err(bad());
    }
    let key = legacy_key(repository, number as i64, url);
    Ok(talia_json::stringify(&json!([{
        "host": key.host,
        "repository": key.repository,
        "number": key.number,
        "url": url,
        "source": "manual",
        "linkedAt": linked_at.ok_or_else(bad)?,
        "snapshot": Value::Null,
        "stack": Value::Null,
    }])))
}

/// Migration 64: threads and their events say `pullRequests`.
pub(super) fn canonicalize_pull_request_links(conn: &Connection) -> Result<()> {
    const OLD_SHAPE: &str = "json_valid(payload_json) \
        AND json_type(payload_json, '$.pullRequests') IS NULL \
        AND json_type(payload_json, '$.linkedPullRequest') = 'object'";
    let threads = conn
        .prepare(&format!(
            "SELECT thread_id, json_extract(payload_json, '$.linkedPullRequest'), updated_at \
             FROM orchestration_v2_projection_threads WHERE {OLD_SHAPE} ORDER BY thread_id"
        ))?
        .query_map([], |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (thread, json, updated_at) in threads {
        let of = format!("thread {}", thread.as_deref().unwrap_or_default());
        let links = links(&of, json.as_deref(), updated_at.as_deref())?;
        conn.execute(
            "UPDATE orchestration_v2_projection_threads \
             SET payload_json = json_set(payload_json, '$.pullRequests', json(?1)) \
             WHERE thread_id = ?2",
            params![links, thread],
        )?;
    }
    // The events too, so that rebuilding cannot restore the old shape.
    let events = conn
        .prepare(&format!(
            "SELECT sequence, json_extract(payload_json, '$.linkedPullRequest'), \
             json_extract(payload_json, '$.updatedAt') FROM orchestration_events \
             WHERE application_event_version = 2 AND aggregate_kind = 'thread' \
             AND event_type LIKE 'thread.%' AND {OLD_SHAPE} ORDER BY sequence"
        ))?
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, text(row, 1)?, text(row, 2)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (sequence, json, updated_at) in events {
        let of = format!("event {sequence}");
        let links = links(&of, json.as_deref(), updated_at.as_deref())?;
        conn.execute(
            "UPDATE orchestration_events \
             SET payload_json = json_set(payload_json, '$.pullRequests', json(?1)) \
             WHERE sequence = ?2",
            params![links, sequence],
        )?;
    }
    Ok(())
}

/// Upstream's query for the settlements that one client made in a sweep: ten
/// threads or more, each within thirty seconds of the one before.
const SWEPT: &str = "
WITH
legacy_settlements AS (
  SELECT stream_id AS thread_id, occurred_at, unixepoch(occurred_at, 'subsec') AS occurred_seconds
  FROM orchestration_events
  WHERE aggregate_kind = 'thread' AND event_type = 'thread.settled' AND actor_kind = 'client'
    AND application_event_version = 1
    AND json_type(payload_json, '$.settledAt') = 'text'
    AND json_extract(payload_json, '$.settledAt') = occurred_at
    AND json_extract(metadata_json, '$.origin.appVersion') IN ('0.0.35', '0.0.36', '0.0.37', '0.0.38')
    AND julianday(occurred_at) < julianday('2026-09-05T00:00:00.000Z')
),
ordered AS (
  SELECT thread_id, occurred_at, occurred_seconds,
    occurred_seconds - LAG(occurred_seconds) OVER (ORDER BY occurred_seconds, thread_id)
      AS gap_seconds
  FROM legacy_settlements
),
clustered AS (
  SELECT thread_id, occurred_at, occurred_seconds,
    SUM(CASE WHEN gap_seconds IS NULL OR gap_seconds > 30 THEN 1 ELSE 0 END)
      OVER (ORDER BY occurred_seconds, thread_id) AS cluster_id
  FROM ordered
),
burst_clusters AS (
  SELECT cluster_id, COUNT(DISTINCT thread_id) AS distinct_thread_count,
    MAX(occurred_seconds) - MIN(occurred_seconds) AS span_seconds
  FROM clustered
  GROUP BY cluster_id
)
SELECT DISTINCT clustered.thread_id, clustered.occurred_at
FROM clustered
JOIN burst_clusters ON burst_clusters.cluster_id = clustered.cluster_id
WHERE burst_clusters.distinct_thread_count >= 10 AND burst_clusters.span_seconds <= 120
ORDER BY clustered.thread_id, clustered.occurred_at";

const TURN_EVENTS: &str = "
SELECT sequence, event_type, occurred_at,
  json_extract(payload_json, '$.turnId'),
  json_extract(payload_json, '$.createdAt'),
  json_extract(payload_json, '$.updatedAt'),
  json_extract(payload_json, '$.completedAt'),
  json_extract(payload_json, '$.role'),
  json_extract(payload_json, '$.streaming'),
  json_extract(payload_json, '$.session.status'),
  json_extract(payload_json, '$.session.activeTurnId'),
  json_extract(payload_json, '$.session.updatedAt'),
  json_extract(payload_json, '$.checkpointTurnCount'),
  json_extract(payload_json, '$.turnCount')
FROM orchestration_events INDEXED BY idx_orch_events_stream_sequence
WHERE aggregate_kind = 'thread' AND stream_id = ?1
  AND application_event_version = 1 AND sequence > ?2
  AND event_type IN (
    'thread.created', 'thread.turn-start-requested', 'thread.session-set',
    'thread.message-sent', 'thread.turn-interrupt-requested',
    'thread.turn-diff-completed', 'thread.reverted')
ORDER BY sequence LIMIT 500";

struct TurnEvent {
    sequence: i64,
    kind: Option<String>,
    occurred_at: Option<String>,
    turn: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    completed_at: Option<String>,
    role: Option<String>,
    streaming: Option<String>,
    status: Option<String>,
    session_turn: Option<String>,
    session_updated_at: Option<String>,
    checkpoint: Option<f64>,
    turn_count: Option<f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Running,
    Completed,
    Interrupted,
    Error,
}

#[derive(Clone, Copy)]
struct Turn {
    state: State,
    checkpoint: Option<f64>,
}

/// One swept settlement, and the latest thing done in the thread before it.
struct Repair {
    occurred_at: String,
    cutoff: Option<f64>,
    activity: Option<(f64, String)>,
}

struct Activity<'a> {
    time: rusqlite::Statement<'a>,
    repairs: Vec<Repair>,
}

impl Activity<'_> {
    fn time(&mut self, value: &str) -> Result<Option<f64>> {
        Ok(self.time.query_row([value], |row| row.get(0))?)
    }

    fn record(&mut self, value: Option<&str>) -> Result<()> {
        let Some(value) = value else { return Ok(()) };
        let Some(time) = self.time(value)? else {
            return Ok(());
        };
        for repair in &mut self.repairs {
            let after = repair
                .activity
                .as_ref()
                .is_none_or(|(last, _)| time > *last);
            if repair.cutoff.is_some_and(|cutoff| time <= cutoff) && after {
                repair.activity = Some((time, value.to_owned()));
            }
        }
        Ok(())
    }
}

/// The turns of one thread, as its events of the first generation tell them.
#[derive(Default)]
struct Turns {
    all: HashMap<String, Turn>,
    running: BTreeSet<String>,
    active: Option<String>,
}

impl Turns {
    fn take(&mut self, event: &TurnEvent, activity: &mut Activity) -> Result<()> {
        let turn = event.turn.as_ref().and_then(|id| self.all.get(id)).copied();
        match event.kind.as_deref().unwrap_or_default() {
            "thread.created" => *self = Self::default(),
            "thread.turn-start-requested" => activity.record(event.created_at.as_deref())?,
            "thread.session-set" => self.session(event, activity)?,
            "thread.message-sent" => {
                let assistant = event.role.as_deref() == Some("assistant");
                let Some(id) = event.turn.as_ref().filter(|_| assistant) else {
                    return Ok(());
                };
                activity.record(event.created_at.as_deref())?;
                let finished = event.streaming.as_deref() == Some("0");
                if finished && self.active.as_ref() != Some(id) {
                    if turn.is_none_or(|turn| turn.state == State::Running) {
                        activity.record(event.updated_at.as_deref())?;
                        let checkpoint = turn.and_then(|turn| turn.checkpoint);
                        let done = Turn {
                            state: State::Completed,
                            checkpoint,
                        };
                        self.all.insert(id.clone(), done);
                    }
                    self.running.remove(id);
                } else if turn.is_none() {
                    self.start(id);
                }
            }
            "thread.turn-interrupt-requested" => {
                let Some(id) = &event.turn else { return Ok(()) };
                activity.record(event.created_at.as_deref())?;
                let interrupted = Turn {
                    state: State::Interrupted,
                    checkpoint: turn.and_then(|turn| turn.checkpoint),
                };
                self.all.insert(id.clone(), interrupted);
                self.running.remove(id);
            }
            "thread.turn-diff-completed" => {
                let Some(id) = &event.turn else { return Ok(()) };
                activity.record(event.completed_at.as_deref())?;
                let state = if self.active.as_ref() == Some(id) {
                    turn.map_or(State::Running, |turn| turn.state)
                } else if turn.is_some_and(|turn| turn.state == State::Interrupted) {
                    State::Interrupted
                } else {
                    State::Completed
                };
                let checkpoint = event.checkpoint;
                self.all.insert(id.clone(), Turn { state, checkpoint });
                if state == State::Running {
                    self.running.insert(id.clone());
                } else {
                    self.running.remove(id);
                }
            }
            "thread.reverted" => {
                let kept = event.turn_count.unwrap_or(0.0);
                let running = &mut self.running;
                self.all.retain(|id, turn| {
                    let keep = turn.checkpoint.is_some_and(|checkpoint| checkpoint <= kept);
                    if !keep {
                        running.remove(id);
                    }
                    keep
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn start(&mut self, id: &str) {
        let running = Turn {
            state: State::Running,
            checkpoint: None,
        };
        self.all.insert(id.to_owned(), running);
        self.running.insert(id.to_owned());
    }

    /// Ends the running turns for which `ends`, as `state`.
    fn end(&mut self, state: State, ends: impl Fn(&str) -> bool) -> bool {
        let ended: Vec<String> = self.running.iter().filter(|id| ends(id)).cloned().collect();
        for id in &ended {
            if let Some(turn) = self.all.get_mut(id) {
                turn.state = state;
            }
            self.running.remove(id);
        }
        !ended.is_empty()
    }

    fn session(&mut self, event: &TurnEvent, activity: &mut Activity) -> Result<()> {
        let status = event.status.as_deref();
        self.active = match status {
            Some("running") => event.session_turn.clone(),
            _ => None,
        };
        let ended_at = match event.session_updated_at.as_deref() {
            Some(value) if activity.time(value)?.is_some() => Some(value),
            _ => event.occurred_at.as_deref(),
        };
        if let Some(active) = self.active.clone() {
            if self.end(State::Completed, |id| id != active) {
                activity.record(ended_at)?;
            }
            match self.all.get_mut(&active) {
                None => {
                    self.start(&active);
                    activity.record(event.occurred_at.as_deref())?;
                }
                Some(turn) if turn.state == State::Interrupted => {
                    turn.state = State::Running;
                    self.running.insert(active);
                }
                Some(_) => {}
            }
        } else if let Some(status @ ("idle" | "ready" | "error" | "interrupted" | "stopped")) =
            status
        {
            let state = match status {
                "error" => State::Error,
                "interrupted" | "stopped" => State::Interrupted,
                _ => State::Completed,
            };
            if self.end(state, |_| true) {
                activity.record(ended_at)?;
            }
        }
        Ok(())
    }
}

/// A count, or nothing for what is no number: one odd event stops no upgrade.
fn number(row: &Row, column: usize) -> rusqlite::Result<Option<f64>> {
    Ok(match row.get_ref(column)? {
        ValueRef::Integer(number) => Some(number as f64),
        ValueRef::Real(number) => Some(number),
        _ => None,
    })
}

fn turn_events(conn: &Connection, thread: &str, after: i64) -> Result<Vec<TurnEvent>> {
    let mut statement = conn.prepare_cached(TURN_EVENTS)?;
    let events = statement.query_map(params![thread, after], |row| {
        Ok(TurnEvent {
            sequence: row.get(0)?,
            kind: text(row, 1)?,
            occurred_at: text(row, 2)?,
            turn: text(row, 3)?,
            created_at: text(row, 4)?,
            updated_at: text(row, 5)?,
            completed_at: text(row, 6)?,
            role: text(row, 7)?,
            streaming: text(row, 8)?,
            status: text(row, 9)?,
            session_turn: text(row, 10)?,
            session_updated_at: text(row, 11)?,
            checkpoint: number(row, 12)?,
            turn_count: number(row, 13)?,
        })
    })?;
    Ok(events.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Sets the settled times of one thread's swept settlements to the last thing
/// done in it before each.
fn repair_thread(conn: &Connection, thread: &str, swept: Vec<String>) -> Result<()> {
    let time = conn.prepare("SELECT unixepoch(?1, 'subsec')")?;
    let mut activity = Activity {
        time,
        repairs: Vec::with_capacity(swept.len()),
    };
    for occurred_at in swept {
        let cutoff = activity.time(&occurred_at)?;
        activity.repairs.push(Repair {
            occurred_at,
            cutoff,
            activity: None,
        });
    }
    let asked: Vec<String> = activity
        .repairs
        .iter()
        .map(|repair| repair.occurred_at.clone())
        .collect();
    for occurred_at in asked {
        let message: Vec<Option<String>> = conn
            .prepare_cached(
                "SELECT created_at FROM projection_thread_messages \
                 WHERE thread_id = ?1 AND role = 'user' \
                 AND julianday(created_at) <= julianday(?2) \
                 ORDER BY julianday(created_at) DESC LIMIT 1",
            )?
            .query_map(params![thread, occurred_at], |row| text(row, 0))?
            .collect::<rusqlite::Result<_>>()?;
        activity.record(message.first().and_then(Option::as_deref))?;
    }
    // Migration 63 dropped the turns: they are read from the kept events, so
    // that an idle session that stops does not pass for a turn that finished.
    let mut turns = Turns::default();
    let mut after = 0;
    loop {
        let events = turn_events(conn, thread, after)?;
        for event in &events {
            turns.take(event, &mut activity)?;
            after = event.sequence;
        }
        if events.len() < 500 {
            break;
        }
    }
    for repair in activity.repairs {
        let at = repair.activity.map(|(_, value)| value);
        conn.execute(
            "UPDATE projection_threads SET settled_at = COALESCE(?1, created_at) \
             WHERE thread_id = ?2 AND settled_override = 'settled' AND settled_at = ?3",
            params![at, thread, repair.occurred_at],
        )?;
        conn.execute(
            "UPDATE orchestration_v2_projection_threads \
             SET payload_json = json_set(payload_json, '$.settledAt', \
                 COALESCE(?1, json_extract(payload_json, '$.createdAt'))) \
             WHERE thread_id = ?2 \
             AND json_extract(payload_json, '$.settledOverride') = 'settled' \
             AND json_extract(payload_json, '$.settledAt') = ?3",
            params![at, thread, repair.occurred_at],
        )?;
        // The events of the second generation too, so that a rebuild keeps the
        // repair. Those of the first stay as they were.
        conn.execute(
            "UPDATE orchestration_events \
             SET payload_json = json_set(payload_json, '$.settledAt', \
                 COALESCE(?1, json_extract(payload_json, '$.createdAt'), \
                     json_extract(payload_json, '$.settledAt'))) \
             WHERE aggregate_kind = 'thread' AND stream_id = ?2 \
             AND application_event_version = 2 \
             AND json_extract(payload_json, '$.settledOverride') = 'settled' \
             AND json_extract(payload_json, '$.settledAt') = ?3",
            params![at, thread, repair.occurred_at],
        )?;
    }
    Ok(())
}

/// Migration 66: the settled times of threads that a client swept.
pub(super) fn repair_client_settlements(conn: &Connection) -> Result<()> {
    let swept = conn
        .prepare(SWEPT)?
        .query_map([], |row| Ok((text(row, 0)?, text(row, 1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut by_thread: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (thread, occurred_at) in swept {
        if let (Some(thread), Some(occurred_at)) = (thread, occurred_at) {
            by_thread.entry(thread).or_default().push(occurred_at);
        }
    }
    for (thread, swept) in by_thread {
        repair_thread(conn, &thread, swept)?;
    }
    Ok(())
}
