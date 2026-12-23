//! Scoring a thread by its title, branch, pull requests and project, and the
//! order of results (`paletteSearch.ts`, `scoreThreadSearch`,
//! `rankSearchItems` and `rankMessageMatches`).

use std::sync::LazyLock;

use regress::Regex;

use super::field::{
    FieldsMatch, PREFIX_MIN_LENGTH, Query, WHOLE_NAME, Weighted, is_filler, match_fields,
};
use super::fold::{exact_phrase, fold_query_words};
use super::message::{PHRASE_BONUS, PREFIX_QUALITY};
use crate::js;

const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const RECENCY_HALF_LIFE_MS: f64 = 14.0 * DAY_MS;
const PICK_WINDOW_MS: f64 = 21.0 * DAY_MS;
/// Picked queries are stored this long.
const PICK_MAX_LENGTH: usize = 32;
const USE_BOOST_LIMIT: f64 = 2.5;
const UNTOUCHED_AUTOMATED_BOOST: f64 = 0.65;
const PINNED_BOOST: f64 = 0.15;
const SETTLED_PENALTY: f64 = 0.15;
const REFERENCE_PREFIX_MIN: usize = 8;
const USER_MESSAGE_SOURCE_BOOST: f64 = 1.35;

#[derive(Clone, Debug, Default)]
pub(crate) struct Pick {
    pub(crate) query: String,
    pub(crate) at: f64,
}

/// `OrchestrationV2ThreadOpens`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Opens {
    pub(crate) opened_at: f64,
    pub(crate) scored_at: Option<f64>,
    pub(crate) score: f64,
    pub(crate) picks: Vec<Pick>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PullRequest {
    pub(crate) number: i64,
    pub(crate) title: Option<String>,
    /// `owner/repo#123` and the URL, matched only by a whole query.
    pub(crate) references: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Issue {
    pub(crate) display_key: String,
    pub(crate) scope: String,
    pub(crate) url: String,
}

/// `ThreadSearchSubject`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Subject {
    pub(crate) id: Option<String>,
    pub(crate) title: String,
    pub(crate) branch: Option<String>,
    pub(crate) project_title: Option<String>,
    pub(crate) environment_label: Option<String>,
    pub(crate) pull_requests: Vec<PullRequest>,
    pub(crate) issues: Vec<Issue>,
    /// Latest user activity, in epoch milliseconds.
    pub(crate) activity_at: Option<f64>,
    pub(crate) opens: Option<Opens>,
    pub(crate) untouched_automated: bool,
    pub(crate) settled: bool,
    pub(crate) pinned: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ThreadMatch {
    pub(crate) score: f64,
    pub(crate) quality: f64,
    pub(crate) whole_words: bool,
    pub(crate) strong: bool,
    pub(crate) picked_at: Option<f64>,
    pub(crate) picked_exactly: bool,
    pub(crate) linked: bool,
    pub(crate) settled: bool,
    pub(crate) used: f64,
}

fn decay(age_ms: f64) -> f64 {
    2.0_f64.powf(-age_ms.max(0.0) / RECENCY_HALF_LIFE_MS)
}

/// `query` as a pick is stored and compared.
pub(crate) fn picked_query(query: &str) -> String {
    let folded = js::units(&fold_query_words(query));
    let mut cut = &folded[..folded.len().min(PICK_MAX_LENGTH)];
    if cut.last().is_some_and(|&unit| js::is_high_surrogate(unit)) {
        cut = &cut[..cut.len() - 1];
    }
    talia_prims::js::trim(&js::string(cut)).to_owned()
}

fn thread_use(thread: &Subject, now: f64) -> f64 {
    if thread.untouched_automated {
        return UNTOUCHED_AUTOMATED_BOOST;
    }
    let recency = thread.activity_at.map_or(0.0, |at| decay(now - at));
    let opens = thread.opens.as_ref().map_or(0.0, |opens| {
        opens.score * decay(now - opens.scored_at.unwrap_or(opens.opened_at))
    });
    let opens_boost = if opens > 0.0 {
        0.5 * (1.0 + opens).log2()
    } else {
        0.0
    };
    let lifecycle = if thread.pinned { PINNED_BOOST } else { 0.0 }
        - if thread.settled { SETTLED_PENALTY } else { 0.0 };
    1.0 + recency + opens_boost + lifecycle
}

/// The latest pick of the thread for this query, while it lasts.
fn active_pick<'a>(thread: &'a Subject, picked: &str, now: f64) -> Option<&'a Pick> {
    let picks = &thread.opens.as_ref()?.picks;
    let prefix = js::len(picked) >= PREFIX_MIN_LENGTH;
    let mut exact: Option<&Pick> = None;
    let mut latest: Option<&Pick> = None;
    for pick in picks {
        if now - pick.at > PICK_WINDOW_MS {
            continue;
        }
        let is_exact = pick.query == picked;
        if is_exact && exact.is_none_or(|found| pick.at > found.at) {
            exact = Some(pick);
        }
        if (is_exact || (prefix && pick.query.starts_with(picked)))
            && latest.is_none_or(|found| pick.at > found.at)
        {
            latest = Some(pick);
        }
    }
    exact.or(latest)
}

