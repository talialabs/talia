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
    /// The device has to be approved here first. Holds the id of its code.
    #[error("the device waits for approval")]
    Waiting(String),
    /// A device asked this server to let it in without the account service, which is there.
    #[error("Talia Connect can be reached")]
    ServiceIsThere,
    /// What goes on without the account service lets nobody in, itself for longer neither.
    #[error("the session goes on without Talia Connect and cannot give access")]
    WithoutService,
    /// It came to the port that is open at home for the devices of the account.
    #[error("only a device of the Talia Connect account gets in here")]
    AccountOnly,
    /// Nothing encrypts the way there, and the code would let in whoever reads it first.
    #[error("only a code for the key of whoever asks is made here")]
    CodeForAnybody,
    #[error("a client cannot revoke its own session")]
    OwnSession,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the server is still starting")]
    Starting,
    #[error("the claims of a token could not be written")]
    Claims,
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
            Self::Waiting(_) => Some("the device waits for approval"),
            Self::ServiceIsThere => Some("Talia Connect can be reached"),
            Self::AccountOnly => Some("not a device of the account, at the port for those"),
            Self::CodeForAnybody => Some("a code that is not for a key, at the port at home"),
            Self::WithoutService => Some("a session without Talia Connect cannot give access"),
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
