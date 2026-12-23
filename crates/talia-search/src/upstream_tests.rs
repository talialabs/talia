//! Ranking, matching and snippets against what upstream's own functions
//! answered (`upstream/make-palette.mjs`).

use std::sync::LazyLock;

use serde_json::Value;

use crate::find::occurrences::Occurrences;
use crate::find::segments::{self, Context, Skill};
use crate::js;
use crate::palette::fold::fold_search_query;
use crate::palette::message::{MessageMatcher, search_tokens};
use crate::palette::thread::{
    Issue, MessageRank, Opens, Pick, PullRequest, Subject, ThreadMatch, ThreadQuery, picked_query,
    rank, rank_messages, score, thread_fields,
};
use crate::snippet::{snippet, without_webhook_token};

static FIXTURE: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../tests/fixtures/palette.json")).unwrap_or_default()
});

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn strings(value: &Value) -> Vec<String> {
    list(value)
        .iter()
        .map(|item| text(item).to_owned())
        .collect()
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

/// Upstream's scores pass through `Math.pow` and `Math.log2`, whose last bits
/// differ between libraries.
fn close(left: f64, right: f64) -> bool {
    (left - right).abs() <= 1e-12 * right.abs().max(1.0)
}

fn now() -> f64 {
    number(&FIXTURE["now"])
}

fn subject(value: &Value) -> Subject {
    let optional = |key: &str| value[key].as_str().map(str::to_owned);
    Subject {
        id: optional("id"),
        title: text(&value["title"]).to_owned(),
        branch: optional("branch"),
        project_title: optional("projectTitle"),
        environment_label: optional("environmentLabel"),
        pull_requests: list(&value["pullRequests"])
            .iter()
            .map(|request| PullRequest {
                number: request["number"].as_i64().unwrap_or_default(),
                title: request["title"].as_str().map(str::to_owned),
                references: strings(&request["references"]),
            })
            .collect(),
        issues: list(&value["issues"])
            .iter()
            .map(|issue| Issue {
                display_key: text(&issue["displayKey"]).to_owned(),
                scope: text(&issue["scope"]).to_owned(),
                url: text(&issue["url"]).to_owned(),
            })
            .collect(),
        activity_at: value["activityAt"].as_f64(),
        opens: value.get("opens").map(|opens| Opens {
            opened_at: number(&opens["openedAt"]),
            scored_at: opens["scoredAt"].as_f64(),
            score: number(&opens["score"]),
            picks: list(&opens["picks"])
                .iter()
                .map(|pick| Pick {
                    query: text(&pick["query"]).to_owned(),
                    at: number(&pick["at"]),
                })
                .collect(),
        }),
        untouched_automated: value["untouchedAutomated"] == true,
        settled: value["settled"] == true,
        pinned: value["pinned"] == true,
    }
}

fn subjects() -> Vec<Subject> {
    list(&FIXTURE["subjects"]).iter().map(subject).collect()
}

/// Every difference, so that one run shows them all.
fn assert_none(different: &[String]) {
    assert!(
        different.is_empty(),
        "{} differ:\n{}",
        different.len(),
        different[..different.len().min(30)].join("\n")
    );
}

#[test]
fn queries_fold_and_split_as_upstream() {
    let mut different = Vec::new();
    for case in list(&FIXTURE["queries"]) {
        let query = text(&case["query"]);
        let folded = fold_search_query(query);
        if folded != text(&case["folded"]) {
            different.push(format!("fold {query:?}: {folded:?} {}", case["folded"]));
        }
        let tokens = search_tokens(query);
        let theirs = &case["tokens"];
        if tokens.long != strings(&theirs["long"])
            || tokens.short != strings(&theirs["short"])
            || tokens.words != strings(&theirs["words"])
            || theirs["exact"] != tokens.exact
        {
            different.push(format!(
                "tokens {query:?}: {:?} {:?} {} {theirs}",
                tokens.long, tokens.short, tokens.exact
            ));
        }
        let picked = picked_query(query);
        if picked != text(&case["picked"]) {
            different.push(format!("picked {query:?}: {picked:?} {}", case["picked"]));
        }
    }
    assert_none(&different);
}

#[test]
fn messages_match_as_upstream() {
    let texts = strings(&FIXTURE["texts"]);
    let mut different = Vec::new();
    for (case, expected) in list(&FIXTURE["queries"])
        .iter()
        .zip(list(&FIXTURE["matches"]))
    {
        let query = text(&case["query"]);
        let matcher = MessageMatcher::new(query);
        for (body, expected) in texts.iter().zip(list(expected)) {
            let found = matcher.grade(&js::units(body));
            let same = match (&found, expected.is_null()) {
                (None, true) => true,
                (Some(found), false) => {
                    close(found.quality, number(&expected[0]))
                        && expected[1].as_u64() == Some(found.offset as u64)
                }
                _ => false,
            };
            if !same {
                let found = found.map(|found| (found.quality, found.offset));
                different.push(format!("{query:?} in {body:?}: {found:?} {expected}"));
            }
        }
    }
    assert_none(&different);
}

#[test]
fn snippets_are_cut_as_upstream() {
    let mut different = Vec::new();
    for case in list(&FIXTURE["snippets"]) {
        let body = text(&case["text"]);
        let offset = case["offset"].as_u64().unwrap_or_default() as usize;
        let ours = snippet(&js::units(body), offset);
        if ours != text(&case["snippet"]) {
            different.push(format!(
                "at {offset} of {body:.40?}: {ours:?} {}",
                case["snippet"]
            ));
        }
    }
    assert_none(&different);
}

#[test]
fn webhook_tokens_and_links_leave_the_text_as_upstream() {
    let mut different = Vec::new();
    for case in list(&FIXTURE["webhooks"]) {
        let ours = without_webhook_token(text(&case["text"]));
        if ours != text(&case["out"]) {
            different.push(format!("{}: {ours:?} {}", case["text"], case["out"]));
        }
    }
    for case in list(&FIXTURE["plain"]) {
        let ours = talia_store::plain_search_text(text(&case["text"]));
        if ours != text(&case["out"]) {
            different.push(format!("{}: {ours:?} {}", case["text"], case["out"]));
        }
    }
    assert_none(&different);
}

fn difference(found: Option<&ThreadMatch>, expected: &Value) -> Option<String> {
    let Some(found) = found else {
        return (!expected.is_null()).then(|| format!("none, {expected}"));
    };
    let same = !expected.is_null()
        && close(found.score, number(&expected[0]))
        && close(found.quality, number(&expected[1]))
        && expected[2] == found.whole_words
        && expected[3] == found.strong
        && expected[4].as_f64() == found.picked_at
        && expected[5] == found.picked_exactly
        && expected[6] == found.linked
        && expected[7] == found.settled
        && close(found.used, number(&expected[8]));
    (!same).then(|| format!("{found:?}, {expected}"))
}

#[test]
fn threads_score_and_rank_as_upstream() {
    let subjects = subjects();
    let options = [(false, true), (true, true), (false, false)];
    let mut different = Vec::new();
    for case in list(&FIXTURE["scores"]) {
        let query = text(&case["query"]);
        let prepared = ThreadQuery::new(&fold_search_query(query));
        for ((typos, picks), expected) in options.into_iter().zip(list(&case["matches"])) {
            for (item, expected) in subjects.iter().zip(list(expected)) {
                let found = score(&prepared, item, &thread_fields(item), now(), typos, picks);
                if let Some(how) = difference(found.as_ref(), expected) {
                    different.push(format!(
                        "{query:?} typos={typos} picks={picks} {:?}: {how}",
                        item.title
                    ));
                }
            }
        }
        let ranked: Vec<&str> = rank(&subjects, |item, typos| {
            score(&prepared, item, &thread_fields(item), now(), typos, true)
        })
        .into_iter()
        .filter_map(|(at, _)| subjects[at].id.as_deref())
        .collect();
        if ranked != strings(&case["ranked"]) {
            different.push(format!("{query:?} ranks {ranked:?} {}", case["ranked"]));
        }
    }
    assert_none(&different);
}

#[test]
fn message_hits_rank_as_upstream() {
    let subjects = subjects();
    let mut different = Vec::new();
    for case in list(&FIXTURE["ranking"]) {
        let hits = list(&case["hits"]);
        let ranks: Vec<MessageRank<'_>> = hits
            .iter()
            .map(|hit| MessageRank {
                from_user: hit["source"] == "user",
                quality: number(&hit["quality"]),
                hits: hit["hits"].as_u64().unwrap_or_default() as usize,
                created_at: hit["messageCreatedAt"].as_str(),
                subject: &subjects[hit["at"].as_u64().unwrap_or_default() as usize],
            })
            .collect();
        let query = text(&case["query"]);
        let order = rank_messages(&ranks, &fold_search_query(query), now(), true);
        let expected: Vec<usize> = list(&case["order"])
            .iter()
            .map(|at| at.as_u64().unwrap_or_default() as usize)
            .collect();
        if order != expected {
            different.push(format!("{query:?}: {order:?} {expected:?}"));
        }
    }
    assert_none(&different);
}
#[test]
fn text_is_rendered_as_upstream() {
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/find.json")).unwrap_or_default();
    let skills: Vec<Skill> = list(&fixture["skills"])
        .iter()
        .map(|skill| Skill {
            name: text(&skill["name"]).to_owned(),
            display_name: skill["displayName"].as_str().map(str::to_owned),
        })
        .collect();
    let context = Context {
        cwd: fixture["cwd"].as_str(),
        skills: &skills,
    };
    let mut different = Vec::new();
    for case in list(&fixture["messages"]) {
        let user = case["role"] == "user";
        let ours = segments::message(
            user,
            text(&case["text"]),
            case["streaming"] == true,
            context,
        );
        if ours != strings(&case["expected"]) {
            different.push(format!(
                "{} {}:\n  {ours:?}\n  {}",
                case["role"], case["text"], case["expected"]
            ));
        }
    }
    for case in list(&fixture["plans"]) {
        let ours = segments::plan(text(&case["text"]), context);
        if ours != strings(&case["expected"]) {
            different.push(format!(
                "plan {}:\n  {ours:?}\n  {}",
                case["text"], case["expected"]
            ));
        }
    }
    assert_none(&different);
}

#[test]
fn queries_occur_where_upstream_finds_them() {
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/find.json")).unwrap_or_default();
    let texts = strings(&fixture["texts"]);
    let mut different = Vec::new();
    for case in list(&fixture["occurrences"]) {
        let query = text(&case["query"]);
        let compiled = Occurrences::new(query);
        for (body, expected) in texts.iter().zip(list(&case["found"])) {
            let ours: Vec<Value> = compiled
                .find(&js::units(body))
                .into_iter()
                .map(|(at, length)| serde_json::json!([at, length]))
                .collect();
            if ours != list(expected) {
                different.push(format!("{query:?} in {body:?}: {ours:?} {expected}"));
            }
        }
    }
    assert_none(&different);
}
