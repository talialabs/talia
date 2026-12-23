//! The calls of Cloudflare's API that `talia tunnel` makes, as its reference
//! has them on 2026-12-22 (developers.cloudflare.com/api): zones, `cfd_tunnel`
//! and `dns_records`. Nothing else is asked for, and the API token goes to
//! this one address only: a redirect is not followed.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, USER_AGENT};
use hyper::{Method, Request};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_prims::{Clock, timeout};

use crate::HostName;

/// Where the API is.
pub const ADDRESS: &str = "https://api.cloudflare.com/client/v4";
const PATIENCE: Duration = Duration::from_secs(60);
const LARGEST_ANSWER: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("this machine has no TLS certificates")]
    NoCertificates,
    #[error("the API token holds characters that none has")]
    TokenShape,
    #[error("Cloudflare could not be reached to {what}: {why}")]
    Unreachable { what: &'static str, why: String },
    /// In Cloudflare's own words.
    #[error("Cloudflare refused to {what} (HTTP {status}): {said}")]
    Refused {
        what: &'static str,
        status: u16,
        said: String,
    },
    #[error("Cloudflare's answer to {what} cannot be read: {why}")]
    Unreadable { what: &'static str, why: String },
}

impl ApiError {
    /// What was asked about is not there.
    #[must_use]
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Refused { status: 404, .. })
    }

    /// What was asked for may have been done.
    pub(crate) fn leaves_open(&self) -> bool {
        match self {
            Self::Unreachable { .. } | Self::Unreadable { .. } => true,
            Self::Refused { status, .. } => *status >= 500,
            Self::NoCertificates | Self::TokenShape => false,
        }
    }
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    #[serde(default)]
    errors: Option<Vec<Said>>,
    #[serde(default)]
    result: Value,
}

#[derive(Deserialize)]
struct Said {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
pub struct Zone {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub status: String,
    pub account: Account,
}

#[derive(Debug, Deserialize)]
pub struct Account {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct Tunnel {
    pub id: String,
    /// Set for one that was deleted.
    #[serde(default)]
    pub deleted_at: Option<String>,
    #[serde(default)]
    pub connections: Option<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
pub struct Record {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub content: String,
}

impl Record {
    pub(crate) fn is(&self, name: &str, target: &str) -> bool {
        self.kind == "CNAME"
            && self.name.eq_ignore_ascii_case(name)
            && self.content.eq_ignore_ascii_case(target)
    }
}

pub struct Cloudflare {
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
    address: String,
    /// `Bearer` and the API token; marked, so that no log shows it.
    bearer: HeaderValue,
    clock: Arc<dyn Clock>,
}

impl Cloudflare {
    /// The API at `address`, which is [`ADDRESS`] but for tests.
    ///
    /// # Errors
    /// Without TLS roots, or with a token no header can hold.
    #[allow(
        deprecated,
        reason = "ring: aws-lc-rs is a C library that takes minutes to build"
    )]
    pub fn at(address: &str, api_token: &str, clock: Arc<dyn Clock>) -> Result<Self, ApiError> {
        let mut bearer = HeaderValue::try_from(format!("Bearer {api_token}"))
            .map_err(|_| ApiError::TokenShape)?;
        bearer.set_sensitive(true);
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let connector = HttpsConnectorBuilder::new()
            .with_provider_and_native_roots(provider)
            .map_err(|_| ApiError::NoCertificates)?
            .https_or_http()
            .enable_http1()
            .build();
        Ok(Self {
            client: Client::builder(TokioExecutor::new()).build(connector),
            address: address.to_owned(),
            bearer,
            clock,
        })
    }

