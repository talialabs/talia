//! Linking this server with an account, saying that it is here, and having its
//! tunnel repaired. Upstream: `cloud/CloudLink.ts`. Each time the server signs a
//! note with its own key, and the service checks it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_prims::DateTimeUtc;
use talia_tunnel::{HostName, check_token};
use url::Url;

use crate::asked::Asked;
use crate::files::{Link, Tunnel};
use crate::jwt::{self, PublicKey, SigningKey};
use crate::request::{Asker, HostRequest, Stands, said};
use crate::service::{
    Given, Kind, Linked, Machine, Origin, Registered, Service, ServiceError, View,
};
use crate::web::Web;

/// The way in that the service makes ends at this address.
const HERE: &str = "127.0.0.1";

#[derive(Clone, Debug, thiserror::Error)]
pub(crate) enum LinkError {
    #[error(transparent)]
    Service(#[from] ServiceError),
    /// It cannot be used, whatever it is.
    #[error("Talia Connect gave {0}.")]
    Unusable(&'static str),
    #[error("This server could not describe itself: {0}")]
    Environment(String),
    #[error("This server could not write its note: {0}")]
    Note(String),
}

impl LinkError {
    pub(crate) fn kind(&self) -> Kind {
        match self {
            Self::Service(error) => error.kind,
            Self::Unusable(_) => Kind::Refused,
            Self::Environment(_) | Self::Note(_) => Kind::Later,
        }
    }
}

/// `RelayEnvironmentLinkProofPayload`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    jti: String,
    iat: i64,
    exp: i64,
    challenge: &'a str,
    descriptor: &'a Value,
    environment_id: &'a str,
    environment_public_key: String,
    endpoint: &'a Endpoint,
    origin: Origin,
    scopes: &'static [&'static str],
}

/// What leads to this server: a tunnel, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provider {
    Manual,
    CloudflareTunnel,
    /// T3's own kind, which no server of theirs takes either.
    T3Relay,
}

/// `RelayManagedEndpoint`: what the service is asked to lead to, in the words
/// of whoever asks. It gives the addresses to nobody.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Endpoint {
    pub http_base_url: String,
    pub ws_base_url: String,
    pub provider_kind: Provider,
}

/// `RelayManagedEndpointRecoveryProofPayload`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TunnelClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    jti: String,
    iat: i64,
    exp: i64,
    environment_id: &'a str,
    cloud_user_id: &'a str,
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    tunnel_id: Option<&'a str>,
    origin: Origin,
    /// Public DNS lost the name, so the service is not to trust its record of
    /// it. A service that does not know the word answers from that record.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    dns_missing: bool,
}

/// The time for a note about the tunnel. With a wrong clock here the service
/// takes the note for a forged one, and says the same as when the link has
/// ended. So it is asked once more, with its own time.
#[derive(Default)]
struct Time {
    there: Option<DateTimeUtc>,
    /// What is wrong with this machine's clock, for people.
    wrong: Option<String>,
}

impl Time {
    fn or(&self, here: DateTimeUtc) -> DateTimeUtc {
        self.there.unwrap_or(here)
    }

    /// Whether to ask once more.
    fn is_wrong(&mut self, error: ServiceError) -> Result<(), ServiceError> {
        if self.there.is_some() || error.clock.is_none() {
            return Err(error.in_time());
        }
        self.there = error.clock;
        self.wrong = Some(error.to_string());
        Ok(())
    }
}

/// This server, for what it asks of the service.
pub(crate) struct Linker {
    pub web: Web,
    pub server: Arc<Asked>,
    pub port: u16,
}

/// The name of the tunnel the service gave, its id and its run token.
fn checked(given: &Given) -> Result<(HostName, String, String), LinkError> {
    if !given.is_tunnel() {
        return Err(LinkError::Unusable("no tunnel"));
    }
    let id = given.endpoint_runtime.tunnel_id.clone();
    let id = id.ok_or(LinkError::Unusable("a tunnel without an id"))?;
    let url = Url::parse(&given.endpoint.http_base_url).ok();
    let url = url.filter(|url| url.scheme() == "https" && url.port().is_none());
    let host = url.and_then(|url| url.host_str()?.parse().ok());
    let host = host.ok_or(LinkError::Unusable("an address that is none"))?;
    let token = given.endpoint_runtime.connector_token.trim();
    check_token(token).ok_or(LinkError::Unusable("a tunnel whose run token is none"))?;
    Ok((host, id, token.to_owned()))
}

/// `normalizeRelayIssuer`.
pub(crate) fn issuer(text: &str) -> &str {
    talia_prims::js::trim(text).trim_end_matches('/')
}

pub(crate) fn signed(
    key: &SigningKey,
    kind: &str,
    claims: &impl Serialize,
) -> Result<String, LinkError> {
    let signed = key.sign(kind, claims);
    signed.map_err(|error| LinkError::Note(error.to_string()))
}

