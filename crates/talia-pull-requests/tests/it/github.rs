//! The client against upstream's recorded decisions (`tests/upstream/github.mjs`).

use std::time::Duration;

use serde_json::{Value, json};
use talia_pull_requests::github::{
    Context, CredentialError, GitHubError, GraphQlProblem, LimitKind, RestRequest, Source,
    api_endpoints, credential_access_hint, environment_token, host_accounts_for, rate_limit_kind,
};

use crate::fake::{Answer, Fake, NOW};

fn expected() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/github.json")).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &Vec<Value> {
    value.as_array().unwrap()
}

#[test]
fn addresses_tokens_and_accounts_are_upstreams() {
    let expected = expected();
    for case in list(&expected["urls"]) {
        let urls = api_endpoints(text(&case["host"]));
        assert_eq!(urls.rest, text(&case["rest"]), "{case}");
        assert_eq!(urls.graphql, text(&case["graphql"]), "{case}");
    }
    for case in list(&expected["tokens"]) {
        let env = |name: &str| case["env"][name].as_str().map(str::to_owned);
        let token = environment_token(text(&case["host"]), &env);
        assert_eq!(token.as_deref(), case["token"].as_str(), "{case}");
    }
    for case in list(&expected["accounts"]) {
        let accounts = host_accounts_for(&case["choice"], case["repository"].as_str());
        assert_eq!(json!(accounts), case["accounts"], "{case}");
    }
}

#[test]
fn rate_limits_are_recognized_as_upstream_does() {
    let expected = expected();
    for case in list(&expected["limits"]) {
        let header = |name: &str| case["headers"][name].as_str().map(str::to_owned);
        let problems = case["graphqlErrors"].as_array().map(|errors| {
            errors
                .iter()
                .map(|e| GraphQlProblem {
                    kind: e["type"].as_str(),
                    message: e["message"].as_str(),
                })
                .collect::<Vec<_>>()
        });
        let status = case["status"].as_u64().unwrap() as u16;
        let kind = rate_limit_kind(status, &header, problems.as_deref(), case["body"].as_str());
        let tag = kind.map(|kind| match kind {
            LimitKind::Primary => "RateLimited",
            LimitKind::Secondary => "SecondaryRateLimited",
        });
        assert_eq!(tag, case["tag"].as_str(), "{case}");
    }
}

#[test]
fn errors_read_as_upstreams() {
    let host = || "github.com".to_owned();
    let op = || "op".to_owned();
    let not_found =
        |errors: &[&str], credential, account: Option<&str>, visible| GitHubError::NotFound {
            host: host(),
            operation: op(),
            errors: errors.iter().map(|e| (*e).to_owned()).collect(),
            credential,
            account: account.map(str::to_owned),
            repository_visible: visible,
        };
    let response = |status, errors: &[&str]| GitHubError::Response {
        host: host(),
        operation: op(),
        status,
        errors: errors.iter().map(|e| (*e).to_owned()).collect(),
        types: Vec::new(),
    };
    let ours: Vec<GitHubError> = vec![
        CredentialError::CliMissing { host: host() }.into(),
        CredentialError::NotSignedIn {
            host: host(),
            account: None,
        }
        .into(),
        CredentialError::NotSignedIn {
            host: host(),
            account: Some("octo".to_owned()),
        }
        .into(),
        CredentialError::HostDisabled { host: host() }.into(),
        CredentialError::CliFailed { host: host() }.into(),
        CredentialError::CliTimeout {
            host: host(),
            seconds: 10,
        }
        .into(),
        GitHubError::Request {
            host: host(),
            operation: op(),
            cause: String::new(),
        },
        GitHubError::Authentication {
            host: host(),
            operation: op(),
        },
        GitHubError::RateLimit {
            host: host(),
            operation: op(),
            retry_at: None,
            resource: None,
        },
        not_found(&[], None, None, false),
        not_found(&[], Some(Source::Gh), Some("octo"), false),
        not_found(&["a", "b"], Some(Source::Env), None, false),
        not_found(&["a"], None, None, true),
        response(502, &[]),
        response(200, &["a", "b (at c)"]),
        GitHubError::Paused {
            host: host(),
            resource: None,
            retry_at: NOW + 1234,
        },
    ];
    let expected = expected();
    let theirs = list(&expected["errors"]);
    assert_eq!(ours.len(), theirs.len());
    for (ours, theirs) in ours.iter().zip(theirs) {
        assert_eq!(ours.tag(), text(&theirs["tag"]));
        assert_eq!(ours.to_string(), text(&theirs["message"]));
    }
    for case in list(&expected["hints"]) {
        let source = match case["source"].as_str() {
            Some("gh") => Some(Source::Gh),
            Some("settings") => Some(Source::Settings),
            Some("env") => Some(Source::Env),
            _ => None,
        };
        let hint = credential_access_hint("github.com", source, case["account"].as_str());
        assert_eq!(hint, text(&case["text"]));
    }
}

