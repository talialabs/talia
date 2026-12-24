//! What the command palette lists for a query, in which order: the web app's
//! `filterCommandPaletteGroups` with `rankSearchGroups` and `scoreSearchTerms`, on the server's own
//! port of `paletteSearch.ts`, whose files are compiled here.

use std::collections::HashSet;
use std::sync::Arc;

use serde::Deserialize;

use crate::commits::pulls::Linked;
use crate::shell::ThreadRow;
use crate::time::Millis;

#[path = "../../../../crates/talia-search/src/palette/field.rs"]
#[allow(
    dead_code,
    reason = "the server uses parts of it that a client does not"
)]
mod field;
#[path = "../../../../crates/talia-search/src/palette/fold.rs"]
#[allow(
    dead_code,
    reason = "the server uses parts of it that a client does not"
)]
mod fold;
#[path = "../../../../crates/talia-search/src/palette/message.rs"]
#[allow(
    dead_code,
    reason = "the server uses parts of it that a client does not"
)]
mod message;
#[path = "../../../../crates/talia-search/src/palette/thread.rs"]
#[allow(
    dead_code,
    reason = "the server uses parts of it that a client does not"
)]
mod thread;

/// The threads listed without a query (`RECENT_THREAD_LIMIT`).
pub const RECENT: usize = 12;
/// The threads listed for a query (`PALETTE_THREAD_LIMIT`).
const THREADS: usize = 20;
/// The threads listed for their messages (`PALETTE_MESSAGE_LIMIT`).
const MESSAGES: usize = 10;
/// The rows of another group beside threads that match (`PALETTE_SECONDARY_LIMIT`).
const BESIDE_THREADS: usize = 3;
/// A message holds the query's words together (`isMessagePhraseMatch`).
const PHRASE: f64 = 1.25;
/// A query shorter than this matches a keyword only as a whole word.
const KEYWORD_QUERY_MIN: usize = 4;
const KEYWORD_QUALITY: f64 = 0.65;

/// What a thread has been used for, which lifts it among equal matches.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Used {
    /// When the user last wrote here (`getLatestUserMessageTimestamp`).
    pub activity_at: Option<Millis>,
    pub opens: Option<Opens>,
    /// Only agents have written here and nobody has opened it.
    pub automated: bool,
}

/// `OrchestrationV2ThreadOpens`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Opens {
    pub opened_at: f64,
    #[serde(default)]
    pub scored_at: Option<f64>,
    pub score: f64,
    #[serde(default)]
    pub picks: Vec<Pick>,
}

/// A query that a thread was picked for.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Pick {
    pub query: String,
    pub at: f64,
}

/// When the user last used a thread (`threadRecentUse`).
#[must_use]
pub fn recent_use(thread: &ThreadRow) -> f64 {
    let opened = thread.used.opens.as_ref().map_or(0.0, |one| one.opened_at);
    millis(thread.used.activity_at.unwrap_or(0)).max(opened)
}

/// What a query as picked is stored as (`pickedQuery`).
#[must_use]
pub fn picked_query(query: &str) -> String {
    thread::picked_query(query)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "a time in milliseconds is exact"
)]
fn millis(at: Millis) -> f64 {
    at as f64
}

/// One thing that can be listed.
pub struct Choice<'a> {
    pub by: By<'a>,
    /// Listed last in its group, and its group not lifted by it: the thread that is open.
    pub secondary: bool,
}

/// What a choice is found by.
pub enum By<'a> {
    /// Its name first, then its hidden keywords.
    Words(Vec<String>),
    Thread(&'a ThreadRow),
}

/// A thread whose messages match, as `orchestration.searchThreads` told.
pub struct Hit<'a> {
    pub thread: &'a ThreadRow,
    pub from_user: bool,
    pub quality: f64,
    pub hits: usize,
    pub created_at: Option<&'a str>,
}

/// The groups of the palette, as they are when nothing is typed.
#[derive(Default)]
pub struct Groups<'a> {
    pub actions: Vec<Choice<'a>>,
    /// The choices inside the submenus, each with its submenu's name (`buildNestedSearchItems`).
    pub nested: Vec<Choice<'a>>,
    pub threads: Vec<Choice<'a>>,
    pub projects: Vec<Choice<'a>>,
    pub settings: Vec<Choice<'a>>,
    pub messages: Vec<Hit<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Actions,
    Suggestions,
    Threads,
    Projects,
    Settings,
    /// Messages that hold the query's words together.
    Phrases,
    Messages,
}

impl Kind {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Actions => "Actions",
            Self::Suggestions => "Suggestions",
            Self::Threads => "Threads",
            Self::Projects => "Projects",
            Self::Settings => "Settings",
            Self::Phrases | Self::Messages => "In messages",
        }
    }
}

/// One group as listed: the choices by their place in the list of its kind.
#[derive(Debug, PartialEq, Eq)]
pub struct Section {
    pub kind: Kind,
    /// Lifted above messages because its name is the whole query.
    pub whole_name: bool,
    pub rows: Vec<usize>,
}

