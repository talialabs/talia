//! Whose account answers for a repository (`routing`, `routingIdentity` and
//! `withRoutingCredential`): a client that reaches several servers asks before
//! it lets another one read or write for it.

use serde_json::{Value, json};

use crate::github::{Context, GitHubError, GraphQlRequest, RestRequest};
use crate::list::{Listing, lock};
use crate::summary::ReadFailure;
use crate::summary::Reason;

const HELD_MS: i64 = 10 * 60_000;
const HELD: usize = 128;
const VIEWER: &str = include_str!("github/queries/routing_viewer.graphql");

/// The account a credential signs in as.
#[derive(Clone, Debug)]
pub(crate) struct Identity {
    account_id: String,
    viewer: String,
}

fn unsupported() -> Value {
    json!({ "_tag": "PullRequestUnavailableError", "reason": "provider-unsupported" })
}

fn unverified(detail: &str) -> Value {
    json!({
        "_tag": "PullRequestOperationError",
        "operation": "routeIdentity",
        "detail": detail,
    })
}

fn failed(failure: ReadFailure) -> Value {
    let mut error = failure.wire();
    if error["_tag"] == "PullRequestOperationError" {
        error["operation"] = json!("routeIdentity");
    }
    error
}

impl Listing {
    /// The account of the credential that reads `repository`, or the host's.
    async fn identity(
        &self,
        host: &str,
        repository: Option<&str>,
    ) -> Result<Identity, ReadFailure> {
        let credential = self.github.credential(host, repository).await?;
        let now = self.clock.now_millis();
        if let Some((at, identity)) = lock(&self.identities).get(&credential.fingerprint)
            && now - at < HELD_MS
        {
            return Ok(identity.clone());
        }
        // Pinned, so that an account switch cannot put one account's name
        // under another's token.
        let context = Context {
            pinned: Some(&credential),
            ..Context::new(host, "getRoutingIdentity").interactive(true)
        };
        let user = match self.github.rest(&context, RestRequest::get("user")).await {
            Ok(response) => response.json().unwrap_or_default(),
            // A token that may not read `user` can still ask who it is.
            Err(GitHubError::Response { status: 403, .. }) => {
                let request = GraphQlRequest {
                    query: VIEWER.trim_end().to_owned(),
                    operation_name: "RoutingIdentityViewer".to_owned(),
                    variables: json!({}),
                    max_bytes: None,
                    timeout: None,
                };
                let data = self.github.graphql(&context, request).await?.strict()?;
                json!({ "id": data["viewer"]["databaseId"], "login": data["viewer"]["login"] })
            }
            Err(error) => return Err(error.into()),
        };
        let login = user["login"].as_str().map(talia_prims::js::trim);
        let (Some(id), Some(login)) = (
            user["id"].as_u64().filter(|id| *id > 0),
            login.filter(|login| !login.is_empty()),
        ) else {
            return Err(ReadFailure {
                reason: Reason::Failed,
                detail: "GitHub returned no login for the authenticated account.".to_owned(),
                operation: "routeIdentity",
            });
        };
        let identity = Identity {
            account_id: id.to_string(),
            viewer: login.to_owned(),
        };
        let mut held = lock(&self.identities);
        if held.len() >= HELD {
            held.shift_remove_index(0);
        }
        held.insert(credential.fingerprint, (now, identity.clone()));
        Ok(identity)
    }

    /// `pullRequests.routing`: who reads this pull request here, and where its
    /// project is.
    pub async fn routing(&self, input: &Value) -> Result<Value, Value> {
        let repository = self.addressed(input).await?;
        let identity = self
            .identity(&repository.host, Some(&repository.name))
            .await;
        let identity = identity.map_err(failed)?;
        Ok(json!({
            "host": repository.host,
            "provider": "github",
            "accountId": identity.account_id,
            "viewer": identity.viewer,
            "projectTitle": repository.title,
            "workspaceRoot": repository.root,
        }))
    }

    /// `pullRequests.routingIdentity`: the account this server has on a host.
    pub async fn routing_identity(&self, input: &Value) -> Result<Value, Value> {
        let host = input["host"].as_str().unwrap_or_default().to_lowercase();
        let of_host = json!({ "host": host });
        let (supported, _) = self.repositories(&of_host).await?;
        if supported.is_empty() {
            return Err(unsupported());
        }
        let repository = input["repository"].as_str().map(talia_prims::js::trim);
        let repository = repository.filter(|name| !name.is_empty());
        let identity = self.identity(&host, repository).await.map_err(failed)?;
        Ok(json!({
            "accountId": identity.account_id,
            "viewer": identity.viewer,
            "host": host,
            "provider": "github",
        }))
    }

    /// What another server's client asks here to be done as one account:
    /// refused unless this server signs in as that account.
    pub async fn verify_route(&self, input: &Value) -> Result<(), Value> {
        let Some(expected) = input["expectedAccountId"].as_str() else {
            return Ok(());
        };
        let rejected = || {
            unverified("The signed-in account could not be verified before starting the operation.")
        };
        let repository = self.addressed(input).await.map_err(|_| rejected())?;
        let host = input["host"].as_str().map(str::to_lowercase);
        if host.as_deref() != Some(repository.host.to_lowercase().as_str()) {
            return Err(rejected());
        }
        let identity = self
            .identity(&repository.host, Some(&repository.name))
            .await;
        match identity {
            Ok(identity) if identity.account_id == talia_prims::js::trim(expected) => Ok(()),
            _ => Err(rejected()),
        }
    }
}
