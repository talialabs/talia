//! `pullRequests.filterOptions`: the labels, authors and references a filter or
//! a mention completes to, over the repositories a listing covers
//! (`PullRequestService.filterOptions`).

use std::collections::HashSet;

use futures_util::future::FutureExt;
use futures_util::stream::{self, StreamExt};
use icu_normalizer::ComposingNormalizerBorrowed;
use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup, Script};
use serde_json::{Value, json};
use talia_git::fold_latin_diacritics;
use talia_prims::collate::locale_compare_base;

use crate::detail::{nodes, trimmed};
use crate::gitcafe::GitCafe;
use crate::gitcafe_options;
use crate::github::{Context, GitHubError, GraphQlRequest};
use crate::list::{Listing, Repository, partition};

const LIMIT: usize = 100;
const CONCURRENCY: usize = 12;

/// What one repository offers of the kind asked for.
#[derive(Default)]
struct Offered {
    items: Vec<Value>,
    truncated: bool,
}

/// Lowercased, accents on Latin letters folded (`foldSearchText`).
fn folded(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let lowered = talia_prims::js::to_lower_case(text);
    let composed = ComposingNormalizerBorrowed::new_nfc().normalize(&lowered);
    let scripts = CodePointMapData::<Script>::new();
    let categories = CodePointMapData::<GeneralCategory>::new();
    let mark = |c: char| GeneralCategoryGroup::Mark.contains(categories.get(c));
    let mut folded = String::with_capacity(composed.len());
    let mut letters = composed.chars().peekable();
    while let Some(letter) = letters.next() {
        if scripts.get(letter) != Script::Latin {
            folded.push(letter);
            continue;
        }
        let mut marked = String::from(letter);
        while let Some(next) = letters.next_if(|next| mark(*next)) {
            marked.push(next);
        }
        folded.push_str(&fold_latin_diacritics(&marked));
    }
    folded.replace('ς', "σ")
}

/// Exact matches first, then what begins with the query, then what holds it.
fn ranked(
    pages: Vec<Offered>,
    query: &str,
    key: impl Fn(&Value) -> String,
    texts: impl Fn(&Value) -> Vec<String>,
    host_order: bool,
) -> (Vec<Value>, bool) {
    let query = folded(query);
    let cut = pages.iter().any(|page| page.truncated);
    let mut seen = HashSet::new();
    let mut found: Vec<(u8, String, Value)> = Vec::new();
    for item in pages.into_iter().flat_map(|page| page.items) {
        let named = key(&item);
        if !seen.insert(named.to_lowercase()) {
            continue;
        }
        let score = if query.is_empty() {
            Some(0)
        } else {
            let texts: Vec<String> = texts(&item)
                .iter()
                .filter(|text| !text.is_empty())
                .map(|text| folded(text))
                .collect();
            if texts.contains(&query) {
                Some(0)
            } else if texts.iter().any(|text| text.starts_with(&query)) {
                Some(1)
            } else {
                texts.iter().any(|text| text.contains(&query)).then_some(2)
            }
        };
        if let Some(score) = score {
            found.push((score, named, item));
        }
    }
    found.sort_by(|a, b| {
        a.0.cmp(&b.0).then_with(|| match host_order {
            true => std::cmp::Ordering::Equal,
            false => locale_compare_base(&a.1, &b.1),
        })
    });
    let truncated = cut || found.len() > LIMIT;
    let items = found.into_iter().take(LIMIT).map(|(_, _, item)| item);
    (items.collect(), truncated)
}

/// The text of a field of an option.
fn field(item: &Value, name: &str) -> String {
    item[name].as_str().unwrap_or_default().to_owned()
}

/// Quoted, so GitHub cannot read qualifiers in what a person typed.
fn search_phrase(query: &str) -> String {
    format!("\"{}\"", query.replace('\\', "\\\\").replace('"', "\\\""))
}

fn reference_search(repository: &str, query: &str) -> String {
    let query = talia_prims::js::trim(query);
    let digits = !query.is_empty() && query.bytes().all(|b| b.is_ascii_digit());
    let mut terms = vec![format!("repo:{repository}")];
    if !query.is_empty() && !digits {
        terms.push(format!("in:title {}", search_phrase(query)));
    }
    terms.push("sort:updated-desc".to_owned());
    terms.join(" ")
}

/// An issue or pull request as the composer links it.
fn candidate(node: &Value) -> Option<Value> {
    let number = node["number"].as_u64()?;
    let (kind, state) = match node["__typename"].as_str()? {
        "Issue" => (
            "issue",
            match node["issueState"].as_str() {
                Some("OPEN") => "open",
                _ => "closed",
            },
        ),
        "PullRequest" => (
            "change-request",
            match node["pullRequestState"].as_str() {
                Some("OPEN") => "open",
                Some("MERGED") => "merged",
                _ => "closed",
            },
        ),
        _ => return None,
    };
    Some(json!({
        "reference": format!("#{number}"),
        "kind": kind,
        "number": number,
        "title": node["title"],
        "state": state,
    }))
}