impl Section {
    fn new(kind: Kind, whole_name: bool, rows: Vec<usize>) -> Self {
        Self {
            kind,
            whole_name,
            rows,
        }
    }
}

/// How one choice matched.
struct Match {
    found: thread::ThreadMatch,
    /// The quality its group is ordered by, where lower.
    group_quality: Option<f64>,
}

fn class(quality: f64) -> u8 {
    match quality {
        q if q >= field::WHOLE_NAME => 3,
        q if q >= 0.7 => 2,
        q if q >= 0.4 => 1,
        _ => 0,
    }
}

struct Query<'a> {
    normalized: &'a str,
    words: field::Query,
    threads: thread::ThreadQuery,
    /// Under four letters: keywords only as whole words.
    short: bool,
    now: f64,
}

impl<'a> Query<'a> {
    fn new(normalized: &'a str, now: Millis) -> Self {
        let source = fold::exact_phrase(normalized).unwrap_or(normalized);
        let meaningful: Vec<&str> = source
            .split(' ')
            .filter(|word| !word.is_empty() && !field::is_filler(word))
            .collect();
        let letters = |text: &str| text.encode_utf16().count();
        let length = if meaningful.is_empty() {
            letters(source)
        } else {
            meaningful.iter().map(|word| letters(word)).sum::<usize>() + meaningful.len() - 1
        };
        Self {
            normalized,
            words: field::Query::new(normalized),
            threads: thread::ThreadQuery::new(normalized),
            short: length < KEYWORD_QUERY_MIN,
            now: millis(now),
        }
    }

    fn score_terms(&self, terms: &[String], typos: bool) -> Option<Match> {
        let fields: Vec<field::Weighted> = terms
            .iter()
            .enumerate()
            .map(|(at, term)| {
                if at == 0 {
                    return field::Weighted::new(term.clone(), 1.0);
                }
                // An alias typed in full ("pr") is deliberate, above a mere name prefix.
                let weight = if self.short { 0.8 } else { 0.6 };
                field::Weighted::new(term.clone(), weight).keyword(self.short)
            })
            .collect();
        let found = field::match_fields(&self.words, &fields, typos)?;
        Some(Match {
            group_quality: (!found.shows_first).then(|| found.quality.min(KEYWORD_QUALITY)),
            found: thread::ThreadMatch {
                score: found.quality,
                quality: found.quality,
                whole_words: found.quality >= field::WHOLE_WORD,
                strong: found.strong,
                picked_at: None,
                picked_exactly: false,
                linked: false,
                settled: false,
                used: 0.0,
            },
        })
    }

    fn score(&self, choice: &Choice, typos: bool) -> Option<Match> {
        let mut matched = match &choice.by {
            By::Words(terms) => self.score_terms(terms, typos)?,
            By::Thread(row) => Match {
                found: {
                    let subject = subject(row);
                    let fields = thread::thread_fields(&subject);
                    thread::score(&self.threads, &subject, &fields, self.now, typos, true)?
                },
                group_quality: None,
            },
        };
        if choice.secondary {
            matched.group_quality = Some(0.0);
        }
        Some(matched)
    }
}

/// `SEARCHED_PULL_REQUEST_TITLES`: a thread linked to dozens would match almost any word.
const TITLES: usize = 3;

/// `threadSearchPullRequests`: the pull requests a thread is found by.
fn searched_pulls(row: &ThreadRow) -> Vec<thread::PullRequest> {
    let found =
        |number: u64, repository: &str, url: &str, title: Option<String>| thread::PullRequest {
            number: i64::try_from(number).unwrap_or(i64::MAX),
            title,
            references: vec![format!("{repository}#{number}"), url.to_owned()],
        };
    let entry = |one: &Linked| found(one.number, &one.repository, &one.url, None);
    let branch = row.branch_pull.as_ref();
    let mut all: Vec<_> = branch.map(entry).into_iter().collect();
    if row.pulls.is_empty() {
        all.extend(row.linked_pull.as_ref().map(entry));
        return all;
    }
    // The link carries the title, so the same one of the branch would only shadow it. Only the
    // address names the host, and another forge can share the path and the number.
    let host = |address: &str| {
        let address = url::Url::parse(address).ok()?;
        let host = address.host_str()?.to_owned();
        Some((host, address.port()))
    };
    let branch_link = branch.and_then(|branch| {
        let there = host(&branch.url)?;
        row.pulls.iter().position(|link| {
            link.number == branch.number
                && link.repository.to_lowercase() == branch.repository.to_lowercase()
                && host(&link.url).as_ref() == Some(&there)
        })
    });
    if branch_link.is_some() {
        all.clear();
    }
    let updated = |link: &crate::thread_pulls::Link| {
        let said = link.snapshot.as_ref().and_then(|s| s.updated_at.as_deref());
        crate::time::millis(said.unwrap_or(&link.linked_at)).unwrap_or_default()
    };
    let mut newest: Vec<_> = { row.pulls.iter().enumerate() }
        .filter(|(_, link)| link.source != "stack-dismissed")
        .collect();
    newest.sort_by_key(|(_, link)| std::cmp::Reverse(updated(link)));
    all.extend(newest.into_iter().enumerate().map(|(rank, (at, link))| {
        let title = link.snapshot.as_ref().filter(|_| rank < TITLES);
        let title = title.map(|snapshot| snapshot.title.clone());
        let mut one = found(
            link.number,
            &link.repository,
            &link.url,
            title.filter(|title| !title.is_empty()),
        );
        if let Some(branch) = branch.filter(|branch| branch.url != link.url)
            && branch_link == Some(at)
        {
            one.references.push(branch.url.clone());
        }
        one
    }));
    all
}

