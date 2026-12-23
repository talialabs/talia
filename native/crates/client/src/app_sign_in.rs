//! The sign-in of the GitHub App: the server asks GitHub for a code, the person types it there, and
//! the server keeps the session. Nothing here ever holds a token.

use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};

use crate::settings::UPDATE;
use crate::time::{self, Millis};
use crate::{Call, Refusal};

/// The app's own name on GitHub.
pub const APP_NAME: &str = "T3 Code for GitHub";
/// The only host it signs in to.
pub const HOST: &str = "github.com";
pub const INSTALL_URL: &str = "https://github.com/apps/t3-code-for-github/installations/new";
pub const REVOKE_URL: &str = "https://github.com/settings/apps/authorizations";

pub const START: &str = "sourceControl.signInStart";
pub const WAIT: &str = "sourceControl.signInWait";
pub const CANCEL: &str = "sourceControl.signInCancel";

/// GitHub's codes live for 15 minutes; the server says when one has run out.
const WAITS: Duration = Duration::from_secs(20 * 60);

fn input() -> Value {
    json!({ "provider": "github", "host": HOST })
}

/// Begins an attempt, which replaces an older one on the server.
#[must_use]
pub fn start() -> Call {
    Call::change(START, input())
}

/// Answers when the running attempt has ended. It only listens, so after a broken connection it is
/// asked again.
#[must_use]
pub fn wait() -> Call {
    Call::read(WAIT, input()).within(WAITS)
}

#[must_use]
pub fn cancel() -> Call {
    Call::change(CANCEL, input())
}

/// Takes the session of [`HOST`] away. The whole map goes back: the marks of the other hosts keep
/// their sessions.
#[must_use]
pub fn sign_out(settings: &Value) -> Call {
    let mut sessions = settings["sourceControlHosts"]["github"]["signIns"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    sessions.insert(HOST.to_owned(), json!(""));
    let patch = json!({ "sourceControlHosts": { "github": { "signIns": sessions } } });
    Call::change(UPDATE, json!({ "patch": patch }))
}

/// Whether the settings hold a session: only ever a mark.
#[must_use]
pub fn signed_in(settings: &Value) -> bool {
    let session = &settings["sourceControlHosts"]["github"]["signIns"][HOST];
    session.as_str().is_some_and(|mark| !mark.is_empty())
}

/// What the person has to do, as the server said it.
#[derive(Clone, PartialEq, Eq)]
pub struct Prompt {
    /// The code to type on GitHub.
    pub code: String,
    /// The page to type it on: `https` only.
    pub page: String,
    expires: Millis,
}

impl fmt::Debug for Prompt {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.debug_struct("Prompt")
            .field("page", &self.page)
            .finish_non_exhaustive()
    }
}

impl Prompt {
    /// The answer of [`START`]. None when it is not that answer, or its page is not `https`.
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        let text = |name: &str| answer[name].as_str().filter(|text| !text.is_empty());
        let page = text("verificationUri").filter(|page| page.starts_with("https://"))?;
        Some(Self {
            code: text("userCode")?.to_owned(),
            page: page.to_owned(),
            expires: answer["expiresAt"].as_i64()?,
        })
    }

    /// When the code runs out, as the chosen time format writes it.
    #[must_use]
    pub fn expires_at(&self) -> String {
        let Ok(at) = jiff::Timestamp::from_millisecond(self.expires) else {
            return String::new();
        };
        time::of_day(&at.to_zoned_datetime(jiff::tz::TimeZone::system()))
    }
}

/// Why an attempt or the sign-out failed, in the server's words.
#[must_use]
pub fn why(refusal: &Refusal) -> String {
    crate::trackers::why(refusal, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(page: &str) -> Value {
        json!({"userCode": "WDJB-MJHT", "verificationUri": page, "expiresAt": 1_000})
    }

    #[test]
    fn a_prompt_opens_only_an_https_page_and_does_not_print_its_code() {
        assert!(Prompt::read(&answer("http://github.com/login/device")).is_none());
        assert!(Prompt::read(&answer("file:///etc/passwd")).is_none());
        let prompt = Prompt::read(&answer("https://github.com/login/device")).unwrap();
        assert_eq!(prompt.code, "WDJB-MJHT");
        assert!(!format!("{prompt:?}").contains("WDJB"));
    }

    #[test]
    fn signing_out_keeps_the_marks_of_the_other_hosts() {
        let settings = json!({"sourceControlHosts": {"github": {"signIns":
            {"github.com": "••••••", "ghe.example": "••••••"}}}});
        assert!(signed_in(&settings));
        let call = sign_out(&settings);
        assert_eq!(
            call.payload["patch"]["sourceControlHosts"]["github"]["signIns"],
            json!({"github.com": "", "ghe.example": "••••••"})
        );
        assert!(!signed_in(&call.payload["patch"]));
    }
}
