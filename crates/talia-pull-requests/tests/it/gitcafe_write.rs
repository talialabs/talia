//! The actions on a `GitCafe` pull request and its review, against what
//! upstream asked and answered for the same scripted replies
//! (`upstream/gitcafe_write.mjs`), and what a write says when the host does
//! not answer it.

use serde_json::{Value, json};

use crate::fake::Fake;
use crate::gitcafe::{Asked, Stand, call, four, listing};

fn recorded() -> anyhow::Result<Vec<Value>> {
    let text = include_str!("../upstream/expected/gitcafe_write.json");
    let mut recorded: Value = serde_json::from_str(text)?;
    let cases = recorded["cases"].take();
    Ok(cases.as_array().cloned().unwrap_or_default())
}

/// The writes among `lines`, as method, address and body.
fn writes(seen: &[Asked]) -> Vec<(String, String, Option<Value>)> {
    seen.iter()
        .filter(|one| one.method != "GET")
        .map(|one| (one.method.clone(), one.url.clone(), one.body.clone()))
        .collect()
}

fn their_writes(case: &Value) -> Vec<(String, String, Option<Value>)> {
    let asked = case["asked"].as_array().into_iter().flatten();
    asked
        .filter(|one| one["method"] != "GET")
        .map(|one| {
            let text = |name: &str| one[name].as_str().unwrap_or_default().to_owned();
            let sent = one["sent"].as_str();
            let sent = sent.and_then(|sent| serde_json::from_str(sent).ok());
            (text("method"), text("url"), sent)
        })
        .collect()
}

#[tokio::test]
async fn each_action_on_gitcafe_writes_and_answers_as_upstream_does() -> anyhow::Result<()> {
    let cases = recorded()?;
    assert!(cases.len() > 30);
    for case in &cases {
        let name = case["name"].as_str().unwrap_or_default();
        let method = case["method"].as_str().unwrap_or_default();
        let fake = Fake::start().await?;
        let stand = Stand::new(std::slice::from_ref(case));
        let listing = listing(&fake, &stand)?;

        let said = call(&listing, method, &case["input"]).await;

        let mut theirs = case["answer"].clone();
        // Said beyond upstream's sentence: a stopped stack may be half landed.
        if name == "a stack that stopped" {
            let detail = theirs["error"]["detail"].as_str().unwrap_or_default();
            let more = "Lower layers may have landed or moved already; look at the stack first.";
            theirs["error"]["detail"] = json!(format!("{detail} {more}"));
        }
        assert_eq!(said, theirs, "{name}");
        assert_eq!(writes(&stand.take()), their_writes(case), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn a_write_gitcafe_did_not_answer_says_it_may_have_been_done() -> anyhow::Result<()> {
    let cases = recorded()?;
    for name in ["merge", "close", "approving", "restacking"] {
        let case = cases.iter().find(|case| case["name"] == name);
        let mut case = case.cloned().unwrap_or_default();
        let asked = case["asked"].as_array_mut().into_iter().flatten();
        for one in asked.filter(|one| one["method"] != "GET") {
            one["reply"] = json!({ "status": 502, "body": "" });
        }
        let fake = Fake::start().await?;
        let stand = Stand::new(std::slice::from_ref(&case));
        let listing = listing(&fake, &stand)?;
        let method = case["method"].as_str().unwrap_or_default();

        let said = call(&listing, method, &case["input"]).await;

        let detail = said["error"]["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("may have been"), "{name}: {said}");
        assert_eq!(writes(&stand.take()).len(), 1, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn nothing_is_merged_for_one_who_may_not() -> anyhow::Result<()> {
    let cases = recorded()?;
    let case = cases.iter().find(|case| case["name"] == "merge");
    let fake = Fake::start().await?;
    let stand = Stand::new(std::slice::from_ref(case.unwrap_or(&Value::Null)));
    let listing = listing(&fake, &stand)?;
    stand.answers("/repos/acme/web/pulls/4", 200, |mut pull| {
        pull["capabilities"] = json!({ "comment": true });
        pull
    });

    let said = call(&listing, "runAction", &four(json!({ "action": "merge" }))).await;

    let detail = said["error"]["detail"].as_str().unwrap_or_default();
    assert!(detail.ends_with("to merge."), "{said}");
    assert!(writes(&stand.take()).is_empty());
    Ok(())
}

/// Times are compared as times: as text, one with a fraction of a second would
/// sort before the whole second it follows, and a row be lost or repeated.
#[tokio::test]
async fn the_list_goes_on_past_times_within_one_second() -> anyhow::Result<()> {
    let text = include_str!("../upstream/expected/gitcafe_write.json");
    let recorded: Value = serde_json::from_str(text)?;
    let pages = recorded["pages"].as_array().cloned().unwrap_or_default();
    assert_eq!(pages.len(), 3);
    let numbers = |said: &Value| -> Vec<u64> {
        let entries = said["ok"]["entries"].as_array().into_iter().flatten();
        entries
            .filter_map(|entry| entry["number"].as_u64())
            .collect()
    };
    for case in &pages {
        let fake = Fake::start().await?;
        let stand = Stand::new(std::slice::from_ref(case));
        let listing = listing(&fake, &stand)?;

        let said = call(&listing, "list", &case["input"]).await;

        assert_eq!(numbers(&said), numbers(&case["answer"]), "{said}");
    }
    Ok(())
}
