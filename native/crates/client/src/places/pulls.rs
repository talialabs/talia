//! The pull requests `#` offers, in the web app's order (`composerPullRequestMatches.ts` as
//! `useComposerMenuItems.ts` calls it), and the chip a chosen one becomes
//! (`buildPullRequestReferenceContext`).

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, Script};
use serde_json::{Value, json};

use crate::Call;
use crate::commits::pulls::DETAIL;
use crate::forks::aside;
use crate::pull_list::{self, Entry, LIST, Listing};
use crate::pull_query::holds_words;
use crate::pullwork::{self, Subject};
use crate::review::Record;
use crate::thread_pulls::{self, Link, identity::Identity, url};
use crate::time::millis;

/// How many rows the list holds.
const MOST: usize = 12;
/// How many of the project's pull requests one request asks for.
const ASKED: u32 = 99;

/// How the project's forge names its repository; none where its pull requests cannot be listed.
#[must_use]
pub fn repository(identity: &Identity) -> Option<String> {
    crate::links::selector(identity)
}

/// Whether the words are a number, or nothing: the recent ones are searched here then, and the
/// forge is not asked.
#[must_use]
pub fn is_number(query: &str) -> bool {
    query.bytes().all(|byte| byte.is_ascii_digit())
}

/// The words the forge is asked to search for.
#[must_use]
pub fn words(query: &str) -> Option<&str> {
    (!is_number(query)).then_some(query)
}

/// The request for the project's pull requests.
#[must_use]
pub fn list(project: &str, words: Option<&str>) -> Call {
    let mut payload = json!({"state": "all", "projectId": project, "limit": ASKED});
    if let Some(words) = words {
        payload["query"] = json!(words);
    }
    Call::read(LIST, payload)
}

/// The request for the one of a number that is not among the recent ones.
#[must_use]
pub fn detail(project: &str, repository: &str, number: u64) -> Call {
    let payload = json!({"projectId": project, "repository": repository, "number": number});
    Call::read(DETAIL, payload)
}

/// The number the words ask for.
#[must_use]
pub fn number(query: &str) -> Option<u64> {
    // As large as a number of the web app stays exact.
    let number = is_number(query).then(|| query.parse::<u64>().ok())??;
    (number > 0 && number < (1 << 53)).then_some(number)
}

/// Whether the recent ones hold the number already.
#[must_use]
pub fn holds(listing: &Listing, project: &str, repository: &str, number: u64) -> bool {
    let mut entries = listing.entries.iter();
    entries.any(|entry| of(entry, project, repository) && entry.number == number)
}

fn of(entry: &Entry, project: &str, repository: &str) -> bool {
    entry.project_id == project && same(&entry.repository, repository)
}

/// Two names of a repository, as the web app compares them.
#[must_use]
pub fn same(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

/// The answer of [`detail`] as a row of the list.
#[must_use]
pub fn detailed(answer: &Value) -> Option<Entry> {
    let text = |key: &str| answer[key].as_str().unwrap_or_default().to_owned();
    let url = text("url");
    let host = ::url::Url::parse(&url).ok();
    let host = host.as_ref().and_then(::url::Url::host_str);
    Some(Entry {
        project_id: text("projectId"),
        host: host.unwrap_or("unknown").to_lowercase(),
        repository: text("repository"),
        number: answer["number"].as_u64()?,
        title: text("title"),
        head_branch: text("headBranch"),
        base_branch: text("baseBranch"),
        state: text("state"),
        is_draft: answer["isDraft"] == json!(true),
        updated_at: text("updatedAt"),
        url,
        ..Entry::default()
    })
}

/// The thread's own linked pull requests that the host has said something of.
#[must_use]
pub fn linked(links: &[Link], project: &str) -> Vec<Entry> {
    let known = thread_pulls::visible(links).filter_map(|link| {
        let snapshot = link.snapshot.as_ref()?;
        Some(Entry {
            project_id: project.to_owned(),
            host: link.host.clone(),
            repository: link.repository.clone(),
            number: link.number,
            url: link.url.clone(),
            title: snapshot.title.clone(),
            head_branch: snapshot.head_branch.clone(),
            base_branch: snapshot.base_branch.clone(),
            state: snapshot.state.clone(),
            is_draft: snapshot.is_draft,
            updated_at: { snapshot.updated_at.clone() }.unwrap_or_else(|| link.linked_at.clone()),
            ..Entry::default()
        })
    });
    known.collect()
}

fn key(entry: &Entry) -> url::Key {
    url::key(
        &entry.host,
        &entry.repository,
        entry.number,
        Some(&entry.url),
    )
}

/// Which the list is of.
#[derive(Clone, Copy, Debug)]
pub struct Of<'a> {
    pub project: &'a str,
    pub repository: &'a str,
    pub query: &'a str,
}