fn searched_issue(issue: &crate::issues::Link) -> thread::Issue {
    thread::Issue {
        display_key: issue.display_key.clone(),
        scope: issue.scope.clone(),
        url: issue.url.clone(),
    }
}

/// "#12 Title", as a row names a pull request.
fn pull_name(pull: &thread::PullRequest) -> String {
    match &pull.title {
        Some(title) => format!("#{} {title}", pull.number),
        None => format!("#{}", pull.number),
    }
}

/// `linkedItemHint`: the linked pull request or issue the whole of what is typed names.
fn linked_hint(
    normalized: &str,
    row: &ThreadRow,
    subject: &thread::Subject,
    now: f64,
) -> Option<String> {
    let query = thread::ThreadQuery::new(normalized);
    // Which of them it names is what the ranking says of a thread that has only that one.
    let named = |only: thread::Subject| {
        let fields = thread::thread_fields(&only);
        thread::score(&query, &only, &fields, now, false, false).is_some_and(|found| found.linked)
    };
    let with = |pull_requests, issues| thread::Subject {
        pull_requests,
        issues,
        ..thread::Subject::default()
    };
    let mut pulls = subject.pull_requests.iter();
    if let Some(pull) = pulls.find(|pull| named(with(vec![(*pull).clone()], Vec::new()))) {
        return Some(format!("PR: {}", pull_name(pull)));
    }
    let mut issues = subject.issues.iter().zip(row.issues.iter());
    let (_, issue) = issues.find(|(one, _)| named(with(Vec::new(), vec![(*one).clone()])))?;
    let said = format!("{} {}", issue.display_key, issue.title);
    Some(format!("Issue: {}", said.trim_end()))
}

/// Why `row` is listed for what is typed, where its title shows nothing of it: "PR: …" or
/// "Issue: …" where that is what was typed, else (`matchHint`) "PR: …", "Branch: …",
/// "Project: …" or "Environment: …".
#[must_use]
pub fn hint(typed: &str, row: &ThreadRow) -> Option<String> {
    let (_, normalized) = normalize(typed);
    let subject = subject(row);
    let asked = field::Query::new(&normalized);
    let fields = thread::thread_fields(&subject);
    let found = field::match_fields(&asked, &fields, true);
    if found.as_ref().is_some_and(|found| found.shows_first) {
        return None;
    }
    // Any time does: it decides only the order.
    if let Some(said) = linked_hint(&normalized, row, &subject, 0.0) {
        return Some(said);
    }
    // Listed though no field holds it: its id or a link was typed.
    if found.is_none() {
        return Some(format!("ID or link: {normalized}"));
    }
    let branch = thread::searchable_branch(subject.branch.as_deref());
    let pulls: Vec<String> = subject.pull_requests.iter().map(pull_name).collect();
    let mut places: Vec<(&str, Option<&str>)> =
        { pulls.iter().map(|name| ("PR", Some(name.as_str()))) }.collect();
    let after = places.len();
    places.extend([
        ("Branch", branch.as_deref()),
        ("Project", subject.project_title.as_deref()),
        ("Environment", subject.environment_label.as_deref()),
    ]);
    let holds = |text: Option<&str>, query: &field::Query| {
        text.is_some_and(|text| {
            let field = [field::Weighted::new(text, 1.0)];
            !text.is_empty() && field::match_fields(query, &field, true).is_some()
        })
    };
    let said = |query: &field::Query| {
        let mut all = places.iter();
        let (label, text) = all.find(|(_, text)| holds(*text, query))?;
        Some(format!("{label}: {}", text.unwrap_or_default()))
    };
    if let Some(said) = said(&asked) {
        return Some(said);
    }
    // Past the words the project or environment holds, the first that holds the rest.
    let typed = normalized.split_whitespace();
    let words: Vec<&str> = typed
        .clone()
        .filter(|word| !field::is_filler(word))
        .collect();
    let words = if words.is_empty() {
        typed.collect()
    } else {
        words
    };
    let rest: Vec<&str> = { words.iter().copied() }
        .filter(|word| {
            let query = field::Query::new(word);
            !holds(places[after + 1].1, &query) && !holds(places[after + 2].1, &query)
        })
        .collect();
    if rest.len() == words.len() {
        return None;
    }
    if !rest.is_empty() {
        return said(&field::Query::new(&rest.join(" ")));
    }
    let project = subject.project_title.as_deref()?;
    Some(format!("Project: {project}"))
}

