//! The two hosts that are asked over their own REST APIs with a bearer token:
//! `GitCafe` and TanStack Source.

/// Why a host did not answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    MissingTool,
    Unauthenticated,
    RateLimited,
    NotFound,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Forge {
    GitCafe,
    TanStackSource,
}

impl Forge {
    #[must_use]
    pub fn kind(self) -> &'static str {
        match self {
            Self::GitCafe => "gitcafe",
            Self::TanStackSource => "tanstack-source",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::GitCafe => "GitCafe",
            Self::TanStackSource => "TanStack Source",
        }
    }

    /// The only hosts its token is sent to.
    #[must_use]
    pub fn hosts(self) -> &'static [&'static str] {
        match self {
            Self::GitCafe => &["git.cafe", "staging.git.cafe"],
            Self::TanStackSource => &["source.tanstack.com"],
        }
    }

    /// The host of its own that `host` names.
    #[must_use]
    pub fn host(self, host: &str) -> Option<&'static str> {
        let host = talia_prims::js::trim(host).to_lowercase();
        self.hosts().iter().copied().find(|own| *own == host)
    }
}
