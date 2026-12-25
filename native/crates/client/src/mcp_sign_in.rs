//! The sign-in an MCP server needs before the agent can use it (`McpSignInCard.tsx`).
//!
//! The address the browser ends on holds a code. It goes into one request, [`COMPLETE`], and
//! nowhere else.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::client::Call;
use crate::time::{self, Millis};
use crate::wire::TurnItem;

pub const START: &str = "provider.mcpSignIn.start";
pub const COMPLETE: &str = "provider.mcpSignIn.complete";
pub const SERVERS: &str = "mcpGateway.servers";

/// `McpSignInCompleteInput.callbackUrl`.
const CALLBACK_MAX: usize = 16_384;
/// The server asks the MCP server while it answers.
const SLOW: std::time::Duration = std::time::Duration::from_secs(120);

/// A notice that names a server which needs a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub thread: String,
    pub provider_thread: String,
    pub server: String,
    /// When it was raised. A sign-in from before does not answer it.
    pub at: Millis,
}

#[derive(Deserialize)]
struct Notice {
    server: String,
    #[serde(default)]
    requested: bool,
}

/// The sign-in of a notice, and whether the agent asks for it: that is a card, the others are
/// lines with something to press.
pub(crate) fn read(item: &TurnItem) -> Option<(Asked, bool)> {
    let notice = Notice::deserialize(&item.mcp_sign_in).ok()?;
    let asked = Asked {
        thread: item.thread_id.clone(),
        provider_thread: item.provider_thread_id.clone()?,
        server: notice.server,
        at: item
            .updated_at
            .as_deref()
            .and_then(time::millis)
            .unwrap_or_default(),
    };
    Some((asked, notice.requested))
}

impl Asked {
    #[must_use]
    pub fn name(&self) -> &str {
        display_name(&self.server)
    }

    fn payload(&self) -> Value {
        json!({
            "threadId": self.thread,
            "providerThreadId": self.provider_thread,
            "server": self.server,
        })
    }

    #[must_use]
    pub fn start(&self) -> Call {
        Call::change(START, self.payload()).within(SLOW)
    }

    /// Nothing when there is no address to send, or it is longer than the server takes.
    #[must_use]
    pub fn complete(&self, callback: &str) -> Option<Call> {
        let callback = callback.trim();
        if callback.is_empty() || callback.encode_utf16().count() > CALLBACK_MAX {
            return None;
        }
        let mut payload = self.payload();
        payload["callbackUrl"] = callback.into();
        Some(Call::change(COMPLETE, payload).within(SLOW).private())
    }
}

/// `formatMcpServerDisplayName`: without what a plugin's server has before its name.
#[must_use]
pub fn display_name(server: &str) -> &str {
    let trimmed = server.trim();
    let starts = |text: &str| text.starts_with(|c: char| c != ':' && !c.is_whitespace());
    let Some(rest) = trimmed.strip_prefix("plugin:") else {
        return trimmed;
    };
    match rest.split_once(':') {
        Some((plugin, server)) if !plugin.is_empty() && starts(server) => server.trim(),
        None if starts(rest) => rest.trim(),
        _ => trimmed,
    }
}

/// The page to approve on; none when the server is signed in already.
#[must_use]
pub fn authorization_url(answer: &Value) -> Option<&str> {
    answer["authorizationUrl"].as_str()
}

#[must_use]
pub fn signed_in_at(answer: &Value) -> Option<Millis> {
    answer["signedInAt"].as_str().and_then(time::millis)
}

/// What Settings → Tools knows of the servers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gateway {
    enabled: bool,
    servers: Vec<Listed>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Listed {
    name: String,
    summary: String,
    signed_in: bool,
}

#[must_use]
pub fn servers() -> Call {
    Call::read(SERVERS, json!({})).within(SLOW)
}

impl Gateway {
    #[must_use]
    pub fn read(answer: &Value) -> Self {
        let servers = answer["servers"].as_array().into_iter().flatten();
        Self {
            enabled: answer["enabled"] == json!(true),
            servers: servers
                .filter_map(|server| {
                    Some(Listed {
                        name: server["name"].as_str()?.to_owned(),
                        summary: server["summary"].as_str().unwrap_or_default().to_owned(),
                        signed_in: server["signIn"] == "signed-in",
                    })
                })
                .collect(),
        }
    }

    fn listed(&self, server: &str) -> Option<&Listed> {
        self.servers.iter().find(|one| one.name == server)
    }

    /// Its address or command line, never a secret.
    #[must_use]
    pub fn summary(&self, server: &str) -> Option<&str> {
        let listed = self.listed(server)?;
        Some(listed.summary.as_str()).filter(|summary| !summary.is_empty())
    }

    /// Another client may have signed in. That grant serves this thread only through the gateway.
    #[must_use]
    pub fn signed_in(&self, server: &str) -> bool {
        self.enabled && self.listed(server).is_some_and(|one| one.signed_in)
    }
}

#[cfg(test)]
mod tests;
