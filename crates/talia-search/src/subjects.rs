//! The fields search scores a thread by, read from its stored payload without
//! decoding the whole of it (`ThreadSearch.ts`: `threadOpens`, the title
//! candidates and `subjectWithLatest`).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2ThreadOpens, ThreadIssueLink, ThreadLinkedPullRequest, ThreadPullRequestLink,
    ThreadPullRequestLinkSource,
};
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::{Connection, params};

use crate::SearchError;
use crate::palette::field::Weighted;
use crate::palette::thread::{Issue, Opens, Pick, PullRequest, Subject, thread_fields};
use crate::query::searchable_thread;
use crate::read::{required, text};

/// Only the newest few pull requests match by title: a triage thread linked to
/// dozens would match almost any word.
const SEARCHED_PULL_REQUEST_TITLES: usize = 3;

/// Upstream's bounds on the stored open stats.
const OPENS_PICKS: usize = 3;
const PICK_QUERY_LENGTH: usize = 32;

/// `Date.parse` of a stored time.
fn millis(time: &str) -> Option<f64> {
    DateTimeUtc::parse(time).map(|time| time.millis() as f64)
}

/// Open stats only rank results, so a value this build cannot read counts as
/// never opened.
fn opens(value: Value) -> Option<Opens> {
    let decoded: OrchestrationV2ThreadOpens = serde_json::from_value(value).ok()?;
    let score = decoded.score.get();
    let scored_at = match decoded.scored_at {
        None => None,
        Some(at) => Some(at?.get()),
    };
    let finite = decoded.opened_at.get().is_finite()
        && scored_at.is_none_or(f64::is_finite)
        && score.is_finite();
    let bounded = score >= 0.0
        && decoded.picks.len() <= OPENS_PICKS
        && decoded.picks.iter().all(|pick| {
            talia_prims::js::utf16_len(&pick.query) <= PICK_QUERY_LENGTH
                && pick.at.get().is_finite()
        });
    (finite && bounded).then(|| Opens {
        opened_at: decoded.opened_at.get(),
        scored_at,
        score,
        picks: decoded
            .picks
            .into_iter()
            .map(|pick| Pick {
                query: pick.query,
                at: pick.at.get(),
            })
            .collect(),
    })
}

/// `new URL(value).host`, when the value is a URL that has one.
fn host(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    let host = url.host_str().filter(|host| !host.is_empty())?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

fn pull_request(number: u64, repository: &str, url: &str, title: Option<String>) -> PullRequest {
    PullRequest {
        number: i64::try_from(number).unwrap_or(i64::MAX),
        title,
        references: vec![format!("{repository}#{number}"), url.to_owned()],
    }
}

/// `threadSearchPullRequests`: the pull requests matched by number, title and
/// reference.
fn pull_requests(
    links: Option<Vec<ThreadPullRequestLink>>,
    linked: Option<ThreadLinkedPullRequest>,
    branch: Option<ThreadLinkedPullRequest>,
) -> Vec<PullRequest> {
    let entry = |link: &ThreadLinkedPullRequest| {
        pull_request(
            link.number,
            link.repository.as_str(),
            link.url.as_str(),
            None,
        )
    };
    let mut found: Vec<PullRequest> = branch.iter().map(&entry).collect();
    let Some(links) = links.filter(|links| !links.is_empty()) else {
        if let Some(linked) = &linked {
            found.push(entry(linked));
        }
        return found;
    };
    // The synced link carries the title, so the same pull request from the
    // branch would only shadow it. Only the URL names the host, and another
    // forge can share the repository path and number.
    let branch_link = branch.as_ref().and_then(|branch| {
        let branch_host = host(branch.url.as_str())?;
        let repository = branch.repository.as_str().to_lowercase();
        links.iter().position(|link| {
            link.number == branch.number
                && link.repository.as_str().to_lowercase() == repository
                && host(link.url.as_str()).as_deref() == Some(branch_host.as_str())
        })
    });
    if branch_link.is_some() {
        found.clear();
    }
    let updated = |link: &ThreadPullRequestLink| {
        let at = link
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.updated_at.as_deref())
            .unwrap_or(&link.linked_at);
        millis(at).unwrap_or(0.0)
    };
    let mut newest: Vec<(usize, &ThreadPullRequestLink)> = links
        .iter()
        .enumerate()
        .filter(|(_, link)| link.source != ThreadPullRequestLinkSource::StackDismissed)
        .collect();
    // Stable: links updated at the same time keep their order.
    newest.sort_by(|left, right| updated(right.1).total_cmp(&updated(left.1)));
    for (rank, (index, link)) in newest.into_iter().enumerate() {
        let title = link
            .snapshot
            .as_ref()
            .filter(|_| rank < SEARCHED_PULL_REQUEST_TITLES)
            .map(|snapshot| snapshot.title.as_str().to_owned());
        let mut request = pull_request(
            link.number,
            link.repository.as_str(),
            link.url.as_str(),
            title,
        );
        if let Some(branch) = branch.as_ref()
            && branch_link == Some(index)
            && link.url != branch.url
        {
            request.references.push(branch.url.as_str().to_owned());
        }
        found.push(request);
    }
    found
}

