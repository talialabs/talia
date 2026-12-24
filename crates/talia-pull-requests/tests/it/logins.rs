//! Which login each read of a repository is made as, where Settings choose one
//! for the repository, and whose answers are held: against what upstream asked
//! GitHub and answered (`record.sh logins`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::branch::git_driver;
use crate::fake::{Answer, Chosen, Fake, Seen, operation};
use crate::list::{Projects, differ, project};

/// One run of the server, with nothing held yet.
fn started(fake: &Fake, chosen: &Chosen) -> anyhow::Result<Arc<Listing>> {
    let projects = vec![project("app", "Acme/App")?, project("tool", "Acme/Tool")?];
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(projects));
    Ok(Arc::new(Listing::new(
        fake.github_as(chosen)?,
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    )))
}

async fn read(listing: &Arc<Listing>, method: &str, input: &Value) -> Value {
    let answer = match method {
        "list" => listing.list(input).await,
        "listStats" => listing.list_stats(input).await,
        "activity" => listing.activity(input).await,
        "detail" => listing.detail(input).await,
        "checks" => listing.checks(input).await,
        "preview" => listing.preview(input).await,
        "diff" => listing.diff(input).await,
        "diffFileContents" => listing.diff_file_contents(input).await,
        "threadComments" => listing.thread_comments(input).await,
        "filterOptions" => listing.filter_options(input).await,
        "filesViewed" => listing.files_viewed(input).await,
        "changeBreakdown" => listing.change_breakdown(input).await,
        "stack" => listing.stack(input).await,
        "artifacts" => listing.artifacts(input).await,
        other => panic!("no read {other}"),
    };
    listing.settled().await;
    match answer {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    }
}

/// Answers a login's requests as the recorder did, and no other login's.
fn replay(exchanges: Value) -> impl FnMut(&Seen) -> Option<Answer> {
    move |seen| {
        let found = exchanges.as_array()?.iter().find(|exchange| {
            let request = &exchange["request"];
            let accept = request["accept"].as_str();
            exchange["login"] == seen.login()
                && request["path"] == seen.path.as_str()
                && operation(&seen.path, &request["body"]) == seen.operation()
                && request["body"]["variables"] == seen.body["variables"]
                && accept.is_none_or(|accept| seen.header("accept") == Some(accept))
        })?;
        let body = &found["reply"]["body"];
        Some(Answer {
            status: found["reply"]["status"].as_u64().unwrap_or(200) as u16,
            headers: Vec::new(),
            body: body
                .as_str()
                .map_or_else(|| body.to_string(), str::to_owned),
        })
    }
}

/// The logins and what they asked, each once: what is asked again after a
/// refusal is not this test's.
fn asked<'a>(requests: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<String> {
    let mut asked: Vec<String> = requests
        .map(|(login, what)| format!("{login} {what}"))
        .collect();
    asked.sort();
    asked.dedup();
    asked
}

/// An answer without the moments it was read at, and without the sentence about
/// the account that upstream adds to a project it could not read (talia does
/// not yet).
fn timeless(mut answer: Value) -> Value {
    fn clear(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.shift_remove("observedAt");
                if let Some(Value::String(message)) = fields.get_mut("message")
                    && let Some(end) = message.find(" T3 Code used the ")
                {
                    message.truncate(end);
                }
                fields.values_mut().for_each(clear);
            }
            Value::Array(items) => items.iter_mut().for_each(clear),
            _ => {}
        }
    }
    clear(&mut answer);
    answer
}

fn recorded() -> anyhow::Result<Vec<Value>> {
    let recorded = include_str!("../upstream/expected/logins.json");
    Ok(serde_json::from_str(recorded)?)
}

#[tokio::test]
async fn a_repository_is_read_as_the_login_chosen_for_it() -> anyhow::Result<()> {
    compare(&recorded()?, false).await
}

/// The list and the counts while the choice changes and one server runs on: as
/// a login each, one for both, one for the first alone, and a login each again.
#[tokio::test]
async fn what_one_login_read_is_not_shown_to_another() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let mut runs = recorded.split(|step| step["step"] == "start");
    let _nothing = runs.next();
    let runs: Vec<&[Value]> = runs.take(3).collect();
    compare(&[runs.concat(), runs[0].to_vec()].concat(), true).await
}

