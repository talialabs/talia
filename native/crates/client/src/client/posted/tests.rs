use serde_json::json;

use super::*;
use crate::commits::refusal_words;

fn refused(status: u16, body: &str) -> Refusal {
    let status = StatusCode::from_u16(status).expect("a status");
    read(status, body.as_bytes()).expect_err("a refusal")
}

#[test]
fn a_refusal_is_said_in_words() {
    let invalid = |more: Value| {
        let mut error = json!({"_tag": "EnvironmentAuthInvalidError", "code": "auth_invalid",
            "reason": "invalid_credential", "traceId": "t"});
        if let Some(why) = more.as_str() {
            error["credentialFailureReason"] = why.into();
        }
        refused(401, &error.to_string()).text
    };
    let expired = "This environment session has expired. Pair this device again.";
    assert_eq!(invalid(json!("session_expired")), expired);
    assert!(invalid(json!("session_revoked")).contains("was revoked"));
    assert!(invalid(json!("of a newer server")).contains("no longer valid"));
    assert!(invalid(Value::Null).contains("no longer valid"));
    let scope = r#"{"_tag":"EnvironmentScopeRequiredError","code":"insufficient_scope",
        "requiredScope":"orchestration:read","traceId":"t"}"#;
    assert_eq!(
        refused(403, scope).text,
        "This request needs the orchestration:read scope, which this client does not have."
    );
    // What a proxy in between says is not of the contract.
    assert_eq!(
        refused(502, "<html>").text,
        "The server answered with 502 Bad Gateway."
    );
    assert_eq!(refused(401, "").text, HttpError::SignInRefused.to_string());
}

#[test]
fn the_hosts_refusal_reads_as_it_does_from_the_socket() {
    let failed = r#"{"_tag":"PullRequestOperationError","operation":"diff","detail":"Not Found"}"#;
    let failed = refused(503, failed);
    assert_eq!(failed.tag, "PullRequestOperationError");
    assert_eq!(refusal_words(&failed), "Not Found");
    let missing = r#"{"_tag":"PullRequestUnavailableError","reason":"cli-missing"}"#;
    assert_eq!(
        refusal_words(&refused(503, missing)),
        "The tool this host is read through is not installed or set up."
    );
    let elsewhere = json!({"_tag": "PullRequestUnavailableError", "host": "git.example",
        "reason": "repository-without-project"});
    assert!(refusal_words(&refused(503, &elsewhere.to_string())).contains("is on git.example"));
}