impl Listing {
    /// Upstream's `pullRequests.filterOptions`, or its error.
    pub async fn filter_options(&self, input: &Value) -> Result<Value, Value> {
        let found = self.found(input).await?;
        let kind = input["kind"].as_str().unwrap_or_default();
        let query = input["query"].as_str();
        // One repository that cannot be read leaves the others' options.
        let reads: Vec<_> = found
            .into_iter()
            .map(|(forge, repository)| self.offered_by(forge, repository, kind, query).boxed())
            .collect();
        let pages: Vec<Offered> = stream::iter(reads)
            .buffered(CONCURRENCY)
            .filter_map(|page| async { page })
            .collect()
            .await;
        let query = talia_prims::js::trim(query.unwrap_or_default());
        let (mut labels, mut authors, mut references) = (Vec::new(), Vec::new(), Vec::new());
        let truncated;
        match kind {
            "labels" => {
                (labels, truncated) = ranked(
                    pages,
                    query,
                    |label| field(label, "name"),
                    |label| vec![field(label, "name")],
                    false,
                );
            }
            "references" => {
                (references, truncated) = ranked(
                    pages,
                    query,
                    |found| field(found, "reference"),
                    |found| {
                        let number = found["number"].as_u64().unwrap_or_default();
                        vec![number.to_string(), field(found, "title")]
                    },
                    true,
                );
            }
            _ => {
                (authors, truncated) = ranked(
                    pages,
                    query,
                    |author| field(author, "login"),
                    |author| vec![field(author, "login"), field(author, "name")],
                    false,
                );
            }
        }
        Ok(json!({
            "labels": labels,
            "authors": authors,
            "references": references,
            "truncated": truncated,
        }))
    }

    /// What a repository offers; none where it cannot be read or its forge
    /// offers nothing here.
    async fn offered_by(
        &self,
        forge: String,
        repository: Repository,
        kind: &str,
        query: Option<&str>,
    ) -> Option<Offered> {
        if forge == "gitcafe" {
            let api = self.gitcafe.as_ref();
            let api = api.filter(|_| GitCafe::serves(&repository.host))?;
            let read = gitcafe_options::offered(api, &repository, kind, query).await;
            let (items, truncated) = read.ok()?;
            return Some(Offered { items, truncated });
        }
        let (github, _) = partition(vec![(forge, repository)]);
        self.offered(github.first()?, kind, query).await.ok()
    }

    async fn offered(
        &self,
        repository: &Repository,
        kind: &str,
        query: Option<&str>,
    ) -> Result<Offered, GitHubError> {
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Ok(Offered::default());
        };
        let ask = async |operation: &str, name: &str, document: &str, variables: Value| {
            let request = GraphQlRequest {
                query: document.to_owned(),
                operation_name: name.to_owned(),
                variables,
                max_bytes: None,
                timeout: None,
            };
            let context = Context::new(&repository.host, operation).interactive(true);
            self.github.graphql(&context, request).await?.strict()
        };
        let named = json!({ "owner": owner, "name": name, "query": query });
        match kind {
            "labels" => {
                let data = ask(
                    "listRepositoryLabels",
                    "RepositoryLabels",
                    include_str!("github/queries/repository_labels.graphql"),
                    named,
                )
                .await?;
                let labels = &data["repository"]["labels"];
                Ok(Offered {
                    items: nodes(labels)
                        .filter_map(|label| {
                            Some(json!({
                                "name": trimmed(&label["name"])?,
                                "color": trimmed(&label["color"]),
                            }))
                        })
                        .collect(),
                    truncated: labels["pageInfo"]["hasNextPage"] == true,
                })
            }
            "references" => {
                let query = query.unwrap_or_default();
                let digits = !query.is_empty() && query.bytes().all(|b| b.is_ascii_digit());
                // `Int!` of GraphQL, which the variable is even when skipped.
                let number = match query.parse::<i32>() {
                    Ok(number) if digits && number > 0 => Some(number),
                    _ => None,
                };
                let search = async |exact: Option<i32>| {
                    let variables = json!({
                        "owner": owner,
                        "name": name,
                        "q": reference_search(&repository.name, query),
                        "number": exact.unwrap_or(0),
                        "exact": exact.is_some(),
                    });
                    ask(
                        "searchRepositoryReferences",
                        "RepositoryReferences",
                        include_str!("github/queries/repository_references.graphql"),
                        variables,
                    )
                    .await
                };
                let data = match search(number).await {
                    // A number nobody holds fails the whole query.
                    Err(GitHubError::NotFound { .. }) if number.is_some() => search(None).await?,
                    found => found?,
                };
                let exact = &data["repository"]["issueOrPullRequest"];
                Ok(Offered {
                    items: std::iter::once(exact)
                        .chain(nodes(&data["search"]))
                        .filter_map(candidate)
                        .collect(),
                    truncated: data["search"]["pageInfo"]["hasNextPage"] == true,
                })
            }
            _ => {
                let data = ask(
                    "searchRepositoryAuthors",
                    "RepositoryAuthors",
                    include_str!("github/queries/repository_authors.graphql"),
                    named,
                )
                .await?;
                let users = &data["repository"]["mentionableUsers"];
                Ok(Offered {
                    items: nodes(users)
                        .filter_map(|user| {
                            Some(json!({
                                "login": trimmed(&user["login"])?,
                                "name": trimmed(&user["name"]),
                                "avatarUrl": trimmed(&user["avatarUrl"]),
                            }))
                        })
                        .collect(),
                    truncated: users["pageInfo"]["hasNextPage"] == true,
                })
            }
        }
    }
}
