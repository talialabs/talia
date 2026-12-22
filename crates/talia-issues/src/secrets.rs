//! The standalone trackers' credentials in the secret store
//! (`IssueTrackerHostLive.ts`): one file for each account,
//! `<state>/secrets/issue-tracker-<kind>[-account-<id>]-token.bin`, written
//! through `talia_settings::SecretFiles` (owner only, replaced atomically).
//!
//! A token leaves this process only in the `Authorization` header of its
//! tracker's requests. [`Token`] does not print, and [`Credential::scrub`]
//! takes it out of whatever a tracker said before anyone else reads that.

use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use talia_settings::{SecretError, SecretFiles};

/// An API key.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// The key itself, for the request header and the secret file.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `Basic <base64 of user:token>`.
    #[must_use]
    pub(crate) fn basic(&self, user: &str) -> String {
        format!("Basic {}", STANDARD.encode(format!("{user}:{}", self.0)))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Token(..)")
    }
}

/// A key and what the tracker must be told beside it (a Jira site and email).
/// The fields are not secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credential {
    pub token: Token,
    pub fields: IndexMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    token: String,
    fields: IndexMap<String, String>,
}

impl Credential {
    /// The text without the key in it, in any form it is sent in.
    #[must_use]
    pub(crate) fn scrub(&self, text: &str) -> String {
        let token = self.token.expose();
        if token.is_empty() || text.is_empty() {
            return text.to_owned();
        }
        let mut forms = vec![token.to_owned()];
        if let Some(email) = self.fields.get("email") {
            let basic = self.token.basic(email.trim());
            forms.push(basic.trim_start_matches("Basic ").to_owned());
        }
        forms.iter().fold(text.to_owned(), |text, form| {
            text.replace(form, "[redacted]")
        })
    }

    /// A key alone is stored as itself, which is how Linear's was saved before
    /// trackers had fields; one with fields as JSON, which no API key reads as.
    fn encode(&self) -> Vec<u8> {
        if self.fields.is_empty() {
            return self.token.expose().as_bytes().to_vec();
        }
        let stored = Stored {
            token: self.token.expose().to_owned(),
            fields: self.fields.clone(),
        };
        talia_json::to_string(&stored)
            .map(String::into_bytes)
            .unwrap_or_default()
    }

    fn decode(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        match serde_json::from_str::<Stored>(&text) {
            Ok(stored) => Self {
                token: Token::new(stored.token),
                fields: stored.fields,
            },
            Err(_) => Self {
                token: Token::new(text.into_owned()),
                fields: IndexMap::new(),
            },
        }
    }
}

/// The name of an account's secret; `None` is the tracker's first account.
fn name(tracker: &str, account: Option<&str>) -> String {
    let kind = URL_SAFE_NO_PAD.encode(tracker);
    match account {
        None => format!("issue-tracker-{kind}-token"),
        Some(account) => format!("issue-tracker-{kind}-account-{account}-token"),
    }
}

/// The accounts' secret files. Read fresh on each call, so a key saved in
/// Settings applies without a restart.
#[derive(Clone)]
pub struct Credentials {
    files: Arc<dyn Fn() -> SecretFiles + Send + Sync>,
}

impl Credentials {
    pub fn new(files: impl Fn() -> SecretFiles + Send + Sync + 'static) -> Self {
        Self {
            files: Arc::new(files),
        }
    }

    async fn blocking<T: Send + 'static>(
        &self,
        tracker: &str,
        account: Option<&str>,
        work: impl FnOnce(&SecretFiles, &str) -> Result<T, SecretError> + Send + 'static,
    ) -> Result<T, SecretError> {
        let files = (self.files)();
        let name = name(tracker, account);
        let failed = name.clone();
        tokio::task::spawn_blocking(move || work(&files, &name))
            .await
            .unwrap_or_else(|error| Err(SecretError::Read(failed, std::io::Error::other(error))))
    }

    /// # Errors
    ///
    /// The file is there and cannot be read, or the account has a name no file
    /// can have.
    pub async fn get(
        &self,
        tracker: &str,
        account: Option<&str>,
    ) -> Result<Option<Credential>, SecretError> {
        let stored = self
            .blocking(tracker, account, |files, name| files.get(name))
            .await?;
        Ok(stored.map(|bytes| Credential::decode(&bytes)))
    }

    /// # Errors
    ///
    /// The file could not be written.
    pub async fn set(
        &self,
        tracker: &str,
        account: Option<&str>,
        credential: &Credential,
    ) -> Result<(), SecretError> {
        let bytes = credential.encode();
        self.blocking(tracker, account, move |files, name| files.set(name, &bytes))
            .await
    }

    /// # Errors
    ///
    /// The file is there and could not be removed.
    pub async fn remove(&self, tracker: &str, account: Option<&str>) -> Result<(), SecretError> {
        self.blocking(tracker, account, |files, name| files.remove(name))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_alone_is_its_own_file_and_fields_make_it_json() {
        let alone = Credential {
            token: Token::new("lin_api_1"),
            fields: IndexMap::new(),
        };
        assert_eq!(alone.encode(), b"lin_api_1");
        assert_eq!(Credential::decode(b"lin_api_1"), alone);
        let with = Credential {
            token: Token::new("k"),
            fields: IndexMap::from([("site".into(), "a.atlassian.net".into())]),
        };
        let bytes = with.encode();
        assert_eq!(
            String::from_utf8_lossy(&bytes),
            r#"{"token":"k","fields":{"site":"a.atlassian.net"}}"#
        );
        assert_eq!(Credential::decode(&bytes), with);
    }

    #[test]
    fn a_key_neither_prints_nor_survives_scrubbing() {
        let credential = Credential {
            token: Token::new("secret-key"),
            fields: IndexMap::from([("email".into(), "a@b.example".into())]),
        };
        assert!(!format!("{credential:?}").contains("secret-key"));
        let basic = credential.token.basic("a@b.example");
        let said = format!("bad key secret-key, header {basic}");
        assert_eq!(
            credential.scrub(&said),
            "bad key [redacted], header Basic [redacted]"
        );
    }

    #[test]
    fn each_account_has_its_own_name_as_upstream_spells_it() {
        assert_eq!(name("linear", None), "issue-tracker-bGluZWFy-token");
        assert_eq!(
            name("jira", Some("a-1")),
            "issue-tracker-amlyYQ-account-a-1-token"
        );
    }
}