/// Who started a thread and what the user last did in it, which decide whether
/// it counts as an automated thread nobody has touched.
fn untouched_automated(
    created_by: Option<&str>,
    latest_user_message_at: Option<&str>,
    has_user_role_message: bool,
    opened: bool,
) -> bool {
    latest_user_message_at.is_none()
        && !opened
        && (created_by.is_some_and(|by| by != "user") || has_user_role_message)
}

/// When the user last wrote in the thread `threads`, as clients rank recency:
/// agent notices and scheduled task prompts in the user role do not count.
const LATEST_USER_MESSAGE_AT: &str = "(
  SELECT messages.updated_at
  FROM orchestration_v2_projection_messages AS messages
  WHERE messages.thread_id = threads.thread_id
    AND messages.role = 'user'
    AND COALESCE(json_extract(messages.payload_json, '$.createdBy'), 'user') = 'user'
    AND json_extract(messages.payload_json, '$.scheduledTaskId') IS NULL
  ORDER BY messages.updated_at DESC, messages.message_id DESC
  LIMIT 1
)";

const HAS_USER_ROLE_MESSAGE: &str = "EXISTS (
  SELECT 1
  FROM orchestration_v2_projection_messages AS messages
  WHERE messages.thread_id = threads.thread_id
    AND messages.role = 'user'
)";

/// Subjects for ranking message matches: no title, only use and picks.
pub(crate) fn of_opens(
    conn: &Connection,
    ids: &[String],
) -> Result<HashMap<String, Subject>, SearchError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT
           threads.thread_id,
           json_extract(threads.payload_json, '$.opens'),
           json_extract(threads.payload_json, '$.createdAt'),
           {LATEST_USER_MESSAGE_AT},
           {HAS_USER_ROLE_MESSAGE},
           json_extract(threads.payload_json, '$.createdBy'),
           json_extract(threads.payload_json, '$.settledOverride'),
           json_extract(threads.payload_json, '$.pinnedAt')
         FROM orchestration_v2_projection_threads AS threads
         WHERE threads.thread_id IN (SELECT value FROM json_each(?1))"
    ))?;
    let mut rows = statement.query(params![talia_json::to_string(ids)?])?;
    let mut found = HashMap::new();
    while let Some(row) = rows.next()? {
        let opens = text(row, 1)?
            .and_then(|stored| serde_json::from_str(&stored).ok())
            .and_then(opens);
        let created_at = required(row, 2)?;
        let latest = text(row, 3)?;
        let subject = Subject {
            activity_at: millis(latest.as_deref().unwrap_or(&created_at)),
            untouched_automated: untouched_automated(
                text(row, 5)?.as_deref(),
                latest.as_deref(),
                row.get::<_, i64>(4)? > 0,
                opens.is_some(),
            ),
            opens,
            settled: text(row, 6)?.as_deref() == Some("settled"),
            pinned: text(row, 7)?.is_some(),
            ..Subject::default()
        };
        found.insert(required(row, 0)?, subject);
    }
    Ok(found)
}

/// A thread that title search can find.
pub(crate) struct Candidate {
    pub(crate) thread_id: String,
    pub(crate) project_id: String,
    pub(crate) title: String,
    /// Scored as a thread without user messages.
    pub(crate) subject: Subject,
    created_at: String,
    created_by: Option<String>,
    /// The subject's fields, folded as letters match them.
    fields: OnceLock<Vec<Weighted>>,
}

impl Candidate {
    pub(crate) fn fields(&self) -> &[Weighted] {
        self.fields.get_or_init(|| thread_fields(&self.subject))
    }

    /// The subject once the thread's messages are known: what the user last
    /// wrote, else when the thread began.
    pub(crate) fn subject_with(&self, latest: &Latest) -> Subject {
        let mut subject = self.subject.clone();
        if latest.at.is_none() && !latest.any_user_role {
            return subject;
        }
        subject.activity_at = millis(latest.at.as_deref().unwrap_or(&self.created_at));
        subject.untouched_automated = untouched_automated(
            self.created_by.as_deref(),
            latest.at.as_deref(),
            latest.any_user_role,
            subject.opens.is_some(),
        );
        subject
    }
}