impl Linker {
    fn origin(&self) -> Origin {
        Origin {
            local_http_host: HERE,
            local_http_port: self.port,
        }
    }

    fn now(&self) -> DateTimeUtc {
        DateTimeUtc::now(self.server.env.clock.as_ref())
    }

    /// Read when it is needed: without a good one the link can still be ended.
    async fn key(&self) -> Result<&SigningKey, LinkError> {
        let key = self.server.key().await;
        key.map(Arc::as_ref)
            .map_err(|error| LinkError::Note(error.to_string()))
    }

    pub(crate) fn tunnel(&self, id: String) -> Tunnel {
        Tunnel {
            id,
            port: self.port,
            since: self.now().format_iso(),
        }
    }

    /// Signs that this server may be linked, for `challenge`. Where a tunnel ends
    /// is this server, whatever `endpoint` says. `None` for an endpoint of a kind
    /// that cannot be linked.
    pub(crate) async fn link_proof(
        &self,
        audience: &str,
        challenge: &str,
        endpoint: &Endpoint,
    ) -> Result<Option<String>, LinkError> {
        let scopes: &[&str] = match endpoint.provider_kind {
            Provider::Manual => &["agent_activity_notifications"],
            Provider::CloudflareTunnel => &["agent_activity_notifications", "managed_tunnels"],
            Provider::T3Relay => return Ok(None),
        };
        let (id, key) = (&self.server.environment_id, self.key().await?);
        let descriptor = self.server.descriptor().await;
        let descriptor = descriptor.map_err(|error| LinkError::Environment(error.to_string()))?;
        // The service's own clock, as it stands in the challenge.
        let now = jwt::said_time(challenge).unwrap_or_else(|| jwt::seconds(self.now()));
        let claims = LinkClaims {
            iss: &format!("t3-env:{id}"),
            aud: issuer(audience),
            sub: id,
            jti: self.server.env.uuids.v4(),
            iat: now,
            exp: now + 300,
            challenge,
            descriptor: &descriptor,
            environment_id: id,
            environment_public_key: key.public_pem(),
            endpoint,
            origin: self.origin(),
            scopes,
        };
        signed(key, jwt::LINK, &claims).map(Some)
    }

    async fn tunnel_proof(
        &self,
        link: &Link,
        register: Option<&str>,
        dns_missing: bool,
        now: DateTimeUtc,
    ) -> Result<String, LinkError> {
        let (id, key) = (&self.server.environment_id, self.key().await?);
        let now = jwt::seconds(now);
        let claims = TunnelClaims {
            iss: &format!("t3-env:{id}"),
            aud: &link.issuer,
            sub: id,
            jti: self.server.env.uuids.v4(),
            iat: now,
            exp: now + 60,
            environment_id: id,
            cloud_user_id: &link.user,
            action: if register.is_some() {
                "register"
            } else {
                "recover"
            },
            tunnel_id: register,
            origin: self.origin(),
            dns_missing,
        };
        signed(key, jwt::RECOVERY, &claims)
    }

    /// A link with the account that `bearer` is of, for `wish`, and the token of
    /// its tunnel.
    pub(crate) async fn link(
        &self,
        address: &str,
        wish: &str,
        bearer: &str,
    ) -> Result<(Link, String), LinkError> {
        let service = Service {
            web: &self.web,
            address,
        };
        let challenge = service.challenge(bearer).await?;
        let proof = self.tunnel_here(address, &challenge).await?;
        let linked = service.link(bearer, &proof).await?;
        self.made(address, wish, linked)
    }

    /// As [`Self::link`], with the account that said yes to `request`. The
    /// service takes `challenge` for one link, and the yes is used by it.
    pub(crate) async fn link_request(
        &self,
        request: &HostRequest,
        wish: &str,
        challenge: &str,
    ) -> Result<(Link, String), LinkError> {
        let service = Service {
            web: &self.web,
            address: &request.service,
        };
        let proof = self.tunnel_here(&request.service, challenge).await?;
        let linked = service.link_request(&request.id, &proof).await?;
        self.made(&request.service, wish, linked)
    }