fn subject(row: &ThreadRow) -> thread::Subject {
    thread::Subject {
        id: Some(row.id.clone()),
        title: row.title.clone(),
        branch: row.branch.clone(),
        project_title: (!row.project.is_empty()).then(|| row.project.clone()),
        environment_label: row.server_name.clone(),
        pull_requests: searched_pulls(row),
        issues: { row.issues.iter().map(searched_issue) }.collect(),
        activity_at: row.used.activity_at.map(millis),
        opens: row.used.opens.as_ref().map(|opens| thread::Opens {
            opened_at: opens.opened_at,
            scored_at: opens.scored_at,
            score: opens.score,
            picks: { opens.picks.iter() }
                .map(|pick| thread::Pick {
                    query: pick.query.clone(),
                    at: pick.at,
                })
                .collect(),
        }),
        untouched_automated: row.used.automated,
        settled: row.settled,
        pinned: row.pinned,
    }
}

/// How many threads a mention offers (`COMPOSER_THREAD_RESULT_LIMIT`).
const MENTIONED: usize = 5;

/// The machines `@` offers (`matchComposerEnvironmentItems`): the paired ones, then those the
/// server only links, without `own`, whose names hold what is typed. Each is an id and a name.
#[must_use]
pub fn machines_named<'a>(
    typed: &str,
    own: &str,
    paired: &'a [(String, String)],
    linked: &'a [(String, String)],
) -> Vec<(&'a str, &'a str)> {
    let query = fold::fold_search_query(typed);
    if query.is_empty() {
        return Vec::new();
    }
    let only_linked = linked
        .iter()
        .filter(|(id, _)| !paired.iter().any(|(known, _)| known == id));
    (paired.iter().chain(only_linked))
        .filter(|(id, name)| id != own && fold::fold_search_query(name).contains(&query))
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect()
}

/// The threads that a mention in the message of `open` offers for `typed`, the best first
/// (`matchComposerThreadItems`): this server's, and those of the linked machines, each with its
/// environment. Picks do not count here. `recent` lists the newest without words, as `#` does;
/// `@` alone is for files.
#[must_use]
pub fn mentioned<'a>(
    typed: &str,
    now: Millis,
    threads: &'a [Arc<ThreadRow>],
    linked: &[(&'a str, &'a [Arc<ThreadRow>])],
    open: &str,
    recent: bool,
) -> Vec<(Option<&'a str>, &'a ThreadRow)> {
    let query = fold::fold_search_query(typed);
    if query.is_empty() && !recent {
        return Vec::new();
    }
    let there = linked.iter().flat_map(|(environment, threads)| {
        let threads = threads.iter().map(AsRef::as_ref);
        threads.map(|row: &ThreadRow| (Some(*environment), row))
    });
    let here = threads.iter().map(|row| (None, row.as_ref()));
    let offered = here.chain(there).filter(|(environment, row)| {
        let here = environment.is_none();
        // Closing an unused side chat deletes it, so only one with a message is offered.
        let own_side_chat = here
            && row.kin.side_chat
            && row.kin.parent.as_deref() == Some(open)
            && row.used.activity_at.is_some();
        let departed = row
            .handoff
            .as_ref()
            .is_some_and(|it| it.state == "departed");
        // A moved thread has the same id on the machine it is on now.
        !(here && row.id == open) && !departed && !row.delegated && (row.listed || own_side_chat)
    });
    let mut offered: Vec<(Option<&str>, &ThreadRow)> = offered.collect();
    if query.is_empty() {
        offered.sort_by(|(_, a), (_, b)| b.marks.updated.cmp(&a.marks.updated));
    } else {
        let query = thread::ThreadQuery::new(&query);
        let ranked = thread::rank(&offered, |(_, row), typos| {
            let subject = subject(row);
            let fields = thread::thread_fields(&subject);
            thread::score(&query, &subject, &fields, millis(now), typos, false)
        });
        offered = ranked.into_iter().map(|(at, _)| offered[at]).collect();
    }
    offered.truncate(MENTIONED);
    offered
}

/// The places in `rows` of the threads that the words find, the best first, as the thread list's
/// search ranks them (`searchThreadList`): by title, branch, project, machine and pull request,
/// with a slip in a word forgiven where nothing else matches. Picks do not count, so that no row
/// stands higher without a reason to see.
pub(crate) fn searched(rows: &[Arc<ThreadRow>], typed: &str, now: Millis) -> Vec<usize> {
    let query = fold::fold_search_query(typed);
    if query.is_empty() {
        return Vec::new();
    }
    let query = thread::ThreadQuery::new(&query);
    let ranked = thread::rank(rows, |row, typos| {
        let subject = subject(row);
        let fields = thread::thread_fields(&subject);
        thread::score(&query, &subject, &fields, millis(now), typos, false)
    });
    ranked.into_iter().map(|(at, _)| at).collect()
}

/// The places of `matches`, best first (`compareSearchGroupMatches`, then the order given).
fn ordered(matches: &[(usize, Match)]) -> Vec<usize> {
    let ranked = thread::rank(matches, |(_, one), _| {
        let found = &one.found;
        Some(thread::ThreadMatch { ..*found })
    });
    ranked.into_iter().map(|(at, _)| at).collect()
}