/// The pull requests the list shows, from the project's recent or searched ones, the one looked
/// up by its number, and the thread's linked ones.
#[must_use]
pub fn matching(
    listing: Option<&Listing>,
    exact: Option<&Entry>,
    linked: &[Entry],
    of_what: Of<'_>,
) -> Vec<Entry> {
    let Of {
        project,
        repository,
        query,
    } = of_what;
    let listed: &[Entry] = listing.map_or(&[], |listing| &listing.entries);
    let found = if is_number(query) {
        let asked = query.parse::<u64>().ok();
        let is_exact = |entry: &Entry| Some(entry.number) == asked;
        let fits = |entry: &Entry| is_exact(entry) || entry.number.to_string().contains(query);
        let linked: Vec<&Entry> = linked.iter().filter(|entry| fits(entry)).collect();
        let linked_keys: Vec<url::Key> = linked.iter().map(|entry| key(entry)).collect();
        let exact = exact.filter(|entry| Some(entry.number) == number(query));
        let here = exact.into_iter().chain(listed);
        let here = here.filter(|entry| of(entry, project, repository) && fits(entry));
        let mut found = once(here.chain(linked.iter().copied()));
        let updated = |entry: &Entry| millis(&entry.updated_at).unwrap_or_default();
        found.sort_by_key(|entry| {
            let linked = linked_keys.contains(&key(entry));
            std::cmp::Reverse((is_exact(entry), linked, updated(entry)))
        });
        found
    } else {
        let on_host = |entry: &Entry| {
            let mut providers = listing.iter().flat_map(|listing| &listing.providers);
            let provider = providers.find(|provider| provider.host == entry.host);
            provider.is_some_and(|provider| provider.searches_on_host)
        };
        // Matched and ranked without accents; the rows shown are the ones that came.
        let needle = fold(query);
        let mut ranked: Vec<Entry> = listed
            .iter()
            .filter(|entry| of(entry, project, repository))
            .map(folded)
            .filter(|entry| on_host(entry) || entry.holds(&needle))
            .collect();
        pull_list::rank(&mut ranked, &needle);
        let matches: Vec<Entry> = ranked
            .iter()
            .filter_map(|one| {
                let mut listed = listed.iter();
                listed.find(|entry| of(entry, project, repository) && entry.url == one.url)
            })
            .cloned()
            .collect();
        let first = linked.iter().filter_map(|entry| {
            let matched = matches.iter().find(|one| key(one) == key(entry));
            matched
                .cloned()
                .or_else(|| holds_linked(entry, &needle).then(|| entry.clone()))
        });
        let first: Vec<Entry> = first.collect();
        let first_keys: Vec<url::Key> = first.iter().map(key).collect();
        let rest = matches
            .into_iter()
            .filter(|one| !first_keys.contains(&key(one)));
        first.into_iter().chain(rest).collect()
    };
    found.into_iter().take(MOST).collect()
}

/// Whether a linked one that the search did not give still has the words.
fn holds_linked(entry: &Entry, query: &str) -> bool {
    let fields = format!(
        "#{} {} {} {} {}",
        entry.number, entry.title, entry.repository, entry.head_branch, entry.base_branch
    );
    holds_words(&fold(&fields), query)
}

/// An entry with the words a search reads folded.
fn folded(entry: &Entry) -> Entry {
    let mut entry = entry.clone();
    for field in [
        &mut entry.title,
        &mut entry.repository,
        &mut entry.head_branch,
    ] {
        *field = fold(field);
    }
    if let Some(author) = &mut entry.author {
        author.login = fold(&author.login);
    }
    entry
}

/// Without case and without the accents of Latin letters, as the web app's `foldSearchText`.
pub(crate) fn fold(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.is_ascii() {
        return lower;
    }
    let lower = ComposingNormalizerBorrowed::new_nfc().normalize(&lower);
    let decompose = DecomposingNormalizerBorrowed::new_nfkd();
    let script = CodePointMapData::<Script>::new();
    let category = CodePointMapData::<GeneralCategory>::new();
    let mut folded = String::new();
    // Whether the letter before, or its marks, was Latin.
    let mut latin = false;
    for letter in lower.chars() {
        let mark = matches!(
            category.get(letter),
            GeneralCategory::NonspacingMark
                | GeneralCategory::SpacingMark
                | GeneralCategory::EnclosingMark
        );
        latin = (latin && mark) || script.get(letter) == Script::Latin;
        if !latin {
            folded.push(if letter == 'ς' { 'σ' } else { letter });
            continue;
        }
        let mut bytes = [0; 4];
        let letter = plain(letter).unwrap_or(letter.encode_utf8(&mut bytes));
        let parts = decompose.normalize(letter);
        folded.extend(
            parts
                .chars()
                .filter(|c| !('\u{300}'..='\u{36f}').contains(c)),
        );
    }
    folded
}

/// The letters that do not come apart into a plain one and a mark.
pub(crate) fn plain(letter: char) -> Option<&'static str> {
    Some(match letter {
        'ŀ' | 'ł' => "l",
        'ŉ' | 'ŋ' => "n",
        'đ' | 'ð' => "d",
        'ß' => "ss",
        'ø' => "o",
        'æ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        'ħ' => "h",
        'ı' => "i",
        'ĸ' => "q",
        'ŧ' => "t",
        _ => return None,
    })
}

/// The first of each.
fn once<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<Entry> {
    let mut seen = Vec::new();
    let mut kept = Vec::new();
    for entry in entries {
        let key = key(entry);
        if !seen.contains(&key) {
            seen.push(key);
            kept.push(entry.clone());
        }
    }
    kept
}

/// The record that names a pull request and carries no instructions.
#[must_use]
pub fn reference(subject: &Subject<'_>, state: Value) -> Record {
    let mut record = pullwork::context_record(subject);
    record.context_id =
        aside::scoped_id("review-comment", &format!("pr-reference:{}", subject.url));
    if let Some(pull) = &mut record.pull_request {
        pull["state"] = state;
    }
    record
}

/// The chip of a chosen pull request: the link that stands in the words and the record that goes
/// with them. Its id is apart from that of a "Fix", which carries instructions.
#[must_use]
pub fn chip(entry: &Entry) -> (String, Value) {
    let subject = Subject {
        number: entry.number,
        title: &entry.title,
        url: &entry.url,
        head: &entry.head_branch,
        base: &entry.base_branch,
        draft: entry.is_draft,
        checks: &[],
    };
    let record = reference(&subject, json!(entry.state));
    let link = record.link();
    (link, serde_json::to_value(record).unwrap_or_default())
}