    async fn asker(&self) -> Result<Asker<'_>, LinkError> {
        Ok(Asker {
            web: &self.web,
            key: self.key().await?,
            environment_id: &self.server.environment_id,
            env: &self.server.env,
        })
    }

    /// How the service says that `request` stands.
    pub(crate) async fn poll(&self, request: &HostRequest) -> Result<View, LinkError> {
        self.asker().await?.poll(request).await
    }

    /// Has the service forget a request that is at an end here. Nothing depends
    /// on it: this machine does not ask for that link any more.
    pub(crate) async fn withdraw(&self, request: &HostRequest) {
        let asked = async { self.asker().await?.cancel(request).await };
        let answer = asked.await;
        match (said(&answer), answer) {
            (Some(Stands::Linked), _) => tracing::warn!(
                "A request of this machine was approved just before it ended. The account may \
                 still list this machine; remove it there."
            ),
            (None, Err(error)) => {
                tracing::warn!("The account may still show a request of this machine: {error}");
            }
            _ => {}
        }
    }

    /// That this server may be linked and given a tunnel that ends here.
    async fn tunnel_here(&self, address: &str, challenge: &str) -> Result<String, LinkError> {
        let endpoint = Endpoint {
            http_base_url: format!("http://{HERE}:{}", self.port),
            ws_base_url: format!("ws://{HERE}:{}", self.port),
            provider_kind: Provider::CloudflareTunnel,
        };
        let proof = self.link_proof(address, challenge, &endpoint).await?;
        Ok(proof.unwrap_or_default())
    }

    /// What the service `linked`, if it can be used, and the token of its tunnel.
    fn made(&self, address: &str, wish: &str, linked: Linked) -> Result<(Link, String), LinkError> {
        if linked.environment_id != self.server.environment_id {
            return Err(LinkError::Unusable("the link of another machine"));
        }
        if PublicKey::from_pem(&linked.cloud_mint_public_key).is_none() {
            return Err(LinkError::Unusable("a key that is none"));
        }
        let (host, tunnel, token) = checked(&linked.given)?;
        let link = Link {
            service: address.to_owned(),
            issuer: issuer(&linked.relay_issuer).to_owned(),
            user: linked.cloud_user_id,
            credential: linked.environment_credential,
            service_key: linked.cloud_mint_public_key,
            host: Some(host.to_string()),
            tunnel: Some(self.tunnel(tunnel)),
            wish: wish.to_owned(),
            revoked: false,
        };
        Ok((link, token))
    }

    pub(crate) fn machine<'a>(&'a self, link: &'a Link) -> Machine<'a> {
        Machine {
            environment_id: &self.server.environment_id,
            user: &link.user,
            credential: &link.credential,
        }
    }

    /// Whether the service still has the link and a good tunnel for it, and what
    /// is wrong with this machine's clock.
    pub(crate) async fn register(
        &self,
        link: &Link,
    ) -> Result<(Registered, Option<String>), LinkError> {
        let tunnel = link.tunnel.as_ref();
        let tunnel = tunnel.ok_or(LinkError::Unusable("no tunnel"))?.id.as_str();
        let service = Service {
            web: &self.web,
            address: &link.service,
        };
        let (machine, origin) = (self.machine(link), self.origin());
        let mut time = Time::default();
        loop {
            let now = time.or(self.now());
            let proof = self.tunnel_proof(link, Some(tunnel), false, now).await?;
            let asked = service.register(&machine, tunnel, &origin, &proof);
            match asked.await {
                Ok(registered) => return Ok((registered, time.wrong)),
                Err(error) => time.is_wrong(error)?,
            }
        }
    }

    /// `link` with a tunnel that leads here, and its token if that is another
    /// one. `drifted`: its settings at Cloudflare lead elsewhere. The service
    /// looks at those, and puts them right, only for a tunnel that registers. Who
    /// asks for a tunnel gets the one in its records, as it is.
    pub(crate) async fn mend(
        &self,
        link: &Link,
        drifted: bool,
        dns_missing: bool,
    ) -> Result<(Link, Option<String>), LinkError> {
        let known = link.tunnel.as_ref().filter(|_| drifted);
        if let Some(known) = known
            && self.register(link).await?.0 == Registered::Ready
        {
            let link = Link {
                tunnel: Some(self.tunnel(known.id.clone())),
                revoked: false,
                ..link.clone()
            };
            return Ok((link, None));
        }
        let (link, token) = self.recover(link, dns_missing).await?;
        Ok((link, Some(token)))
    }

    /// The tunnel that the service has for `link`, with its name and token; a new
    /// one when the one it had is no good. `dns_missing`: its name is to be
    /// published again.
    pub(crate) async fn recover(
        &self,
        link: &Link,
        dns_missing: bool,
    ) -> Result<(Link, String), LinkError> {
        let service = Service {
            web: &self.web,
            address: &link.service,
        };
        let (machine, origin) = (self.machine(link), self.origin());
        let mut time = Time::default();
        let given = loop {
            let now = time.or(self.now());
            let proof = self.tunnel_proof(link, None, dns_missing, now).await?;
            match service.recover(&machine, &origin, &proof).await {
                Ok(given) => break given,
                Err(error) => time.is_wrong(error)?,
            }
        };
        let (host, tunnel, token) = checked(&given)?;
        let link = Link {
            host: Some(host.to_string()),
            tunnel: Some(self.tunnel(tunnel)),
            revoked: false,
            ..link.clone()
        };
        Ok((link, token))
    }

    /// Takes this server out of the account that `bearer` is of.
    pub(crate) async fn unlink(&self, address: &str, bearer: &str) -> Result<bool, LinkError> {
        let service = Service {
            web: &self.web,
            address,
        };
        let asked = service.unlink(bearer, &self.server.environment_id);
        Ok(asked.await?)
    }
}