macro_rules! pattern {
    ($name:ident, $pattern:expr, $flags:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| {
            Regex::with_flags($pattern, $flags).expect("the pattern is written here")
        });
    };
}

// The app's own worktree prefix ("t3/", "t3code/", "t3-<hex>") would match
// nearly every thread.
pattern!(
    WORKTREE_PREFIX,
    r"^(?:(?:t3|t3code)/(?=\S)|t3-(?=[0-9a-f]{8}$))",
    ""
);
pattern!(
    FLAT_PREFIX_IN_QUERY,
    r"(^| )t3-(?=[0-9a-f]{1,8}(?: |$))",
    "g"
);
pattern!(PULL_WORD, r"^(?:pr|pull request|pull)\s*(?=#?\d)", "");
pattern!(HASH, r"^#\s*", "");
pattern!(
    NUMBER,
    r"^(?:(pr|pull request|pull|issue)\s*)?#?\s*(\d+)$",
    ""
);
pattern!(KEY, r"^[a-z][a-z0-9_]*-\d+$", "");
pattern!(SCOPED, r"^[\w.-]+(?:\/[\w.-]+)+#\d+$", "");
pattern!(LINK, r"^(?:https?:\/\/[^\s/]+|[^\s/]+\.[^\s/]+)\/\S+$", "");
pattern!(
    ITEM_ROUTE,
    r"\/(?:pulls?|pull-requests|issues?|merge_requests)\/(?:\d+|[a-z][a-z0-9_]*-\d+)(?=[/?#]|$)",
    ""
);
pattern!(
    THROUGH_ITEM_ROUTE,
    r"^.*\/(?:pulls?|pull-requests|issues?|merge_requests)\/(?:\d+|[a-z][a-z0-9_]*-\d+)(?=[/?#]|$)",
    ""
);

fn replace(pattern: &Regex, text: &str, with: &str) -> String {
    match pattern.find(text) {
        Some(found) => format!("{}{with}{}", &text[..found.start()], &text[found.end()..]),
        None => text.to_owned(),
    }
}

pub(crate) fn searchable_branch(branch: Option<&str>) -> Option<String> {
    branch
        .filter(|branch| !branch.is_empty())
        .map(|branch| replace(&WORKTREE_PREFIX, branch, ""))
}

/// A link without its scheme and anything past the item.
fn canonical_link(link: &str) -> String {
    let lower = talia_prims::js::to_lower_case(link);
    let bare = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    let bare = bare.split(['?', '#']).next().unwrap_or(bare);
    let bare = bare.trim_end_matches('/');
    match THROUGH_ITEM_ROUTE.find(bare) {
        Some(found) => bare[found.start()..found.end()].to_owned(),
        None => bare.to_owned(),
    }
}