struct Matched {
    kind: Kind,
    /// Best first.
    entries: Vec<(usize, Match)>,
}

/// `rankSearchGroups`: the groups with a match, the best first. Typos are tried only when nothing
/// matched at a word start without them.
fn rank_groups(query: &Query, groups: &[(Kind, &[Choice], usize)]) -> Vec<Matched> {
    let pass = |typos: bool| -> (bool, Vec<(u8, Matched)>) {
        let mut strong = false;
        let mut matched = Vec::new();
        for (kind, choices, limit) in groups {
            let entries: Vec<(usize, Match)> = choices
                .iter()
                .enumerate()
                .filter_map(|(at, choice)| Some((at, query.score(choice, typos)?)))
                .collect();
            strong |= entries.iter().any(|(_, one)| one.found.strong);
            let best = entries
                .iter()
                .map(|(_, one)| class(one.group_quality.unwrap_or(one.found.quality)))
                .max();
            let Some(best) = best else { continue };
            let order = ordered(&entries);
            let mut entries: Vec<Option<(usize, Match)>> = entries.into_iter().map(Some).collect();
            let entries = { order.into_iter().take(*limit) }
                .filter_map(|at| entries[at].take())
                .collect();
            matched.push((
                best,
                Matched {
                    kind: *kind,
                    entries,
                },
            ));
        }
        (strong, matched)
    };
    let (strong, mut matched) = pass(false);
    if !strong {
        matched = pass(true).1;
    }
    matched.sort_by_key(|(best, _)| std::cmp::Reverse(*best));
    matched.into_iter().map(|(_, group)| group).collect()
}

/// The message hits to list, best first, without those whose title says as much
/// (`rankMessageMatches` with `withoutTitleMatches`).
fn messages(query: &Query, hits: &[Hit]) -> Vec<usize> {
    let subjects: Vec<thread::Subject> = hits.iter().map(|hit| subject(hit.thread)).collect();
    let ranks: Vec<thread::MessageRank> = hits
        .iter()
        .zip(&subjects)
        .map(|(hit, subject)| thread::MessageRank {
            from_user: hit.from_user,
            quality: hit.quality,
            hits: hit.hits,
            created_at: hit.created_at,
            subject,
        })
        .collect();
    thread::rank_messages(&ranks, query.normalized, query.now, true)
        .into_iter()
        .filter(|&at| {
            let fields = thread::thread_fields(&subjects[at]);
            let title = thread::score(
                &query.threads,
                &subjects[at],
                &fields,
                query.now,
                false,
                false,
            );
            title
                .is_none_or(|title| hits[at].quality >= PHRASE && title.quality < field::WHOLE_NAME)
        })
        .take(MESSAGES)
        .collect()
}

/// The text as the web app's searches compare it.
pub(crate) fn folded(text: &str) -> String {
    fold::fold_search_query(text)
}

/// Whether the query asks for actions only, and the query as it is matched.
#[must_use]
pub fn normalize(typed: &str) -> (bool, String) {
    let actions_only = typed.starts_with('>');
    let query = typed.strip_prefix('>').unwrap_or(typed);
    (actions_only, fold::fold_search_query(query))
}

