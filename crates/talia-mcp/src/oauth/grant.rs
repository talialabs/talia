//! What a sign-in gives, where it is kept, and whom it may be used with
//! (`McpClientOAuth.ts`, `StoredToken` to `grantMatches`).
//!
//! A grant is one file of the secret store, readable only by its owner, named
//! after the server's name **and** URL: each file is written and removed on its
//! own, so saving one grant never touches another.

use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use talia_contracts::{McpServerOAuth, McpServerTransport};
use talia_provider::McpServer;
use talia_settings::{SecretError, SecretFiles};
use url::Url;

/// A grant as it is stored. **Never logged**: it has no `Debug`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Grant {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<f64>,
    pub token_endpoint: String,
    pub client_id: String,
    /// Only a secret the server issued at registration; a registered client's
    /// stays in settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issued_client_secret: Option<String>,
    /// The client came from settings, so its secret is read from there and
    /// only for this client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_client: Option<bool>,
    /// The authorization server that issued the grant; refresh only goes to
    /// its token endpoint.
    pub issuer: String,
    /// The token endpoint takes the client secret only as HTTP Basic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basic_auth: Option<bool>,
    pub resource: String,
    /// The server's URL when it was signed in; a changed URL needs a new
    /// sign-in.
    pub url: String,
}

/// The server's address; `None` for one that is run as a command.
pub(super) fn url_of(server: &McpServer) -> Option<&str> {
    match &server.transport {
        McpServerTransport::McpHttpTransport(http) => Some(&http.url),
        McpServerTransport::McpStdioTransport(_) => None,
    }
}

pub(super) fn configured_oauth(server: &McpServer) -> Option<&McpServerOAuth> {
    match &server.transport {
        McpServerTransport::McpHttpTransport(http) => http.oauth.as_ref(),
        McpServerTransport::McpStdioTransport(_) => None,
    }
}

pub(super) fn configured_secret(server: &McpServer) -> Option<&str> {
    let secret = configured_oauth(server)?.client_secret.as_ref()?;
    Some(secret.value.as_str()).filter(|value| !value.is_empty())
}

/// Name and URL: two projects can give one name different servers, each with
/// its own grant.
pub(super) fn key_of(server: &McpServer) -> String {
    let url = url_of(server).unwrap_or_default();
    let digest = Sha256::digest(format!("{}\0{url}", server.name).as_bytes());
    let hex: String = (digest.iter().take(16))
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("mcp-client-oauth-{hex}")
}

/// Equal as identifiers: RFC 8414 and 9728 compare them exactly, a trailing
/// slash aside.
pub(super) fn same_identifier(left: &str, right: &str) -> bool {
    let bare = |text: &str| text.strip_suffix('/').unwrap_or(text).to_owned();
    bare(left) == bare(right)
}

fn same_origin(left: &str, right: &str) -> bool {
    match (Url::parse(left), Url::parse(right)) {
        (Ok(left), Ok(right)) => left.origin() == right.origin(),
        _ => false,
    }
}

/// Where a client from settings may sign in: the issuer pinned in settings,
/// else, when it has a secret, only the server's own origin. Discovery alone
/// never decides where a secret goes.
pub(super) fn configured_issuer_allowed(server: &McpServer, issuer: &str) -> bool {
    if let Some(pinned) = configured_oauth(server).and_then(|oauth| oauth.issuer.as_deref()) {
        return same_identifier(pinned, issuer);
    }
    match url_of(server) {
        Some(url) if configured_secret(server).is_some() => same_origin(issuer, url),
        _ => true,
    }
}

/// A client secret from settings goes only to the issuer's own origin or the
/// exact endpoint pinned in settings. Without one, everything sent there came
/// from that issuer, so the token endpoint its verified metadata names is
/// trusted.
pub(super) fn token_endpoint_trusted(server: &McpServer, issuer: &str, endpoint: &str) -> bool {
    let pinned = configured_oauth(server).and_then(|oauth| oauth.token_endpoint.as_deref());
    // Exactly the pinned address: secrets go where the request goes, slash and
    // all.
    if let Some(pinned) = pinned {
        return Url::parse(pinned).is_ok_and(|pinned| pinned.as_str() == endpoint);
    }
    configured_secret(server).is_none() || same_origin(endpoint, issuer)
}

/// A grant serves the client and endpoints it was issued for: a settings
/// change of client, issuer or token endpoint retires it before anything is
/// sent with it.
pub(super) fn grant_matches(
    server: &McpServer,
    configured_client: bool,
    client_id: &str,
    issuer: &str,
    token_endpoint: &str,
) -> bool {
    if !token_endpoint_trusted(server, issuer, token_endpoint) {
        return false;
    }
    let configured = configured_oauth(server);
    if !configured_client {
        return configured.is_none();
    }
    configured.is_some_and(|oauth| oauth.client_id.as_str() == client_id)
        && configured_issuer_allowed(server, issuer)
}

impl Grant {
    /// Whether this grant may be used with the server as it is configured now:
    /// the same URL, and [`grant_matches`].
    pub(super) fn serves(&self, server: &McpServer) -> bool {
        url_of(server) == Some(self.url.as_str())
            && grant_matches(
                server,
                self.configured_client == Some(true),
                &self.client_id,
                &self.issuer,
                &self.token_endpoint,
            )
    }

    /// The client secret to send; only for a grant that [serves](Self::serves)
    /// the server.
    pub(super) fn client_secret<'a>(&'a self, server: &'a McpServer) -> Option<&'a str> {
        let configured = || match self.configured_client {
            Some(true) => configured_secret(server),
            _ => None,
        };
        self.issued_client_secret.as_deref().or_else(configured)
    }
}

/// The grants of one state folder.
#[derive(Clone)]
pub(super) struct Grants(SecretFiles);

impl Grants {
    pub(super) fn new(state_dir: &Path) -> Self {
        Self(SecretFiles::new(state_dir))
    }

    /// `None` when none is stored, or it cannot be read.
    pub(super) async fn read(&self, key: &str) -> Option<Grant> {
        let (files, name) = (self.0.clone(), key.to_owned());
        let bytes = tokio::task::spawn_blocking(move || files.get(&name)).await;
        serde_json::from_slice(&bytes.ok()?.ok()??).ok()
    }

    /// Replaces the file through a temporary one, so a reader sees the old
    /// grant or the new one.
    pub(super) async fn write(&self, key: &str, grant: &Grant) -> bool {
        let Ok(bytes) = serde_json::to_vec(grant) else {
            return false;
        };
        let (files, name) = (self.0.clone(), key.to_owned());
        let written = tokio::task::spawn_blocking(move || files.set(&name, &bytes)).await;
        matches!(written, Ok(Ok(())))
    }

    /// Removes the grant; `false` when it is still there.
    pub(super) async fn remove(&self, key: &str) -> bool {
        let (files, name) = (self.0.clone(), key.to_owned());
        let removed: Result<Result<(), SecretError>, _> =
            tokio::task::spawn_blocking(move || files.remove(&name)).await;
        // The person only reads that the sign-out failed; the log says why. A
        // grant's name is a digest, and these errors hold nothing of its file.
        match removed {
            Ok(Ok(())) => true,
            Ok(Err(cause)) => {
                tracing::warn!(?cause, "could not remove a sign-in to an MCP server");
                false
            }
            Err(cause) => {
                tracing::warn!(%cause, "could not remove a sign-in to an MCP server");
                false
            }
        }
    }
}