enum ItemQuery {
    Key { kind: Option<ItemKind>, key: String },
    Scoped(String),
    Link(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    PullRequest,
    Issue,
}

/// What a query names when it is a pull request or issue as a whole.
fn item_query(normalized: &str) -> Option<ItemQuery> {
    let query = talia_prims::js::trim(exact_phrase(normalized).unwrap_or(normalized));
    if let Some(found) = NUMBER.find(query) {
        let group = |index: usize| found.group(index).map(|range| &query[range]);
        let kind = group(1).map(|word| match word {
            "issue" => ItemKind::Issue,
            _ => ItemKind::PullRequest,
        });
        let key = group(2)?.to_owned();
        return Some(ItemQuery::Key { kind, key });
    }
    if KEY.find(query).is_some() {
        return Some(ItemQuery::Key {
            kind: Some(ItemKind::Issue),
            key: query.to_owned(),
        });
    }
    let link = LINK.find(query).is_some();
    // "host/owner/repo/issues/7#123" is a link with a fragment.
    if SCOPED.find(query).is_some() && !(link && ITEM_ROUTE.find(query).is_some()) {
        return Some(ItemQuery::Scoped(query.to_owned()));
    }
    link.then(|| ItemQuery::Link(canonical_link(query)))
}

fn names(query: &ItemQuery, key: &str, kind: ItemKind, references: &[String]) -> bool {
    match query {
        ItemQuery::Key {
            kind: wanted,
            key: asked,
        } => asked == key && wanted.unwrap_or(kind) == kind,
        ItemQuery::Scoped(scoped) => references
            .iter()
            .any(|reference| talia_prims::js::to_lower_case(reference) == *scoped),
        ItemQuery::Link(link) => references
            .iter()
            .any(|reference| canonical_link(reference) == *link),
    }
}

/// Whether the thread is linked to the pull request or issue the query names.
fn linked_item(query: &ItemQuery, thread: &Subject) -> bool {
    thread.pull_requests.iter().any(|pull| {
        names(
            query,
            &pull.number.to_string(),
            ItemKind::PullRequest,
            &pull.references,
        )
    }) || thread.issues.iter().any(|issue| {
        let lower = talia_prims::js::to_lower_case(&issue.display_key);
        let key = lower.strip_prefix('#').unwrap_or(&lower);
        let mut references = vec![issue.url.clone()];
        if issue.display_key.starts_with('#') {
            references.push(format!("{}{}", issue.scope, issue.display_key));
        }
        names(query, key, ItemKind::Issue, &references)
    })
}

/// A number is never cut short: ".../pull/2288" is not pull request 22889.
fn not_cut(text: &[u16], end: usize) -> bool {
    js::unit(text, end).is_none_or(|code| !js::is_number(code))
}

fn matches_reference(reference: &str, query: &str, anywhere: bool) -> bool {
    let lower = talia_prims::js::to_lower_case(reference);
    if !anywhere {
        return !reference.is_empty() && lower.starts_with(query);
    }
    let folded = js::units(&lower);
    let asked = js::units(query);
    // A pasted link may go on past the reference.
    js::find(&folded, &asked, 0).is_some_and(|at| not_cut(&folded, at + asked.len()))
        || (query.starts_with(&lower) && not_cut(&asked, folded.len()))
}

struct PreparedQuery {
    field_query: String,
    fields: Query,
    field_has_space: bool,
    item: Option<ItemQuery>,
    reference: String,
    can_match_reference: bool,
    reference_anywhere: bool,
    picked: String,
}

/// A thread search query prepared once, to score every thread with.
pub(crate) struct ThreadQuery(PreparedQuery);

impl ThreadQuery {
    /// `normalized` is [`super::fold::fold_search_query`]'s output.
    pub(crate) fn new(normalized: &str) -> Self {
        let phrase = exact_phrase(normalized);
        // Strip pull request and worktree prefixes to match the stored fields.
        let mut stripped = replace(&PULL_WORD, phrase.unwrap_or(normalized), "");
        stripped = replace(&HASH, &stripped, "");
        stripped = replace(&WORKTREE_PREFIX, &stripped, "");
        stripped = FLAT_PREFIX_IN_QUERY.replace_all(&stripped, "$1");
        let field_query = if phrase.is_none() || stripped.is_empty() {
            stripped
        } else {
            format!("\"{stripped}\"")
        };
        let reference = phrase.unwrap_or(normalized).to_owned();
        let can_match_reference = js::len(&reference) >= REFERENCE_PREFIX_MIN;
        Self(PreparedQuery {
            fields: Query::new(&field_query),
            field_has_space: field_query.contains(' '),
            item: item_query(normalized),
            reference_anywhere: can_match_reference
                && reference.chars().any(|c| js::is_number(u32::from(c))),
            reference,
            can_match_reference,
            picked: picked_query(normalized),
            field_query,
        })
    }
}

/// A subject's fields, each folded when first matched: listed once, they serve
/// every later letter.
pub(crate) fn thread_fields(thread: &Subject) -> Vec<Weighted> {
    let mut fields = vec![Weighted::new(&thread.title, 1.0).mid_word()];
    for pull in &thread.pull_requests {
        fields.push(Weighted::new(format!("#{}", pull.number), 1.0));
        if let Some(title) = pull.title.as_deref().filter(|title| !title.is_empty()) {
            fields.push(Weighted::new(title, 0.5));
        }
    }
    if let Some(branch) = searchable_branch(thread.branch.as_deref()).filter(|b| !b.is_empty()) {
        fields.push(Weighted::new(branch, 0.6));
    }
    for place in [&thread.project_title, &thread.environment_label]
        .into_iter()
        .flatten()
        .filter(|place| !place.is_empty())
    {
        fields.push(Weighted::new(place, 0.25).context());
    }
    fields
}

fn holds(text: &str, query: &Query, typos: bool) -> bool {
    match_fields(query, &[Weighted::new(text, 1.0)], typos).is_some()
}

/// Whether some field explains a match the title does not show: one that holds
/// the whole query, or the words the project and environment do not.
fn explains(query: &PreparedQuery, thread: &Subject, typos: bool) -> bool {
    let mut candidates: Vec<String> = thread
        .pull_requests
        .iter()
        .map(|pull| match pull.title.as_deref() {
            Some(title) if !title.is_empty() => format!("#{} {title}", pull.number),
            _ => format!("#{}", pull.number),
        })
        .collect();
    candidates.extend(searchable_branch(thread.branch.as_deref()));
    candidates.extend(thread.project_title.clone());
    candidates.extend(thread.environment_label.clone());
    let hint = |query: &Query| {
        candidates
            .iter()
            .any(|text| !text.is_empty() && holds(text, query, typos))
    };
    if hint(&query.fields) {
        return true;
    }
    let phrase = exact_phrase(&query.field_query);
    let tokens: Vec<&str> = phrase
        .unwrap_or(&query.field_query)
        .split(' ')
        .filter(|token| !token.is_empty())
        .collect();
    let filler_optional = tokens.iter().any(|token| !is_filler(token));
    let mut in_project = false;
    let mut rest = Vec::new();
    let mut words = 0;
    for token in tokens {
        if filler_optional && is_filler(token) {
            continue;
        }
        words += 1;
        let asked = Query::new(token);
        let present = |place: &Option<String>| {
            place
                .as_deref()
                .is_some_and(|text| !text.is_empty() && holds(text, &asked, typos))
        };
        if present(&thread.project_title) {
            in_project = true;
        } else if !present(&thread.environment_label) {
            rest.push(token);
        }
    }
    if rest.len() == words {
        return false;
    }
    if !rest.is_empty() {
        return hint(&Query::new(&rest.join(" ")));
    }
    in_project
}

/// Scores a thread for a query, or `None` when it does not match. `picks` is
/// off where a pick would show up unexplained, as in an agent's search.
/// `fields` are [`thread_fields`] of the subject, or of one that differs only
/// in what its messages say.
pub(crate) fn score(
    query: &ThreadQuery,
    thread: &Subject,
    fields: &[Weighted],
    now: f64,
    typos: bool,
    picks: bool,
) -> Option<ThreadMatch> {
    let query = &query.0;
    let field_match = match_fields(&query.fields, fields, typos);
    let linked = query
        .item
        .as_ref()
        .is_some_and(|item| linked_item(item, thread));
    let mut by_reference = false;
    let found = if linked {
        FieldsMatch {
            quality: WHOLE_NAME,
            whole_words: true,
            strong: true,
            shows_first: field_match.is_some_and(|found| found.shows_first),
        }
    } else if let Some(found) = field_match {
        found
    } else {
        if !query.can_match_reference {
            return None;
        }
        let referenced = thread
            .id
            .as_deref()
            .into_iter()
            .chain(
                thread
                    .pull_requests
                    .iter()
                    .flat_map(|pull| pull.references.iter().map(String::as_str)),
            )
            .any(|reference| {
                !reference.is_empty()
                    && matches_reference(reference, &query.reference, query.reference_anywhere)
            });
        if !referenced {
            return None;
        }
        by_reference = true;
        FieldsMatch {
            quality: 0.6,
            whole_words: false,
            strong: true,
            shows_first: false,
        }
    };
    // A row whose title shows no match must say why. With several words, one
    // that cannot is a coincidence.
    if !found.shows_first
        && !by_reference
        && !linked
        && query.field_has_space
        && !explains(query, thread, typos)
    {
        return None;
    }
    let pick = if picks {
        active_pick(thread, &query.picked, now)
    } else {
        None
    };
    let used = thread_use(thread, now);
    Some(ThreadMatch {
        score: found.quality * USE_BOOST_LIMIT.min(used),
        used,
        quality: found.quality,
        whole_words: found.whole_words,
        // A thread's whole title never lifts its group over a command of that
        // name.
        strong: found.strong,
        picked_at: pick.map(|pick| pick.at),
        picked_exactly: pick.is_some_and(|pick| pick.query == query.picked),
        linked,
        settled: thread.settled,
    })
}

fn match_class(quality: f64) -> u8 {
    match quality {
        q if q >= WHOLE_NAME => 3,
        q if q >= 0.7 => 2,
        q if q >= 0.4 => 1,
        _ => 0,
    }
}

fn number(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
}

/// Linked threads lead; picks reorder word matches without passing whole-name
/// matches; use reorders equal match classes.
fn compare(left: &ThreadMatch, right: &ThreadMatch) -> std::cmp::Ordering {
    let exact_pick = |m: &ThreadMatch| match m.picked_exactly {
        true => m.picked_at.unwrap_or(0.0),
        false => 0.0,
    };
    let (left_class, right_class) = (match_class(left.quality), match_class(right.quality));
    right
        .linked
        .cmp(&left.linked)
        .then_with(|| right_class.min(2).cmp(&left_class.min(2)))
        .then_with(|| number(exact_pick(right), exact_pick(left)))
        .then_with(|| right_class.cmp(&left_class))
        .then_with(|| {
            number(
                right.picked_at.unwrap_or(0.0),
                left.picked_at.unwrap_or(0.0),
            )
        })
        .then_with(|| right.whole_words.cmp(&left.whole_words))
        .then_with(|| number(right.score, left.score))
        .then_with(|| left.settled.cmp(&right.settled))
        .then_with(|| number(right.used, left.used))
}

/// `rankSearchItems`: the items `score` matches, best first. Typos are tried
/// only when nothing matched at a word start without them.
pub(crate) fn rank<T>(
    items: &[T],
    mut score: impl FnMut(&T, bool) -> Option<ThreadMatch>,
) -> Vec<(usize, ThreadMatch)> {
    let mut pass = |typos: bool| -> Vec<(usize, ThreadMatch)> {
        items
            .iter()
            .enumerate()
            .filter_map(|(at, item)| Some((at, score(item, typos)?)))
            .collect()
    };
    let mut matched = pass(false);
    if !matched.iter().any(|(_, found)| found.strong) {
        matched = pass(true);
    }
    matched.sort_by(|a, b| compare(&a.1, &b.1).then(a.0.cmp(&b.0)));
    matched
}

/// What a message hit is ranked by.
pub(crate) struct MessageRank<'a> {
    pub(crate) from_user: bool,
    pub(crate) quality: f64,
    /// How many of the thread's messages match at this quality.
    pub(crate) hits: usize,
    pub(crate) created_at: Option<&'a str>,
    pub(crate) subject: &'a Subject,
}

