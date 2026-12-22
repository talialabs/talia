//! What a failed or repeated request of an agent is shown as
//! (`acpRegistryPromptFailure`, `registerMistralVibeAcpExtensions`).

use serde_json::Value;
use talia_acp::error::{AcpError, INTERNAL_ERROR};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::ProviderFailure;
use talia_provider::failure::{FailureInput, provider_failure};

use crate::settings::Instance;

/// Mistral Vibe's own code for a rate limit.
const VIBE_RATE_LIMITED: i64 = -31001;

/// A prompt the agent answered with an error: its own words and code.
pub(crate) fn refused(instance: &Instance, error: &AcpError) -> Option<ProviderFailure> {
    let AcpError::Request { code, message, .. } = error else {
        return None;
    };
    let limited = instance.is_vibe() && *code == VIBE_RATE_LIMITED;
    Some(provider_failure(FailureInput {
        message: Some(message),
        code: Some(&code.to_string()),
        class: Some(match limited {
            true => FailureClass::UsageLimit,
            false => FailureClass::ProviderError,
        }),
        ..FailureInput::default()
    }))
}

/// Copilot keeps failing every prompt with these until its process is replaced
/// (`isCopilotLostSessionError`). Older ones give the cause in the data, the
/// later in the message.
pub(crate) fn lost_session(error: &AcpError) -> bool {
    const MARKERS: [&str; 2] = [
        "session event delivery failed: session not found: ",
        "session lock unavailable during is_session_generation_current: acquisition timed out",
    ];
    let AcpError::Request {
        code: INTERNAL_ERROR,
        message,
        data,
    } = error
    else {
        return false;
    };
    let details = data.as_ref().and_then(|data| data["details"].as_str());
    [Some(message.as_str()), details]
        .into_iter()
        .flatten()
        .any(|text| MARKERS.iter().any(|marker| text.contains(marker)))
}

/// Mistral Vibe's notice that it waits and asks again: the session, and why.
pub(crate) fn retrying(
    instance: &Instance,
    method: &str,
    params: &Value,
) -> Option<(String, ProviderFailure)> {
    if method != "_session/retrying" || !instance.is_vibe() {
        return None;
    }
    let class = match params["category"].as_str()? {
        "rate_limited" => FailureClass::UsageLimit,
        "unknown" => FailureClass::ProviderError,
        "server_error" | "timed_out" | "connection" => FailureClass::TransportError,
        _ => return None,
    };
    let failure = provider_failure(FailureInput {
        message: Some(params["detail"].as_str()?),
        class: Some(class),
        retryable: Some(true),
        ..FailureInput::default()
    });
    Some((params["sessionId"].as_str()?.to_owned(), failure))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use talia_claude_cli::Env;

    use super::*;

    fn instance(config: Value) -> Instance {
        let entry = json!({ "config": config });
        Instance::read(&entry, &Env::default(), "/home".as_ref()).unwrap()
    }

    fn vibe() -> Instance {
        instance(json!({"agentId": "mistral-vibe"}))
    }

    #[test]
    fn a_refusal_keeps_the_agents_words_and_code() {
        let limit = AcpError::request(VIBE_RATE_LIMITED, "Rate limit reached.");
        let shown = refused(&vibe(), &limit).unwrap();
        assert_eq!(shown.message.as_str(), "Rate limit reached.");
        assert_eq!(shown.code.as_ref().map(|it| it.as_str()), Some("-31001"));
        assert_eq!(shown.class, FailureClass::UsageLimit);
        // The code is Vibe's own.
        let other = instance(json!({"agentId": "gemini"}));
        let shown = refused(&other, &limit).unwrap();
        assert_eq!(shown.class, FailureClass::ProviderError);
        assert!(refused(&vibe(), &AcpError::Ended).is_none());
    }

    #[test]
    fn a_lost_session_of_copilot_is_known_by_what_it_says() {
        let lost = "session event delivery failed: session not found: abc";
        assert!(lost_session(&AcpError::request(INTERNAL_ERROR, lost)));
        let in_data = AcpError::Request {
            code: INTERNAL_ERROR,
            message: "Internal error".to_owned(),
            data: Some(json!({"details": lost})),
        };
        assert!(lost_session(&in_data));
        assert!(!lost_session(&AcpError::request(-32000, lost)));
        assert!(!lost_session(&AcpError::request(
            INTERNAL_ERROR,
            "Rate limit."
        )));
        assert!(!lost_session(&AcpError::Ended));
    }

    #[test]
    fn only_vibe_is_heard_when_it_says_that_it_asks_again() {
        let notice = |category: &str| json!({"sessionId": "native-1", "category": category, "detail": "Slow down."});
        let heard = |category: &str| {
            let heard = retrying(&vibe(), "_session/retrying", &notice(category));
            heard.map(|(session, failure)| {
                assert_eq!(
                    (session.as_str(), failure.message.as_str()),
                    ("native-1", "Slow down.")
                );
                assert_eq!(failure.retryable, Some(true));
                failure.class
            })
        };
        assert_eq!(heard("rate_limited"), Some(FailureClass::UsageLimit));
        assert_eq!(heard("connection"), Some(FailureClass::TransportError));
        assert_eq!(heard("unknown"), Some(FailureClass::ProviderError));
        assert_eq!(heard("something else"), None);
        let local = json!({"source": "local", "commandPath": "/usr/bin/Vibe-ACP"});
        let local = instance(local);
        assert!(retrying(&local, "_session/retrying", &notice("unknown")).is_some());
        let other = instance(json!({"agentId": "gemini"}));
        assert!(retrying(&other, "_session/retrying", &notice("unknown")).is_none());
        assert!(retrying(&vibe(), "_session/other", &notice("unknown")).is_none());
    }
}