/// The groups for what is typed on the first page. Without a query the palette shows what it has as
/// it is, and this lists nothing, except for `>`.
#[must_use]
pub fn search(typed: &str, now: Millis, groups: &Groups) -> Vec<Section> {
    let (actions_only, normalized) = normalize(typed);
    if normalized.is_empty() {
        // `>` alone lists the actions as they are.
        let all = (0..groups.actions.len()).collect();
        return Vec::from_iter(actions_only.then(|| Section::new(Kind::Actions, false, all)));
    }
    let query = Query::new(&normalized, now);
    let everything = !actions_only;
    let found = if everything {
        messages(&query, &groups.messages)
    } else {
        Vec::new()
    };
    let is_phrase = |at: &usize| groups.messages[*at].quality >= PHRASE;
    let phrases: HashSet<&str> = found
        .iter()
        .filter(|at| is_phrase(at))
        .map(|&at| groups.messages[at].thread.id.as_str())
        .collect();
    let thread_of = |at: usize| match groups.threads[at].by {
        By::Thread(row) => Some(row.id.as_str()),
        By::Words(_) => None,
    };

    let all = usize::MAX;
    let mut searched: Vec<(Kind, &[Choice], usize)> = vec![(Kind::Actions, &groups.actions, all)];
    if everything {
        let secondary = groups.threads.iter().filter(|one| one.secondary).count();
        searched.extend([
            (Kind::Suggestions, groups.nested.as_slice(), all),
            (
                Kind::Threads,
                groups.threads.as_slice(),
                THREADS + secondary + phrases.len(),
            ),
            (Kind::Projects, groups.projects.as_slice(), all),
            (Kind::Settings, groups.settings.as_slice(), all),
        ]);
    }
    let ranked = rank_groups(&query, &searched);
    let threads_match = ranked.iter().any(|group| group.kind == Kind::Threads);

    let mut whole_names = Vec::new();
    let mut rest = Vec::new();
    let mut listed_threads: HashSet<&str> = HashSet::new();
    for group in ranked {
        let choices: &[Choice] = searched
            .iter()
            .find(|(kind, ..)| *kind == group.kind)
            .map_or(&[], |(_, choices, _)| choices);
        let limit = match group.kind {
            Kind::Threads => THREADS,
            Kind::Suggestions => BESIDE_THREADS,
            _ if everything && threads_match => BESIDE_THREADS,
            _ => all,
        };
        let mut entries: Vec<&(usize, Match)> = group.entries.iter().collect();
        // Secondary ones stay below the rest; the sort is stable, so the score's order holds.
        entries.sort_by_key(|(at, _)| choices[*at].secondary);
        let mut exact = Vec::new();
        let mut others = Vec::new();
        for (at, one) in entries {
            if exact.len() + others.len() >= limit {
                break;
            }
            let thread = (group.kind == Kind::Threads)
                .then(|| thread_of(*at))
                .flatten();
            let whole_name = !choices[*at].secondary
                && !phrases.is_empty()
                && one.found.quality >= field::WHOLE_NAME;
            if !whole_name && thread.is_some_and(|id| phrases.contains(id)) {
                continue;
            }
            listed_threads.extend(thread);
            if whole_name {
                exact.push(*at);
            } else {
                others.push(*at);
            }
        }
        if !exact.is_empty() {
            whole_names.push(Section::new(group.kind, true, exact));
        }
        if !others.is_empty() {
            rest.push(Section::new(group.kind, false, others));
        }
    }

    let (phrase_rows, other_rows): (Vec<usize>, Vec<usize>) = found
        .iter()
        .copied()
        .filter(|&at| !listed_threads.contains(groups.messages[at].thread.id.as_str()))
        .partition(is_phrase);
    let mut sections = whole_names;
    if !phrase_rows.is_empty() {
        sections.push(Section::new(Kind::Phrases, false, phrase_rows));
    }
    sections.append(&mut rest);
    if !other_rows.is_empty() {
        sections.push(Section::new(Kind::Messages, false, other_rows));
    }
    sections
}

/// What a submenu's choices are for what is typed in it, the best first; none when nothing matches.
#[must_use]
pub fn search_within(typed: &str, now: Millis, choices: &[Choice]) -> Vec<usize> {
    let (actions_only, normalized) = normalize(typed);
    if actions_only {
        return Vec::new();
    }
    if normalized.is_empty() {
        return (0..choices.len()).collect();
    }
    let query = Query::new(&normalized, now);
    let ranked = rank_groups(&query, &[(Kind::Projects, choices, usize::MAX)]);
    let entries = ranked.into_iter().flat_map(|group| group.entries);
    entries.map(|(at, _)| at).collect()
}