/// The app shows these with its own name, and its test has them from this file
/// (`native/crates/client/src/own_words.rs`).
#[test]
fn what_github_does_not_find_is_what_the_app_knows() {
    let sources = [
        Some(Source::Gh),
        Some(Source::Settings),
        Some(Source::Env),
        Some(Source::App),
        None,
    ];
    let mut ours = Vec::new();
    for errors in [vec![], vec!["a".to_owned(), "b".to_owned()]] {
        for credential in sources {
            for account in [None, Some("octo".to_owned())] {
                let error = GitHubError::NotFound {
                    host: "github.com".to_owned(),
                    operation: "read".to_owned(),
                    errors: errors.clone(),
                    credential,
                    account,
                    repository_visible: false,
                };
                ours.push(error.to_string());
            }
        }
    }
    let known: Vec<String> = serde_json::from_str(include_str!(
        "../../../../native/crates/client/src/own_words/not_found.json"
    ))
    .unwrap();
    assert_eq!(ours, known);
}

#[tokio::test]
async fn a_run_of_requests_is_refused_and_paused_as_upstream_does() -> anyhow::Result<()> {
    let expected = expected();
    for run in list(&expected["runs"]) {
        let name = text(&run["name"]);
        let fake = Fake::start().await?;
        let github = fake.github();
        let steps = list(&run["steps"]);
        for (step, theirs) in steps.iter().zip(list(&run["outcomes"])) {
            if let Some(millis) = step["advance"].as_u64() {
                fake.clock.advance(Duration::from_millis(millis)).await;
            }
            fake.server.drop_queued();
            fake.server.queue(Answer::recorded(&step["answer"]));
            let context = Context::new("github.com", "op").interactive(step["interactive"] == true);
            let mut request = RestRequest::get("x");
            request.if_none_match = (step["etag"] == true).then(|| "\"e\"".to_owned());
            let mut outcome = match github.rest(&context, request).await {
                Ok(response) => json!({ "status": response.status }),
                Err(error) => {
                    let mut outcome = json!({ "tag": error.tag(), "message": error.to_string() });
                    let retry_at = match error {
                        GitHubError::RateLimit { retry_at, .. } => retry_at,
                        GitHubError::Paused { retry_at, .. } => Some(retry_at),
                        _ => None,
                    };
                    if let Some(retry_at) = retry_at {
                        outcome["retryAt"] = retry_at.into();
                    }
                    outcome
                }
            };
            outcome["sent"] = (!fake.server.drop_queued()).into();
            assert_eq!(&outcome, theirs, "{name}: {step}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_token_of_gh_is_sent_and_kept() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let github = fake.github();
    for _ in 0..2 {
        fake.server.queue(Answer::ok(&json!({})));
        let context = Context::new("github.com", "op");
        github.rest(&context, RestRequest::get("/user")).await?;
    }
    let seen = fake.server.seen();
    assert_eq!(seen[0].path, "/user");
    assert_eq!(seen[0].header("authorization"), Some("Bearer test-token"));
    assert_eq!(seen[0].header("x-github-api-version"), Some("2022-11-28"));
    assert_eq!(
        seen[0].header("accept"),
        Some("application/vnd.github+json")
    );
    // One look at the active login, the token, and the login again.
    assert_eq!(
        fake.gh_calls(),
        [
            "config get user --host github.com",
            "auth token --hostname github.com",
            "config get user --host github.com",
        ]
    );
    // After five minutes `gh` is asked again.
    fake.clock.advance(Duration::from_secs(301)).await;
    let credential = github.credential("github.com", None).await?;
    assert_eq!(credential.account.as_deref(), Some("octo"));
    assert_eq!(credential.source, Source::Gh);
    assert_eq!(fake.gh_calls().len(), 6);
    Ok(())
}

#[tokio::test]
async fn a_missing_login_is_remembered_briefly() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let signed_out = fake.dir.path().join("signed-out");
    std::fs::write(&signed_out, "")?;
    let github = fake.github();
    let error = github.credential("github.com", None).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "No GitHub credential for github.com: run `gh auth login --hostname github.com`."
    );
    std::fs::remove_file(&signed_out)?;
    assert!(github.credential("github.com", None).await.is_err());
    fake.clock.advance(Duration::from_secs(11)).await;
    assert!(github.credential("github.com", None).await.is_ok());
    Ok(())
}
