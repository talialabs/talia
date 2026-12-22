//! The sign-ins to MCP servers that an agent runs itself, for the servers this
//! one does not sign in.

use async_trait::async_trait;
use talia_model::ProviderThread;
use talia_prims::js;
use url::Url;

use crate::error::AdapterError;

#[derive(Debug, thiserror::Error)]
pub enum McpSignInError {
    /// The agent's own line, which the person reads.
    #[error("{0}")]
    Refused(String),
    /// Anything else. What it says can hold an address or a token, so it is
    /// not shown.
    #[error(transparent)]
    Adapter(#[from] AdapterError),
}

/// `ProviderAdapterMcpSignIn`, of a live session
/// ([`crate::SessionRuntime::mcp_sign_in`]).
#[async_trait]
pub trait McpSignIn: Send + Sync {
    /// The page to approve on. None when the server needs no sign-in now.
    async fn start(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Option<String>, McpSignInError>;
    /// Hands the agent the address the browser was sent back to.
    async fn complete(
        &self,
        thread: &ProviderThread,
        server: &str,
        callback_url: &str,
    ) -> Result<(), McpSignInError>;
    /// Connects a server signed in to elsewhere again in the running session.
    async fn reconnect(&self, thread: &ProviderThread, server: &str) -> Result<(), McpSignInError>;
}

/// A URL copied from an address bar, which can hide its `http://`
/// (`pastedUrl`). `scheme` is the one it then has.
pub fn pasted_url(value: &str, scheme: &str) -> Option<Url> {
    let pasted = js::trim(value);
    let named = pasted.split_once("://").is_some_and(|(name, _)| {
        let mut rest = name.chars();
        rest.next().is_some_and(|first| first.is_ascii_alphabetic())
            && rest.all(|next| next.is_ascii_alphanumeric() || "+.-".contains(next))
    });
    match named {
        true => Url::parse(pasted),
        false => Url::parse(&format!("{scheme}://{pasted}")),
    }
    .ok()
}

/// The address a sign-in sent the browser back to, as the person pasted it, if
/// it answers this sign-in: the redirect's own address, its one state, and one
/// code or one error (`oauthCallbackUrl`).
pub fn oauth_callback_url(value: &str, redirect_uri: &str, state: &str) -> Option<Url> {
    let expected = Url::parse(redirect_uri).ok()?;
    let callback = pasted_url(value, expected.scheme())?;
    let all = |name: &str| -> Vec<String> {
        let pairs = callback.query_pairs().filter(|(key, _)| key == name);
        pairs.map(|(_, value)| value.into_owned()).collect()
    };
    let (states, codes, errors) = (all("state"), all("code"), all("error"));
    let one = |list: &[String]| list.len() == 1 && !list[0].is_empty();
    let answers = (one(&codes) && errors.is_empty()) || (one(&errors) && codes.is_empty());
    let origin = |url: &Url| url.origin().ascii_serialization();
    let ours = value.encode_utf16().count() <= 16_384
        && origin(&callback) == origin(&expected)
        && callback.path() == expected.path()
        && callback.username().is_empty()
        && callback.password().is_none_or(str::is_empty)
        && callback.fragment().is_none_or(str::is_empty)
        && states == [state]
        && answers;
    ours.then_some(callback)
}
