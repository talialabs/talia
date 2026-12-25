//! Linking this server with an account, saying that it is here, and having its
//! tunnel repaired. Upstream: `cloud/CloudLink.ts`. Each time the server signs a
//! note with its own key, and the service checks it.

use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use talia_prims::DateTimeUtc;
use talia_tunnel::{HostName, check_token};
use url::Url;

use crate::asked::Asked;
use crate::files::{Link, Tunnel, Wish};
use crate::jwt::{self, PublicKey, SigningKey};
use crate::service::{Given, Kind, Machine, Origin, Registered, Service, ServiceError};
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
    endpoint: Local,
    origin: Origin,
    scopes: [&'static str; 2],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Local {
    http_base_url: String,
    ws_base_url: String,
    provider_kind: &'static str,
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

fn signed(key: &SigningKey, kind: &str, claims: &impl Serialize) -> Result<String, LinkError> {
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

    fn tunnel(&self, id: String) -> Tunnel {
        Tunnel {
            id,
            port: self.port,
            since: self.now().format_iso(),
        }
    }

    /// Signs that this server may be linked, for `challenge`.
    async fn link_proof(&self, service: &str, challenge: &str) -> Result<String, LinkError> {
        let (id, key) = (&self.server.environment_id, self.key().await?);
        let descriptor = self.server.environment.get().descriptor().await;
        let descriptor = descriptor.map_err(|error| LinkError::Environment(error.to_string()))?;
        // The service's own clock, as it stands in the challenge.
        let now = jwt::said_time(challenge).unwrap_or_else(|| jwt::seconds(self.now()));
        let claims = LinkClaims {
            iss: &format!("t3-env:{id}"),
            aud: service,
            sub: id,
            jti: self.server.env.uuids.v4(),
            iat: now,
            exp: now + 300,
            challenge,
            descriptor: &descriptor,
            environment_id: id,
            environment_public_key: key.public_pem(),
            endpoint: Local {
                http_base_url: format!("http://{HERE}:{}", self.port),
                ws_base_url: format!("ws://{HERE}:{}", self.port),
                provider_kind: "cloudflare_tunnel",
            },
            origin: self.origin(),
            scopes: ["agent_activity_notifications", "managed_tunnels"],
        };
        signed(key, jwt::LINK, &claims)
    }

    async fn tunnel_proof(
        &self,
        link: &Link,
        register: Option<&str>,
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
        };
        signed(key, jwt::RECOVERY, &claims)
    }

    /// A link with the account that `bearer` is of, and the token of its tunnel.
    pub(crate) async fn link(
        &self,
        wish: &Wish,
        bearer: &str,
    ) -> Result<(Link, String), LinkError> {
        let address = &wish.place.service;
        let service = Service {
            web: &self.web,
            address,
        };
        let challenge = service.challenge(bearer).await?;
        let proof = self.link_proof(address, &challenge).await?;
        let linked = service.link(bearer, &proof).await?;
        if linked.environment_id != self.server.environment_id {
            return Err(LinkError::Unusable("the link of another machine"));
        }
        if PublicKey::from_pem(&linked.cloud_mint_public_key).is_none() {
            return Err(LinkError::Unusable("a key that is none"));
        }
        let (host, tunnel, token) = checked(&linked.given)?;
        let link = Link {
            service: address.clone(),
            issuer: linked.relay_issuer.trim_end_matches('/').to_owned(),
            user: linked.cloud_user_id,
            credential: linked.environment_credential,
            service_key: linked.cloud_mint_public_key,
            host: host.to_string(),
            tunnel: self.tunnel(tunnel),
            wish: wish.since.clone(),
            revoked: false,
        };
        Ok((link, token))
    }

    fn machine<'a>(&'a self, link: &'a Link) -> Machine<'a> {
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
        let tunnel = link.tunnel.id.as_str();
        let service = Service {
            web: &self.web,
            address: &link.service,
        };
        let (machine, origin) = (self.machine(link), self.origin());
        let mut time = Time::default();
        loop {
            let now = time.or(self.now());
            let proof = self.tunnel_proof(link, Some(tunnel), now).await?;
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
    ) -> Result<(Link, Option<String>), LinkError> {
        if drifted && self.register(link).await?.0 == Registered::Ready {
            let link = Link {
                tunnel: self.tunnel(link.tunnel.id.clone()),
                revoked: false,
                ..link.clone()
            };
            return Ok((link, None));
        }
        let (link, token) = self.recover(link).await?;
        Ok((link, Some(token)))
    }

    async fn recover(&self, link: &Link) -> Result<(Link, String), LinkError> {
        let service = Service {
            web: &self.web,
            address: &link.service,
        };
        let (machine, origin) = (self.machine(link), self.origin());
        let mut time = Time::default();
        let given = loop {
            let now = time.or(self.now());
            let proof = self.tunnel_proof(link, None, now).await?;
            match service.recover(&machine, &origin, &proof).await {
                Ok(given) => break given,
                Err(error) => time.is_wrong(error)?,
            }
        };
        let (host, tunnel, token) = checked(&given)?;
        let link = Link {
            host: host.to_string(),
            tunnel: self.tunnel(tunnel),
            revoked: false,
            ..link.clone()
        };
        Ok((link, token))
    }

    /// Takes this server out of the account that `bearer` is of.
    pub(crate) async fn unlink(&self, wish: &Wish, bearer: &str) -> Result<bool, LinkError> {
        let service = Service {
            web: &self.web,
            address: &wish.place.service,
        };
        let asked = service.unlink(bearer, &self.server.environment_id);
        Ok(asked.await?)
    }
}
