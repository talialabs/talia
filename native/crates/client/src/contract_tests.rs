//! The answers this client reads, made from the contract: everything there, only what must be
//! there, `null` wherever the contract allows it, and a word of a later server wherever it lists
//! the words. None of them may cost the answer.

use std::fmt::Debug;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::commits::{Status, pulls};
use crate::{changes, issues, link_subject, links, publish, trackers};
use crate::{pull_code, pull_edit, pull_guide, pull_list, pull_talk, pull_timeline};

const LATER: &str = "of-a-later-server";
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

struct Contract(Value);

impl Contract {
    fn read() -> Self {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../crates/talia-contracts/schema/contracts.schema.json"
        );
        let text = std::fs::read_to_string(path).expect("the contract");
        Self(serde_json::from_str(&text).expect("the contract is JSON"))
    }

    fn resolve<'a>(&'a self, schema: &'a Value) -> &'a Value {
        match schema["$ref"].as_str() {
            Some(name) => {
                let name = name.trim_start_matches("#/$defs/");
                let found = &self.0["$defs"][name];
                assert!(found.is_object(), "the contract has no {name}");
                self.resolve(found)
            }
            None => match schema["anyOf"].as_array() {
                Some(all) => {
                    let told = |one: &&Value| one["type"] != "null";
                    self.resolve(all.iter().find(told).expect("a variant"))
                }
                None => schema,
            },
        }
    }

    /// A value with every member; with `least`, only the required ones and no rows.
    fn sample(&self, schema: &Value, least: bool) -> Value {
        let schema = self.resolve(schema);
        if let Some(only) = schema.get("const") {
            return only.clone();
        }
        if let Some(first) = schema["enum"].get(0) {
            return first.clone();
        }
        match schema["type"].as_str() {
            Some("object") => {
                let required = schema["required"].as_array();
                let must = |name: &String| required.is_some_and(|all| all.contains(&json!(name)));
                let members = schema["properties"].as_object().into_iter().flatten();
                let mut value: serde_json::Map<String, Value> = members
                    .filter(|(name, _)| !least || must(name))
                    .map(|(name, member)| (name.clone(), self.sample(member, least)))
                    .collect();
                if schema["additionalProperties"].is_object() && !least {
                    let one = self.sample(&schema["additionalProperties"], least);
                    value.insert("one".to_owned(), one);
                }
                value.into()
            }
            Some("array") if least => json!([]),
            Some("array") => json!([self.sample(&schema["items"], least)]),
            Some("boolean") => json!(true),
            Some("integer" | "number") => json!(3),
            Some("null") => Value::Null,
            _ => json!("2026-12-23T10:00:00.000Z"),
        }
    }

    /// Every other value the contract allows at one place of [`Self::sample`], with that place.
    fn others(&self, schema: &Value, at: &str, found: &mut Vec<(String, Value)>) {
        let allows_null = |schema: &Value| {
            let variants = schema["anyOf"].as_array();
            schema["x-talia-undefined-or"] == true
                || variants.is_some_and(|all| all.iter().any(|one| one["type"] == "null"))
        };
        let named = schema["$ref"].as_str().map(|_| {
            let name = schema["$ref"].as_str().unwrap_or_default();
            &self.0["$defs"][name.trim_start_matches("#/$defs/")]
        });
        if allows_null(schema) || named.is_some_and(allows_null) {
            found.push((at.to_owned(), Value::Null));
        }
        let schema = self.resolve(schema);
        if schema["enum"].is_array() {
            found.push((at.to_owned(), json!(LATER)));
        }
        for (name, member) in schema["properties"].as_object().into_iter().flatten() {
            self.others(member, &format!("{at}/{name}"), found);
        }
        if schema["type"] == "array" {
            self.others(&schema["items"], &format!("{at}/0"), found);
        }
    }
}