/// The part of a project's folder that is searched: without a home directory, so that a user's name
/// does not match every project (`projectSearchPathTerm`).
#[must_use]
pub fn path_term(root: &str) -> String {
    let normalized = root.replace('\\', "/");
    let mut rest = normalized.trim_end_matches('/');
    let mut bytes = rest.bytes();
    if bytes.next().is_some_and(|b| b.is_ascii_alphabetic()) && bytes.next() == Some(b':') {
        rest = &rest[2..];
    }
    let segments: Vec<&str> = rest.split('/').filter(|one| !one.is_empty()).collect();
    let lower: Vec<String> = segments.iter().map(|one| one.to_lowercase()).collect();
    let is = |at: usize, name: &str| lower.get(at).is_some_and(|one| one == name);
    let start = if is(0, "users") || is(0, "home") {
        2
    } else if is(0, "root") {
        1
    } else if is(0, "var") && is(1, "home") {
        3
    } else if is(0, "mnt") && lower.get(1).is_some_and(|one| one.len() == 1) && is(2, "users") {
        4
    } else {
        0
    };
    segments[start.min(segments.len())..].join("/")
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::shell::ThreadState;

    /// What the web app's own code lists for these choices (`tests/upstream/palette.mjs`).
    const EXPECTED: &str = include_str!("../tests/upstream/expected/palette.json");

    fn texts(value: &Value) -> Vec<String> {
        let all = value.as_array().expect("a list").iter();
        all.map(|one| one.as_str().expect("a text").to_owned())
            .collect()
    }

    fn list(value: &Value) -> &[Value] {
        value.as_array().expect("a list")
    }

    fn text(value: &Value) -> &str {
        value.as_str().expect("a text")
    }

    #[allow(clippy::cast_possible_truncation, reason = "whole milliseconds")]
    fn at(value: &Value) -> Millis {
        value.as_f64().expect("a time") as Millis
    }

    /// The machines a mention offers (`tests/upstream/mentions.mjs`).
    #[test]
    fn a_mention_offers_the_machines_the_web_app_does() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/mentions.json"))
                .expect("the file the script writes");
        let named = |value: &Value| -> Vec<(String, String)> {
            { list(value).iter() }
                .map(|one| (text(&one[0]).to_owned(), text(&one[1]).to_owned()))
                .collect()
        };
        let paired = named(&expected["paired"]);
        let linked = crate::handoff::names(&expected["links"]);
        for case in list(&expected["machines"]) {
            let found = machines_named(text(&case["query"]), "here", &paired, &linked);
            let ids: Vec<&str> = found.iter().map(|(id, _)| *id).collect();
            assert_eq!(ids, texts(&case["ids"]), "{case}");
            let names: Vec<&str> = found.iter().map(|(_, name)| *name).collect();
            assert_eq!(names, texts(&case["labels"]), "{case}");
        }
        assert!(list(&expected["machines"]).len() > 8);
    }

    /// The threads a mention offers (`tests/upstream/mentions.mjs`).
    #[test]
    fn a_mention_offers_the_threads_the_web_app_does() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/mentions.json"))
                .expect("the file the script writes");
        let now = at(&expected["now"]);
        let threads: Vec<Arc<ThreadRow>> = list(&expected["threads"])
            .iter()
            .map(|one| {
                let hours = one["hours"].as_i64().expect("hours");
                let mut row = ThreadRow::sample(
                    text(&one["id"]),
                    text(&one["title"]),
                    "Lighthouse",
                    ThreadState::Idle,
                    0,
                );
                row.marks.updated = format!("{:05}", 10_000 - hours);
                row.branch = one["branch"].as_str().map(str::to_owned);
                row.settled = one["settled"] == true;
                row.delegated = one["delegated"] == true;
                row.kin.side_chat = one["side"].is_string();
                row.kin.parent = one["side"].as_str().map(str::to_owned);
                row.listed = one["relation"].is_null() && !row.kin.side_chat;
                row.handoff = (one["departed"] == true).then(|| {
                    Arc::new(crate::handoff::Handoff {
                        state: "departed".to_owned(),
                        ..Default::default()
                    })
                });
                row.used.activity_at =
                    (one["wrote"] == true || !row.kin.side_chat).then(|| now - hours * 3_600_000);
                Arc::new(row)
            })
            .collect();
        for case in list(&expected["cases"]) {
            let found = mentioned(
                text(&case["query"]),
                now,
                &threads,
                &[],
                "open",
                case["recent"] == true,
            );
            let ids: Vec<&str> = found.iter().map(|(_, row)| row.id.as_str()).collect();
            assert_eq!(ids, texts(&case["ids"]), "{case}");
        }
        assert!(list(&expected["cases"]).len() > 20);
    }

    fn row(thread: &Value) -> ThreadRow {
        let mut row = ThreadRow::sample(
            text(&thread["id"]),
            text(&thread["title"]),
            text(&thread["project"]),
            ThreadState::Idle,
            0,
        );
        row.branch = thread["branch"].as_str().map(str::to_owned);
        row.pinned = thread["pinned"] == true;
        row.settled = thread["settled"] == true;
        row.used = Used {
            activity_at: Some(at(&thread["activityAt"])),
            opens: (!thread["opens"].is_null())
                .then(|| Opens::deserialize(&thread["opens"]).expect("opens")),
            automated: thread["automated"] == true,
        };
        row
    }

    #[test]
    fn a_thread_says_why_it_is_listed_where_its_title_shows_nothing_of_it() {
        let mut thread =
            ThreadRow::sample("t1", "Rework the pier", "Harbour", ThreadState::Idle, 0);
        thread.branch = Some("t3/fix-lantern".to_owned());
        let why = |typed| hint(typed, &thread);
        assert_eq!(why("lantern").as_deref(), Some("Branch: fix-lantern"));
        assert_eq!(why("harbour").as_deref(), Some("Project: Harbour"));
        assert_eq!(
            why("harbour lantern").as_deref(),
            Some("Branch: fix-lantern")
        );
        assert_eq!(why("pier"), None);
    }

    #[test]
    fn a_thread_is_found_by_its_linked_pull_request_or_issue() {
        let mut thread =
            ThreadRow::sample("t1", "Rework the pier", "Harbour", ThreadState::Idle, 0);
        thread.pulls = Arc::new(vec![crate::thread_pulls::Link {
            repository: "acme/pier".to_owned(),
            number: 12,
            url: "https://github.com/acme/pier/pull/12".to_owned(),
            linked_at: "2026-01-01T00:00:00.000Z".to_owned(),
            snapshot: Some(crate::thread_pulls::Snapshot {
                title: "Light the lantern".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        }]);
        thread.issues = Arc::new(vec![crate::issues::Link {
            display_key: "ENG-7".to_owned(),
            title: "Tide tables".to_owned(),
            url: "https://linear.app/acme/issue/ENG-7".to_owned(),
            ..Default::default()
        }]);
        let mut branched = ThreadRow::sample("t2", "Paint it", "Harbour", ThreadState::Idle, 0);
        branched.branch_pull = Some(Linked {
            repository: "acme/pier".to_owned(),
            number: 30,
            url: "https://github.com/acme/pier/pull/30".to_owned(),
        });
        let rows = [&thread, &branched];
        let listed = |typed: &str| {
            let choices: Vec<Choice> = { rows.iter() }
                .map(|row| Choice {
                    by: By::Thread(row),
                    secondary: false,
                })
                .collect();
            search_within(typed, 0, &choices)
        };
        let pull = Some("PR: #12 Light the lantern".to_owned());
        for typed in [
            "#12",
            "lantern",
            "acme/pier#12",
            "https://github.com/acme/pier/pull/12/files",
        ] {
            assert_eq!(listed(typed), [0], "{typed}");
            assert_eq!(hint(typed, &thread), pull, "{typed}");
        }
        for typed in ["eng-7", "https://linear.app/acme/issue/ENG-7"] {
            assert_eq!(listed(typed), [0], "{typed}");
            let why = hint(typed, &thread);
            assert_eq!(why.as_deref(), Some("Issue: ENG-7 Tide tables"), "{typed}");
        }
        assert_eq!(listed("pr 30"), [1]);
        assert_eq!(hint("pr 30", &branched).as_deref(), Some("PR: #30"));
    }

    fn words<'a>(choices: &Value) -> Vec<Choice<'a>> {
        let choice = |one: &Value| Choice {
            by: By::Words(texts(&one["terms"])),
            secondary: false,
        };
        list(choices).iter().map(choice).collect()
    }

    fn ids(choices: &Value) -> Vec<String> {
        list(choices)
            .iter()
            .map(|one| text(&one["id"]).to_owned())
            .collect()
    }

    #[test]
    fn a_query_lists_what_the_web_app_lists_in_its_order() {
        let expected: Value = serde_json::from_str(EXPECTED).expect("the recording");
        let now = at(&expected["now"]);
        let rows: Vec<ThreadRow> = list(&expected["threads"]).iter().map(row).collect();
        let thread = |id: &Value| {
            { rows.iter().find(|row| row.id == text(id)) }.expect("a thread of the list")
        };
        let projects = list(&expected["projects"])
            .iter()
            .map(|one| {
                let title = text(&one["title"]).to_owned();
                let mut terms = vec![title.clone(), title];
                terms.extend(Some(path_term(text(&one["root"]))).filter(|path| !path.is_empty()));
                Choice {
                    by: By::Words(terms),
                    secondary: false,
                }
            })
            .collect();
        let threads = list(&expected["threads"])
            .iter()
            .zip(&rows)
            .map(|(one, row)| Choice {
                by: By::Thread(row),
                secondary: one["secondary"] == true,
            })
            .collect();
        let mut groups = Groups {
            actions: words(&expected["actions"]),
            nested: words(&expected["nested"]),
            threads,
            projects,
            settings: words(&expected["settings"]),
            messages: Vec::new(),
        };
        let hits = || {
            list(&expected["hits"])
                .iter()
                .map(|hit| Hit {
                    thread: thread(&hit["thread"]),
                    from_user: hit["source"] == "user",
                    quality: hit["quality"].as_f64().expect("a quality"),
                    hits: usize::try_from(hit["hits"].as_u64().expect("hits")).expect("few"),
                    created_at: None,
                })
                .collect::<Vec<_>>()
        };
        let names = |kind: Kind| match kind {
            Kind::Actions => ids(&expected["actions"]),
            Kind::Suggestions => ids(&expected["nested"]),
            Kind::Threads => ids(&expected["threads"]),
            Kind::Projects => ids(&expected["projects"]),
            Kind::Settings => ids(&expected["settings"]),
            Kind::Phrases | Kind::Messages => list(&expected["hits"])
                .iter()
                .map(|hit| text(&hit["thread"]).to_owned())
                .collect(),
        };
        let value = |section: &Section| {
            let name = match section.kind {
                Kind::Actions => "actions",
                Kind::Suggestions => "nested-search",
                Kind::Threads => "threads-search",
                Kind::Projects => "projects-search",
                Kind::Settings => "settings-search",
                Kind::Phrases => "threads-message-phrases",
                Kind::Messages => "threads-messages",
            };
            let exact = if section.whole_name { "-exact" } else { "" };
            format!("{name}{exact}")
        };
        let mut wrong = Vec::new();
        for case in list(&expected["cases"]) {
            let query = text(&case["query"]);
            groups.messages = if case["messages"] == true {
                hits()
            } else {
                Vec::new()
            };
            let listed: Vec<(String, Vec<String>)> = search(query, now, &groups)
                .iter()
                .map(|section| {
                    let ids = names(section.kind);
                    let rows = section.rows.iter().map(|&row| ids[row].clone()).collect();
                    (value(section), rows)
                })
                .collect();
            let want: Vec<(String, Vec<String>)> = list(&case["groups"])
                .iter()
                .map(|group| (text(&group[0]).to_owned(), texts(&group[1])))
                .collect();
            if listed != want {
                wrong.push(format!("{query:?}\n  web  {want:?}\n  here {listed:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_folder_is_searched_without_its_home() {
        let expected: Value = serde_json::from_str(EXPECTED).expect("the recording");
        for pair in list(&expected["paths"]) {
            assert_eq!(
                path_term(text(&pair[0])),
                text(&pair[1]),
                "{}",
                text(&pair[0])
            );
        }
    }
}
