//! What of a failure a person may read. A thread shows nothing of an error but
//! what was written for people (`curatedCauseMessages` of `failure.ts`).

use talia_codex_client::{Error, RequestError};
use talia_kernel::Cause;
use talia_provider::failure::{ProcessExited, UserFacing};

use super::Failed;

/// Codex's own words for what a goal or a policy of the company forbids. Any
/// other refusal stays in the log.
fn refusal(error: &RequestError) -> Option<String> {
    regex!(
        GOAL,
        r"^goal objective must (?:not be empty|be at most [0-9]{1,6} characters)$"
    );
    regex!(
        ACCESS,
        r"invalid value for `(approval_policy|sandbox_mode)`: `([A-Za-z]{1,32})(?:\([^`]{0,512}\)| \{[^`]{0,512}\})?` is not in the allowed set "
    );
    regex!(
        PROFILE,
        r"managed requirements do not allow `(:?[A-Za-z][A-Za-z0-9_-]{0,63})`"
    );
    const SWITCH: &str = "which this thread's access mode uses. Switch the thread to an access mode the policy allows.";
    let text = &error.message;
    if error.method.as_deref() == Some("thread/goal/set") && GOAL.is_match(text) {
        return Some(format!("Codex rejected the goal: {text}."));
    }
    if let Some(found) = ACCESS.captures(text) {
        let (key, value) = (&found[1], &found[2]);
        return Some(format!(
            "Codex's managed requirements do not allow `{key}` `{value}`, {SWITCH}"
        ));
    }
    PROFILE.captures(text).map(|found| {
        let profile = &found[1];
        format!(
            "Codex's managed requirements do not allow the `{profile}` permission profile, {SWITCH}"
        )
    })
}

pub(super) fn cause(error: impl Into<Failed>) -> Cause {
    let error = error.into();
    let told = match &error {
        Failed::Retired | Failed::Unresponsive(_) | Failed::GoalTooLong(_) => {
            Some(error.to_string())
        }
        Failed::Codex(Error::Request(refused)) => refusal(refused),
        _ => None,
    };
    if let Some(told) = told {
        tracing::debug!(%error, "Codex failed");
        return talia_kernel::cause(UserFacing(told));
    }
    match error {
        Failed::Adapter(error) => talia_kernel::cause(*error),
        Failed::Codex(Error::Exited {
            code,
            signal,
            stderr,
        }) => {
            tracing::warn!(?code, ?signal, ?stderr, "Codex ended by itself");
            talia_kernel::cause(ProcessExited {
                code,
                signal,
                stderr,
            })
        }
        error => talia_kernel::cause(error),
    }
}

#[cfg(test)]
mod tests {
    use talia_provider::failure::known_message;

    use super::*;

    #[test]
    fn a_person_reads_what_was_written_for_people() {
        let refused = |method: &str, message: &str| {
            let mut error = RequestError::new(-32600, message);
            error.method = Some(method.to_owned());
            let error = cause(Error::from(error));
            known_message(&*error)
        };
        let goal = "goal objective must be at most 4000 characters";
        assert_eq!(
            refused("thread/goal/set", goal).as_deref(),
            Some("Codex rejected the goal: goal objective must be at most 4000 characters.")
        );
        assert_eq!(refused("turn/start", goal), None);
        assert_eq!(
            refused(
                "turn/start",
                "invalid value for `sandbox_mode`: `DangerFullAccess` is not in the allowed set [ReadOnly]"
            )
            .as_deref(),
            Some(
                "Codex's managed requirements do not allow `sandbox_mode` `DangerFullAccess`, which this thread's access mode uses. Switch the thread to an access mode the policy allows."
            )
        );
        assert_eq!(refused("turn/start", "/home/somebody is missing"), None);
        assert!(known_message(&*cause(Failed::Retired)).is_some());
    }
}