/// The values `json_extract` gathered from a payload, taken one by one.
struct Fields(std::vec::IntoIter<Value>);

impl Fields {
    fn parse(stored: Option<&str>) -> Result<Self, SearchError> {
        let stored = stored.ok_or_else(|| decode("a thread payload is not JSON"))?;
        match serde_json::from_str(stored) {
            Ok(Value::Array(values)) => Ok(Self(values.into_iter())),
            _ => Err(decode("a thread payload cannot be read")),
        }
    }

    fn value(&mut self) -> Value {
        self.0.next().unwrap_or(Value::Null)
    }

    fn get<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, SearchError> {
        serde_json::from_value(self.value()).map_err(|error| decode(&error.to_string()))
    }
}

fn decode(reason: &str) -> SearchError {
    SearchError::Decode(reason.to_owned())
}

/// The fields both title searches score, in the order both statements extract
/// them: title, branch, the three pull request fields, issues, opens, created,
/// creator and pinned.
struct Scored {
    title: String,
    created_at: String,
    created_by: Option<String>,
    subject: Subject,
}

fn scored(fields: &mut Fields, project_title: String) -> Result<Scored, SearchError> {
    let title: String = fields.get()?;
    let branch: Option<String> = fields.get()?;
    let links: Option<Vec<ThreadPullRequestLink>> = fields.get()?;
    let linked: Option<ThreadLinkedPullRequest> = fields.get()?;
    let branch_link: Option<ThreadLinkedPullRequest> = fields.get()?;
    let issues: Option<Vec<ThreadIssueLink>> = fields.get()?;
    let opens = opens(fields.value());
    let created_at: String = fields.get()?;
    let created_by: Option<String> = fields.get()?;
    let pinned_at: Option<String> = fields.get()?;
    let subject = Subject {
        title: title.clone(),
        branch,
        project_title: Some(project_title),
        pull_requests: pull_requests(links, linked, branch_link),
        issues: issues
            .unwrap_or_default()
            .into_iter()
            .map(|issue| Issue {
                display_key: issue.display_key.as_str().to_owned(),
                scope: issue.scope.as_str().to_owned(),
                url: issue.url.as_str().to_owned(),
            })
            .collect(),
        activity_at: millis(&created_at),
        untouched_automated: untouched_automated(
            created_by.as_deref(),
            None,
            false,
            opens.is_some(),
        ),
        opens,
        pinned: pinned_at.is_some(),
        ..Subject::default()
    };
    Ok(Scored {
        title,
        created_at,
        created_by,
        subject,
    })
}

/// Every searchable thread, or those of one project, for an agent's search.
pub(crate) fn title_candidates(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<Arc<Candidate>>, SearchError> {
    let scope = match project_id {
        Some(_) => "AND threads.project_id = ?1",
        None => "",
    };
    let mut statement = conn.prepare_cached(&format!(
        "SELECT
           threads.thread_id,
           CASE WHEN json_valid(threads.payload_json) THEN json_extract(
             threads.payload_json,
             '$.id', '$.projectId', '$.title', '$.branch', '$.pullRequests', '$.linkedPullRequest',
             '$.branchPullRequest', '$.issues', '$.opens', '$.createdAt', '$.createdBy',
             '$.pinnedAt', '$.settledOverride'
           ) END,
           projects.title
         FROM orchestration_v2_projection_threads AS threads
         INNER JOIN projection_projects AS projects
           ON projects.project_id = threads.project_id
         WHERE {searchable}
           AND projects.deleted_at IS NULL
           {scope}",
        searchable = searchable_thread("threads"),
    ))?;
    let mut rows = match project_id {
        Some(id) => statement.query(params![id])?,
        None => statement.query([])?,
    };
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let project_title = required(row, 2)?;
        let mut fields = Fields::parse(text(row, 1)?.as_deref())?;
        let thread_id: String = fields.get()?;
        let project_id: String = fields.get()?;
        let mut scored = scored(&mut fields, project_title)?;
        let settled: Option<String> = fields.get()?;
        scored.subject.id = Some(thread_id.clone());
        scored.subject.settled = settled.as_deref() == Some("settled");
        found.push(Arc::new(Candidate {
            thread_id,
            project_id,
            title: scored.title,
            subject: scored.subject,
            created_at: scored.created_at,
            created_by: scored.created_by,
            fields: OnceLock::new(),
        }));
    }
    Ok(found)
}

/// The settled threads a shell may leave out: those settled before `before`.
pub(crate) struct OlderSettled {
    pub(crate) before: String,
    /// As a JSON array.
    pub(crate) project_ids: Option<String>,
}