/// `rankMessageMatches`: the positions of `matches`, best first.
pub(crate) fn rank_messages(
    matches: &[MessageRank<'_>],
    normalized: &str,
    now: f64,
    picks: bool,
) -> Vec<usize> {
    let picked = picked_query(normalized);
    let scored: Vec<(u8, f64, f64)> = matches
        .iter()
        .map(|hit| {
            let tier = match hit.quality {
                q if q >= 1.0 + PHRASE_BONUS => 2,
                q if q >= PREFIX_QUALITY => 1,
                _ => 0,
            };
            let picked_at = if picks {
                active_pick(hit.subject, &picked, now).map_or(0.0, |pick| pick.at)
            } else {
                0.0
            };
            let source = if hit.from_user {
                USER_MESSAGE_SOURCE_BOOST
            } else {
                1.0
            };
            // A thread that keeps using the word outweighs a passing mention.
            let weight = 1.0 + (1.0 + hit.hits as f64).log2();
            let usage = USE_BOOST_LIMIT.min(thread_use(hit.subject, now));
            (tier, picked_at, weight * usage * source)
        })
        .collect();
    let mut order: Vec<usize> = (0..matches.len()).collect();
    order.sort_by(|&a, &b| {
        let (left, right) = (&matches[a], &matches[b]);
        scored[b]
            .0
            .cmp(&scored[a].0)
            .then_with(|| number(scored[b].1, scored[a].1))
            .then_with(|| number(right.quality, left.quality))
            .then_with(|| number(scored[b].2, scored[a].2))
            .then_with(|| {
                right
                    .created_at
                    .unwrap_or("")
                    .cmp(left.created_at.unwrap_or(""))
            })
    });
    order
}