    async fn call<T: DeserializeOwned>(
        &self,
        what: &'static str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, ApiError> {
        let unreachable = |why: String| ApiError::Unreachable { what, why };
        let unreadable = |why: String| ApiError::Unreadable { what, why };
        let body = body.map_or_else(Bytes::new, |body| talia_json::stringify(&body).into());
        let request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.address))
            .header(AUTHORIZATION, self.bearer.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(USER_AGENT, "talia")
            .body(Full::new(body))
            .map_err(|error| unreachable(error.to_string()))?;
        let exchange = async {
            let answer = self.client.request(request).await;
            let answer = answer.map_err(|error| unreachable(error.to_string()))?;
            let status = answer.status();
            let body = Limited::new(answer.into_body(), LARGEST_ANSWER).collect();
            let body = body.await.map_err(|error| unreachable(error.to_string()))?;
            Ok((status, body.to_bytes()))
        };
        let answered = timeout(&*self.clock, PATIENCE, exchange).await;
        let (status, body) =
            answered.ok_or_else(|| unreachable("no answer for a minute".to_owned()))??;
        let envelope: Result<Envelope, _> = serde_json::from_slice(&body);
        match envelope {
            Ok(envelope) if status.is_success() && envelope.success => {
                serde_json::from_value(envelope.result).map_err(|why| unreadable(why.to_string()))
            }
            Err(why) if status.is_success() => Err(unreadable(why.to_string())),
            other => {
                let errors = other.ok().and_then(|envelope| envelope.errors);
                let said: Vec<String> = errors
                    .unwrap_or_default()
                    .into_iter()
                    .map(|said| format!("{} ({})", said.message, said.code))
                    .collect();
                Err(ApiError::Refused {
                    what,
                    status: status.as_u16(),
                    said: if said.is_empty() {
                        "it does not say why".to_owned()
                    } else {
                        said.join("; ")
                    },
                })
            }
        }
    }

    /// The zones the token can see that have this very name.
    ///
    /// # Errors
    /// All calls: when Cloudflare refuses or does not answer.
    pub async fn zones(&self, domain: &HostName) -> Result<Vec<Zone>, ApiError> {
        let path = format!("/zones?name={domain}&per_page=50");
        self.call("look up the domain", Method::GET, &path, None)
            .await
    }

    /// Every record of the name, whatever its type.
    pub async fn records(&self, zone: &str, name: &HostName) -> Result<Vec<Record>, ApiError> {
        let path = format!("/zones/{zone}/dns_records?name.exact={name}&per_page=100");
        self.call("look up the DNS records", Method::GET, &path, None)
            .await
    }

    /// A tunnel whose settings are at its connector, not at Cloudflare.
    pub async fn create_tunnel(
        &self,
        account: &str,
        name: &str,
        secret: &str,
    ) -> Result<Tunnel, ApiError> {
        let body = json!({"name": name, "config_src": "local", "tunnel_secret": secret});
        let path = format!("/accounts/{account}/cfd_tunnel");
        self.call("make the tunnel", Method::POST, &path, Some(body))
            .await
    }

    pub async fn tunnel(&self, account: &str, id: &str) -> Result<Tunnel, ApiError> {
        let path = format!("/accounts/{account}/cfd_tunnel/{id}");
        self.call("look at the tunnel", Method::GET, &path, None)
            .await
    }

    pub async fn run_token(&self, account: &str, id: &str) -> Result<String, ApiError> {
        let path = format!("/accounts/{account}/cfd_tunnel/{id}/token");
        self.call("give the tunnel's run token", Method::GET, &path, None)
            .await
    }

    pub async fn delete_tunnel(&self, account: &str, id: &str) -> Result<(), ApiError> {
        let path = format!("/accounts/{account}/cfd_tunnel/{id}");
        let what = "delete the tunnel";
        let _: Value = self.call(what, Method::DELETE, &path, None).await?;
        Ok(())
    }

    /// Cloudflare refuses a name that has a record of a type that excludes this
    /// one; it changes none.
    pub async fn create_record(
        &self,
        zone: &str,
        name: &HostName,
        content: &str,
    ) -> Result<Record, ApiError> {
        let body = json!({
            "type": "CNAME", "name": name.as_str(), "content": content,
            "proxied": true, "ttl": 1, "comment": "Made by talia tunnel setup",
        });
        let path = format!("/zones/{zone}/dns_records");
        self.call("make the DNS record", Method::POST, &path, Some(body))
            .await
    }

    pub async fn record(&self, zone: &str, id: &str) -> Result<Record, ApiError> {
        let path = format!("/zones/{zone}/dns_records/{id}");
        self.call("look at the DNS record", Method::GET, &path, None)
            .await
    }

    pub async fn delete_record(&self, zone: &str, id: &str) -> Result<(), ApiError> {
        let path = format!("/zones/{zone}/dns_records/{id}");
        let what = "delete the DNS record";
        let _: Value = self.call(what, Method::DELETE, &path, None).await?;
        Ok(())
    }
}
