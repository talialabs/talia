//! A key that does not print.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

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
    pub fn basic(&self, user: &str) -> String {
        format!("Basic {}", STANDARD.encode(format!("{user}:{}", self.0)))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Token(..)")
    }
}