/// Reads the answer `definition` in every shape. `read` says what stands on the page of it.
fn check(contract: &Contract, definition: &str, read: impl Fn(Value) -> Result<(), String>) {
    let schema = json!({"$ref": format!("#/$defs/{definition}")});
    let full = contract.sample(&schema, false);
    let mut failed = Vec::new();
    let mut run = |what: String, value: Value| {
        if let Err(error) = read(value) {
            failed.push(format!("{definition}{what}: {error}"));
        }
    };
    run(" with everything".to_owned(), full.clone());
    let mut others = Vec::new();
    contract.others(&schema, "", &mut others);
    for (at, value) in others.into_iter().filter(|(at, _)| !at.is_empty()) {
        let mut changed = full.clone();
        *changed.pointer_mut(&at).expect("a place of the sample") = value.clone();
        run(format!("{at} = {value}"), changed);
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// As [`check`], for an answer that is read whole; also with no more than the contract asks for.
fn whole<T: DeserializeOwned>(contract: &Contract, definition: &str) {
    let read = |value| {
        let read = serde_json::from_value::<T>(value);
        read.map(drop).map_err(|error| error.to_string())
    };
    let schema = json!({"$ref": format!("#/$defs/{definition}")});
    read(contract.sample(&schema, true)).expect("the least answer");
    check(contract, definition, read);
}

fn same<T: PartialEq + Debug>(got: T, wanted: T) -> Result<(), String> {
    if got == wanted {
        Ok(())
    } else {
        Err(format!("{got:?} in place of {wanted:?}"))
    }
}

#[test]
fn the_answers_about_issues_are_read_in_every_shape_of_the_contract() {
    let contract = &Contract::read();
    whole::<issues::Listing>(contract, "IssueListResult");
    whole::<issues::Detail>(contract, "IssueDetail");
    whole::<issues::CommentsPage>(contract, "IssueCommentsPage");
    whole::<issues::Candidates>(contract, "IssueCandidates");
    check(contract, "IssueLinkedThreadsResult", |mut answer| {
        answer["threads"][0]["archivedAt"] = Value::Null;
        same(issues::read_linked_threads(&answer).len(), 1)
    });
    check(contract, "IssueSummary", |answer| {
        same(issues::read_summaries(&json!([answer])).len(), 1)
    });
    check(contract, "IssueTrackerConnectionList", |answer| {
        // The sample's added account is one of its first tracker.
        let added = usize::from(answer["accounts"].is_array());
        let all = trackers::accounts(&answer).map(|all| all.len());
        same(all, Some(1 + added))
    });
}

#[test]
fn the_answers_about_pull_requests_are_read_in_every_shape_of_the_contract() {
    let contract = &Contract::read();
    whole::<pull_list::Listing>(contract, "PullRequestListResult");
    whole::<pull_list::Stats>(contract, "PullRequestListStatsResult");
    whole::<pulls::Detail>(contract, "PullRequestDetail");
    whole::<crate::comment_help::Options>(contract, "PullRequestFilterOptions");
    whole::<links::Preview>(contract, "PullRequestPreview");
    whole::<pull_edit::Labels>(contract, "PullRequestLabelCandidateList");
    whole::<pull_edit::People>(contract, "PullRequestReviewerCandidateList");
    whole::<pull_guide::Answer>(contract, "PullRequestReviewGuideResult");
    whole::<crate::thread_pulls::Link>(contract, "ThreadPullRequestLink");
    whole::<crate::thread_pulls::identity::Identity>(contract, "RepositoryIdentity");
}

/// How many remarks and threads the Summary tab shows of an activity with one of each.
fn spoken(answer: &mut Value) -> usize {
    for one in answer["comments"].as_array_mut().into_iter().flatten() {
        one["id"] = json!("a remark of its own");
    }
    pull_talk::read(answer).items.len()
}

/// What the tabs of a pull request make of its activity: none of it may go missing.
#[test]
fn the_talk_of_a_pull_request_is_read_in_every_shape_of_the_contract() {
    let contract = &Contract::read();
    check(contract, "PullRequestActivity", |mut answer| {
        same(pull_code::commits("github", &answer).len(), 1)?;
        let life = pull_timeline::Life {
            created_at: "2026-12-22T10:00:00.000Z",
            author: None,
            merged_at: None,
            closed_at: None,
        };
        same(pull_timeline::rail(&life, &answer).len(), 2)?;
        answer["commits"][0]["oid"] = json!(COMMIT);
        let address = format!("https://github.com/o/r/pull/7/commits/{COMMIT}");
        same(link_subject::subject(&address, &answer).is_some(), true)?;
        same(
            spoken(&mut answer),
            if answer["overviewThreads"].is_array() {
                3
            } else {
                2
            },
        )
    });
}

#[test]
fn the_state_of_a_checkout_is_read_in_every_shape_of_the_contract() {
    let contract = &Contract::read();
    for (definition, tag) in [
        ("VcsStatusStreamEventSnapshot", "snapshot"),
        ("VcsStatusStreamEventLocalUpdated", "localUpdated"),
        ("VcsStatusStreamEventRemoteUpdated", "remoteUpdated"),
    ] {
        check(contract, definition, |answer| {
            same(answer["_tag"].as_str(), Some(tag))?;
            let mut status = None;
            Status::apply(&mut status, &answer);
            same(status.is_some(), true)
        });
    }
    check(contract, "ReviewDiffPreviewResult", |mut answer| {
        answer["sources"][0]["kind"] = json!("working-tree");
        let read = changes::read_preview(&answer, changes::Against::Head);
        same(read.map(|preview| preview.files.len()), Some(1))
    });
    whole::<publish::Published>(contract, "SourceControlPublishRepositoryResult");
}

/// Each error a call of git, pull requests, issues or their hosts may end with, in words: never
/// the JSON it came as.
#[test]
fn every_refusal_of_a_code_host_or_of_git_has_words() {
    let contract = &Contract::read();
    let mut seen = 0;
    for (name, schema) in contract.0["$defs"].as_object().expect("definitions") {
        let of_ours = ["Vcs", "Git", "SourceControl", "PullRequest", "Issue"];
        let tag = &schema["properties"]["_tag"];
        if !name.ends_with("Error")
            || !of_ours.iter().any(|prefix| name.starts_with(prefix))
            || tag.is_null()
        {
            continue;
        }
        let error = contract.sample(schema, true);
        let refusal = crate::Refusal {
            tag: error["_tag"].as_str().expect("a tag").to_owned(),
            text: error.to_string(),
        };
        let words = crate::commits::refusal_words(&refusal);
        assert!(!words.is_empty() && !words.contains('{'), "{name}: {words}");
        seen += 1;
    }
    assert!(seen > 12, "{seen} errors");
}

/// The diff comes over HTTP and is not in the contract's file: the members `Schema.optional`.
#[test]
fn a_diff_without_what_may_be_missing_is_read() {
    let page = json!({"patch": "", "truncated": false, "nextCursor": null,
        "omittedFileStats": null, "withheldFilesReadable": null});
    let read = pull_code::Page::deserialize(&page);
    assert_eq!(read.expect("the page"), pull_code::Page::default());
}

/// One row that cannot be read costs itself, not the list.
#[test]
fn a_row_that_cannot_be_read_is_left_out_alone() {
    let contract = &Contract::read();
    let sample = |definition: &str, list: &str| {
        let schema = json!({"$ref": format!("#/$defs/{definition}")});
        let mut answer = contract.sample(&schema, false);
        let rows = answer[list].as_array_mut().expect("a list");
        rows.insert(0, json!({"title": 7, "body": 7, "login": 7, "name": 7}));
        answer
    };
    let listing = issues::Listing::read(sample("IssueListResult", "entries")).expect("issues");
    assert_eq!(listing.entries.len(), 1);
    let issue = issues::Detail::read(sample("IssueDetail", "comments")).expect("an issue");
    assert_eq!(issue.comments.len(), 1);
    let listing = pull_list::Listing::deserialize(sample("PullRequestListResult", "entries"));
    assert_eq!(listing.expect("pull requests").entries.len(), 1);
    let mut talk = sample("PullRequestActivity", "comments");
    assert_eq!(spoken(&mut talk), 3);
}
