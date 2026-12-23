use talia_store::Error as StoreError;

use crate::dpop::Failure;

/// Why a session that once was good is not any more. The client signs out on
/// these, and only on these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Expired,
    Revoked,
}

/// Why a request was turned away. No text here repeats a credential.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AuthError {
    #[error("no credential")]
    Missing,
    /// The reason is for the log; the client is not told which it was.
    #[error("{0}")]
    Invalid(&'static str),
    #[error("the session has ended")]
    Ended(Ended),
    /// A proof of possession (DPoP) is missing, not wanted or not good.
    #[error("{1}")]
    Proof(Failure, &'static str),
    #[error("could not record a proof: {0}")]
    Record(#[from] std::io::Error),
    #[error("the credential does not grant the requested scopes")]
    ScopeNotGranted,
    #[error("a client cannot revoke its own session")]
    OwnSession,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the server is still starting")]
    Starting,
    #[error("the claims of a token could not be written")]
    Claims,
    /// Something of upstream's that talia leaves out.
    #[error("not supported")]
    Unsupported,
}

impl AuthError {
    /// Whether the credential is to blame, rather than the server.
    pub(crate) fn is_credential(&self) -> bool {
        matches!(
            self,
            Self::Missing | Self::Invalid(_) | Self::Ended(_) | Self::Proof(..)
        )
    }
}

impl AuthError {
    /// The reason for the log, for an error that is the client's: one of a few
    /// fixed texts.
    pub(crate) fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Missing => Some("no credential"),
            Self::Invalid(reason) | Self::Proof(_, reason) => Some(reason),
            Self::Ended(_) => Some("the session has ended"),
            Self::ScopeNotGranted => Some("the credential does not grant the requested scopes"),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for AuthError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

pub(crate) type Result<T, E = AuthError> = std::result::Result<T, E>;
