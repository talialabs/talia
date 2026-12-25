//! Held against the web app's own code (`tests/upstream/links.mjs`).

use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    let text = include_str!("../../tests/upstream/expected/links.json");
    serde_json::from_str(text).unwrap()
}

#[test]
fn a_thread_link_is_read_as_the_web_app_reads_it() {
    let expected = expected();
    let origins: Vec<&str> = expected["origins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|origin| origin.as_str().unwrap())
        .collect();
    for case in expected["links"].as_array().unwrap() {
        let href = case["href"].as_str().unwrap();
        let link = thread_link(href, &origins);
        let read = link.as_ref().map_or(Value::Null, |link| {
            json!({"environment": link.environment, "thread": link.thread, "hosted": link.hosted})
        });
        assert_eq!(read, case["link"], "{href}");
        let candidates = link.map_or(Value::Null, |link| json!(link.candidates("own")));
        assert_eq!(candidates, case["candidates"], "{href}");
        // The page of Talia Connect is one as upstream's hosted app is.
        let ours = href.replace("app.t3.codes", "app.talialabs.dev");
        assert_eq!(
            thread_link(&ours, &origins),
            thread_link(href, &origins),
            "{ours}"
        );
    }
}

#[test]
fn change_requests_and_issues_open_where_the_web_app_opens_them() {
    let expected = expected();
    let identities: Vec<Option<Identity>> =
        serde_json::from_value(expected["identities"].clone()).unwrap();
    let ids: Vec<String> = (0..identities.len()).map(|at| format!("p{at}")).collect();
    let mut wrong = Vec::new();
    for case in expected["cases"].as_array().unwrap() {
        let url = case["url"].as_str().unwrap();
        let listed: Vec<Project> = case["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|at| {
                let at = usize::try_from(at.as_u64().unwrap()).unwrap();
                Project {
                    id: &ids[at],
                    identity: identities[at].as_ref(),
                }
            })
            .collect();
        let current = case["current"].as_str();
        let pull = |pull: Option<Pull>| {
            pull.map_or(Value::Null, |pull| {
                json!({"project": pull.project, "host": pull.host,
                       "repository": pull.repository, "number": pull.number})
            })
        };
        let lend = case["lend"].as_bool().unwrap();
        let open = pull(pull_target(url, &listed, current, lend));
        let card = pull(preview_target(url, &listed, current));
        let issue = issue_target(url, &listed, current).map_or(Value::Null, |issue| {
            json!({"project": issue.project_id, "tracker": issue.tracker,
                   "host": issue.host, "scope": issue.scope, "key": issue.key})
        });
        for (name, got) in [("open", open), ("card", card), ("issue", issue)] {
            if got != case[name] {
                wrong.push(format!(
                    "{name} {url} {:?} {current:?} lend={lend}: {got} instead of {}",
                    case["projects"], case[name]
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
}

#[test]
fn a_thread_link_says_what_the_chip_says_and_code_is_left_alone() {
    let words = "See [old name](t3-thread://v1/a) and <t3-thread://v1/b>, \
                 also https://app.t3.codes/threads/e/c.\n\n\
                 `[x](t3-thread://v1/code)`\n\n```\nhttps://app.t3.codes/threads/e/d\n```\n\
                 [PR](https://github.com/a/b/pull/1)";
    let said = relabel(words, &[], |link, written| {
        format!("{} [{}]", link.thread, written.unwrap_or("-"))
    });
    let expected = "See [a &#91;old name&#93;](<t3-thread://v1/a>) and [b &#91;\\-&#93;](<t3-thread://v1/b>), \
                    also [c &#91;\\-&#93;](<https://app.t3.codes/threads/e/c>).\n\n\
                    `[x](t3-thread://v1/code)`\n\n```\nhttps://app.t3.codes/threads/e/d\n```\n\
                    [PR](https://github.com/a/b/pull/1)";
    assert_eq!(said, expected);
    assert_eq!(thread_links(words, &[]).len(), 3);
}

#[test]
fn a_title_with_brackets_is_no_formula() {
    // As upstream's `formatThreadLink` writes it.
    let words = r"[\[Fix\] the lamp\nagain](t3-thread://v1/a)".replace(r"\n", "\n");
    let said = relabel(&words, &[], |_, written| written.unwrap_or("-").to_owned());
    assert_eq!(said, "[&#91;Fix&#93; the lamp again](<t3-thread://v1/a>)");
    let said = relabel(&words, &[], |_, _| r"(x) \ [y] $1$".to_owned());
    assert_eq!(
        said,
        r"[&#40;x&#41; \\ &#91;y&#93; \$1\$](<t3-thread://v1/a>)"
    );
}

#[test]
fn a_hosts_mark_is_the_one_the_web_app_draws() {
    for case in expected()["signs"].as_array().unwrap() {
        let host = case["host"].as_str().unwrap();
        let kind = crate::starts::pull::forge_of_domain(host);
        assert_eq!(json!(kind), case["kind"], "{host}");
    }
}

#[test]
fn a_linear_link_is_resolved_as_the_web_app_resolves_it() {
    let expected = expected();
    let mut wrong = Vec::new();
    for case in expected["standalone"].as_array().unwrap() {
        let url = case["url"].as_str().unwrap();
        let listed: Vec<Project> = case["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| Project {
                id: id.as_str().unwrap(),
                identity: None,
            })
            .collect();
        let got = linear_target(url, &listed, case["current"].as_str(), &case["trackers"]).map_or(
            Value::Null,
            |issue| {
                json!({"project": issue.project_id, "tracker": issue.tracker,
                       "host": issue.host, "scope": issue.scope, "key": issue.key})
            },
        );
        if got != case["issue"] {
            wrong.push(format!("{case}: {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
    for case in expected["hinted"].as_array().unwrap() {
        let words = case["words"].as_str().unwrap();
        assert_eq!(may_link_linear(words), case["may"], "{words}");
    }
}

#[test]
fn a_link_to_a_workflow_run_is_read_as_the_web_app_reads_it() {
    let run = |href| workflow_run(href);
    let named = Some(("desk one".to_owned(), "run-7".to_owned()));
    assert_eq!(run("/workflows?env=desk%20one&run=run-7#top"), named);
    assert_eq!(run("/workflows?run=run-7&env=desk+one"), named);
    for other in [
        "/workflows?env=desk",
        "/workflows?env=desk&run=%20",
        "/workflows?env=&run=run-7",
        "/workflows",
        "workflows?env=desk&run=run-7",
        "https://host/workflows?env=desk&run=run-7",
    ] {
        assert_eq!(run(other), None, "{other}");
    }
}