/// The conditions both older settled statements share. The settled tests repeat
/// the index expressions, so SQLite filters on the index before it reads the
/// payload.
fn older_settled_condition() -> String {
    let indexed = |path: &str| {
        format!(
            "(CASE WHEN json_valid(threads.payload_json) \
             THEN json_extract(threads.payload_json, '{path}') END)"
        )
    };
    format!(
        "{settled} = 'settled'
         AND {settled_at} < ?1
         AND {searchable}
         AND (?2 IS NULL OR threads.project_id IN (SELECT value FROM json_each(?2)))",
        settled = indexed("$.settledOverride"),
        settled_at = indexed("$.settledAt"),
        searchable = searchable_thread("threads"),
    )
}

/// What the database holds of one older settled thread, as far as search reads
/// it.
pub(crate) struct OlderRow {
    pub(crate) thread_id: String,
    pub(crate) project_id: String,
    pub(crate) project_title: String,
    /// The scored fields of the payload, as `json_extract` gathered them.
    pub(crate) fields: String,
}

/// Every older settled thread.
pub(crate) fn older_settled_rows(
    conn: &Connection,
    older: &OlderSettled,
) -> Result<Vec<OlderRow>, SearchError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT
           threads.thread_id,
           json_extract(
             threads.payload_json,
             '$.title', '$.branch', '$.pullRequests', '$.linkedPullRequest', '$.branchPullRequest',
             '$.issues', '$.opens', '$.createdAt', '$.createdBy', '$.pinnedAt'
           ),
           projects.title,
           threads.project_id
         FROM orchestration_v2_projection_threads AS threads
         INNER JOIN projection_projects AS projects
           ON projects.project_id = threads.project_id
         WHERE {condition}
           AND projects.deleted_at IS NULL",
        condition = older_settled_condition(),
    ))?;
    let mut rows = statement.query(params![older.before, older.project_ids])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.push(OlderRow {
            thread_id: required(row, 0)?,
            fields: text(row, 1)?.ok_or_else(|| decode("a thread payload is not JSON"))?,
            project_title: required(row, 2)?,
            project_id: required(row, 3)?,
        });
    }
    Ok(found)
}

/// The candidate of a row, with the caller's name for this environment.
pub(crate) fn older_settled_candidate(
    row: &OlderRow,
    environment_label: Option<&str>,
) -> Result<Candidate, SearchError> {
    let mut fields = Fields::parse(Some(row.fields.as_str()))?;
    let mut scored = scored(&mut fields, row.project_title.clone())?;
    scored.subject.id = Some(row.thread_id.clone());
    scored.subject.settled = true;
    scored.subject.environment_label = environment_label.map(str::to_owned);
    Ok(Candidate {
        thread_id: row.thread_id.clone(),
        project_id: row.project_id.clone(),
        title: scored.title,
        subject: scored.subject,
        created_at: scored.created_at,
        created_by: scored.created_by,
        fields: OnceLock::new(),
    })
}

/// Those of `ids` that are older settled threads.
pub(crate) fn older_settled_ids(
    conn: &Connection,
    older: &OlderSettled,
    ids: &[String],
) -> Result<Vec<String>, SearchError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT threads.thread_id
         FROM orchestration_v2_projection_threads AS threads
         WHERE threads.thread_id IN (SELECT value FROM json_each(?3))
           AND {condition}",
        condition = older_settled_condition(),
    ))?;
    let ids = talia_json::to_string(ids)?;
    let mut rows = statement.query(params![older.before, older.project_ids, ids])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.push(required(row, 0)?);
    }
    Ok(found)
}

/// What the user last wrote in a thread.
#[derive(Clone, Debug)]
pub(crate) struct Latest {
    pub(crate) at: Option<String>,
    pub(crate) any_user_role: bool,
}

/// Read for matched threads only, so a search never scans all of history.
pub(crate) fn latest_user_messages(
    conn: &Connection,
    ids: &[String],
) -> Result<HashMap<String, Latest>, SearchError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT threads.thread_id, {LATEST_USER_MESSAGE_AT}, {HAS_USER_ROLE_MESSAGE}
         FROM orchestration_v2_projection_threads AS threads
         WHERE threads.thread_id IN (SELECT value FROM json_each(?1))"
    ))?;
    let mut rows = statement.query(params![talia_json::to_string(ids)?])?;
    let mut found = HashMap::new();
    while let Some(row) = rows.next()? {
        found.insert(
            required(row, 0)?,
            Latest {
                at: text(row, 1)?,
                any_user_role: row.get::<_, i64>(2)? > 0,
            },
        );
    }
    Ok(found)
}