/// Makes the steps, on one server after another as recorded or on a single one,
/// and compares who asked what and what was answered.
async fn compare(steps: &[Value], single: bool) -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let chosen = Chosen::default();
    let mut listing = started(&fake, &chosen)?;
    let mut before: Vec<String> = Vec::new();
    let mut wrong = Vec::new();
    for step in steps {
        match step["step"].as_str() {
            Some("start") => {
                listing = started(&fake, &chosen)?;
                before.clear();
                continue;
            }
            Some("choose") => {
                chosen.choose(step["repositories"].clone());
                continue;
            }
            _ => {}
        }
        let name = step["name"].as_str().unwrap_or_default();
        let method = step["method"].as_str().unwrap_or_default();
        fake.server.take_seen();
        fake.server.handle(replay(step["exchanges"].clone()));
        let answer = read(&listing, method, &step["input"]).await;
        let seen = fake.server.take_seen();
        let ours = asked(seen.iter().map(|seen| (seen.login(), seen.operation())));
        let exchanges = step["exchanges"].as_array().unwrap();
        let theirs = asked(exchanges.iter().map(|exchange| {
            let request = &exchange["request"];
            let path = request["path"].as_str().unwrap_or_default();
            let login = exchange["login"].as_str().unwrap_or_default();
            (login, operation(path, &request["body"]))
        }));
        // What is asked a second time may be held here and not upstream, or the
        // other way about; it is never asked as somebody else.
        let again = name.ends_with("again");
        let new = |one: &&String| !before.contains(one);
        let right = match single || again {
            true => {
                ours.iter()
                    .all(|one| theirs.contains(one) || (again && !new(&one)))
                    && theirs.iter().filter(new).all(|one| ours.contains(one))
            }
            false => ours == theirs,
        };
        if !right {
            wrong.push(format!("{name}: asked {ours:#?}, not {theirs:#?}"));
        }
        before.extend(theirs);
        let (answer, expected) = (timeless(answer), timeless(step["answer"].clone()));
        let mut differences = Vec::new();
        differ("", &answer, &expected, &mut differences);
        // The recorded upstream is older than the pages talia answers, which know
        // the times of a check and other fields of a report, and no `cause`.
        let newer = |at: &str| {
            let field = at.rsplit('/').next().unwrap_or_default();
            match method {
                "detail" | "checks" => ["startedAt", "completedAt"].contains(&field),
                "artifacts" => at.starts_with("/ok/items/"),
                _ => at == "/error/cause",
            }
        };
        differences.retain(|difference| {
            let at = difference.split(": ").next().unwrap_or_default();
            !(difference.contains("\"(absent)\"") && newer(at))
        });
        if !differences.is_empty() {
            wrong.push(format!("{name}: {differences:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A page of the list that finds nothing, and who asked for it.
async fn searched(fake: &Fake, listing: &Listing) -> Vec<String> {
    fake.server.take_seen();
    let listed = listing.list(&json!({ "state": "open" })).await;
    assert!(listed.is_ok(), "{listed:?}");
    let seen = fake.server.take_seen();
    let searches = seen.iter().filter(|seen| seen.path == "/graphql");
    asked(searches.map(|seen| {
        let q = seen.body["variables"]["q"].as_str().unwrap_or_default();
        let of = q.split(' ').find(|word| word.starts_with("repo:"));
        (seen.login(), of.unwrap_or(seen.operation()))
    }))
}

fn nothing_found(seen: &Seen) -> Option<Answer> {
    Some(Answer::ok(&match seen.path.as_str() {
        "/user" => json!({ "id": 1, "login": seen.login() }),
        _ => json!({ "data": {
            "search": { "nodes": [], "pageInfo": { "hasNextPage": false, "endCursor": null } },
            "repository": { "pullRequests": {
                "nodes": [], "pageInfo": { "hasNextPage": false, "endCursor": null },
            } },
        } }),
    }))
}

/// The same two logins, each now for the other repository.
#[tokio::test]
async fn a_list_is_read_again_when_two_logins_change_places() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let chosen = Chosen::default();
    let listing = started(&fake, &chosen)?;
    fake.server.handle(nothing_found);
    let either = [("worker", "hubot"), ("hubot", "worker")];
    for (app, tool) in either {
        chosen.choose(json!({ "acme/app": app, "acme/tool": tool }));
        let asked = searched(&fake, &listing).await;
        for one in [
            format!("{app} repo:Acme/App"),
            format!("{tool} repo:Acme/Tool"),
        ] {
            assert!(asked.contains(&one), "{one} is not in {asked:?}");
        }
        assert!(searched(&fake, &listing).await.is_empty());
    }
    Ok(())
}

/// The accounts change in Settings while GitHub takes its time over a list.
#[tokio::test]
async fn a_list_begun_before_the_accounts_changed_is_not_held() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let chosen = Chosen::default();
    chosen.choose(json!({ "acme/app": "worker", "acme/tool": "worker" }));
    let listing = started(&fake, &chosen)?;
    fake.server.handle(nothing_found);
    let mut search = fake.server.hold(|seen| seen.path == "/graphql");
    let begun = Arc::clone(&listing);
    let begun = tokio::spawn(async move { begun.list(&json!({ "state": "open" })).await });
    (&mut search.arrived).await?;
    listing.invalidate();
    search.release();
    assert!(begun.await?.is_ok());
    assert!(!searched(&fake, &listing).await.is_empty());
    assert!(searched(&fake, &listing).await.is_empty());
    Ok(())
}

/// The watcher's short look at a pull request, which no page asks for.
#[tokio::test]
async fn a_pull_request_is_watched_as_the_login_chosen_for_it() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let chosen = Chosen::default();
    chosen.choose(json!({ "acme/app": "worker" }));
    let listing = started(&fake, &chosen)?;
    fake.server
        .handle(|_| Some(Answer::ok(&json!({ "data": { "repository": null } }))));
    for (project, repository) in [("app", "Acme/App"), ("tool", "Acme/Tool")] {
        let of = json!({ "projectId": project, "repository": repository, "number": 7 });
        // Only who asks is looked at.
        let _nothing = listing.watch_fingerprint(&of).await;
    }
    let seen = fake.server.take_seen();
    let asked: Vec<_> = seen.iter().map(|s| (s.login(), s.operation())).collect();
    let what = "PullRequestWatchFingerprint";
    assert_eq!(asked, [("worker", what), ("octo", what)]);
    Ok(())
}
