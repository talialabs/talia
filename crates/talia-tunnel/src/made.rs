//! A tunnel and the DNS record that leads to it, made with an API token that
//! is used here and kept nowhere, and taken away again.
//!
//! What was made is written down before the next step, so that `remove` takes
//! away exactly that, also after a setup that broke off.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use talia_prims::Random;

use crate::cloudflare::{ApiError, Cloudflare, Record};
use crate::files::{Chosen, FileError, Files};
use crate::{HostName, check_token};

/// What talia made at Cloudflare: names and ids, nothing secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    pub host: String,
    pub account_id: String,
    pub zone_id: String,
    pub tunnel_id: String,
    /// None until the record is made, and once it is gone.
    pub record_id: Option<String>,
}

impl Made {
    /// Where the DNS record leads.
    fn target(&self) -> String {
        format!("{}.cfargotunnel.com", self.tunnel_id)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MakeError {
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("--name takes one word of letters, digits and dashes, such as talia")]
    Name,
    #[error(
        "{0} is not an active domain that this API token can see. Name the domain as it is listed \
         at Cloudflare, and give the token Zone > DNS > Edit for it."
    )]
    NoZone(HostName),
    #[error(
        "{name} already has a DNS record ({kind} {content}). talia changes none that it did not \
         make: take another --name, or delete that record yourself."
    )]
    NameTaken {
        name: HostName,
        kind: String,
        content: String,
    },
    #[error("Cloudflare gave a run token that is not one of the new tunnel")]
    Token,
    #[error(
        "Cloudflare still counts the tunnel as open. Run `talia tunnel remove` with the API token \
         again in a minute."
    )]
    InUse,
    /// The tunnel may be there, though no answer says so, and no id is known
    /// by which it could be taken away.
    #[error(
        "{why}\nCloudflare may have made the tunnel {name} all the same. If its dashboard \
         lists that tunnel, delete it there before you try again."
    )]
    PerhapsMade { why: ApiError, name: String },
    /// The tunnel could not be taken away again after a failure.
    #[error(
        "{first}\nThe tunnel {tunnel} was made before that and is still there ({undoing}). \
         `talia tunnel remove` with the API token takes it away."
    )]
    HalfMade {
        first: Box<MakeError>,
        tunnel: String,
        undoing: String,
    },
}

type Result<T> = std::result::Result<T, MakeError>;

/// `talia.example.org`. One label below the domain: Cloudflare's certificate
/// for a domain covers no more.
///
/// # Errors
/// When `name` is no such label.
pub fn host_of(name: &str, domain: &HostName) -> Result<HostName> {
    if name.contains('.') {
        return Err(MakeError::Name);
    }
    format!("{name}.{domain}")
        .parse()
        .map_err(|_| MakeError::Name)
}

/// Makes the tunnel and its DNS record and takes the tunnel up as `chosen`.
///
/// # Errors
/// What stood in the way. Unless it is [`MakeError::HalfMade`] or
/// [`MakeError::PerhapsMade`], nothing is left of the attempt.
pub async fn make(
    api: &Cloudflare,
    random: &dyn Random,
    files: &Files,
    domain: &HostName,
    chosen: &Chosen,
) -> Result<Made> {
    let host: HostName = chosen.host.parse().map_err(|_| MakeError::Name)?;
    let zones = api.zones(domain).await?;
    let zone = zones
        .into_iter()
        .find(|zone| zone.name.eq_ignore_ascii_case(domain.as_str()) && zone.status == "active")
        .ok_or_else(|| MakeError::NoZone(domain.clone()))?;
    if let Some(record) = api.records(&zone.id, &host).await?.into_iter().next() {
        return Err(MakeError::NameTaken {
            name: host,
            kind: record.kind,
            content: record.content,
        });
    }
    let mut secret = [0; 32];
    random.fill(&mut secret);
    let secret = base64::engine::general_purpose::STANDARD.encode(secret);
    let account_id = zone.account.id;
    let tunnel = api.create_tunnel(&account_id, host.as_str(), &secret);
    let tunnel = tunnel.await.map_err(|why| match why.leaves_open() {
        true => MakeError::PerhapsMade {
            why,
            name: host.to_string(),
        },
        false => why.into(),
    })?;
    let mut made = Made {
        host: host.to_string(),
        tunnel_id: tunnel.id,
        account_id,
        zone_id: zone.id,
        record_id: None,
    };
    match finish(api, files, &host, chosen, &mut made).await {
        Ok(()) => Ok(made),
        Err(first) => match undo(api, files, &made).await {
            Ok(()) => Err(first),
            Err(undoing) => Err(MakeError::HalfMade {
                first: Box::new(first),
                tunnel: made.tunnel_id,
                undoing: undoing.to_string(),
            }),
        },
    }
}

async fn finish(
    api: &Cloudflare,
    files: &Files,
    host: &HostName,
    chosen: &Chosen,
    made: &mut Made,
) -> Result<()> {
    files.note(made)?;
    let token = api.run_token(&made.account_id, &made.tunnel_id).await?;
    if check_token(&token).as_ref() != Some(&made.tunnel_id) {
        return Err(MakeError::Token);
    }
    let target = made.target();
    let record = api.create_record(&made.zone_id, host, &target);
    made.record_id = Some(record.await?.id);
    files.note(made)?;
    Ok(files.choose(chosen, &token)?)
}

/// Whoever opens the name in the meantime gets Cloudflare's own error page.
async fn undo(api: &Cloudflare, files: &Files, made: &Made) -> Result<()> {
    // Its answer may have been lost, and the record be there.
    if let Some(record) = ours(api, made).await? {
        api.delete_record(&made.zone_id, &record).await?;
    }
    api.delete_tunnel(&made.account_id, &made.tunnel_id).await?;
    files.forget()?;
    Ok(files.forget_made()?)
}

/// The DNS record of `made`: the one noted, or else one of its name that leads
/// to its tunnel, which only talia can have made.
async fn ours(api: &Cloudflare, made: &Made) -> Result<Option<String>> {
    if made.record_id.is_some() {
        return Ok(made.record_id.clone());
    }
    let Ok(host) = made.host.parse() else {
        return Ok(None);
    };
    let records = api.records(&made.zone_id, &host).await?;
    let record = { records.into_iter() }.find(|record| record.is(&made.host, &made.target()));
    Ok(record.map(|record| record.id))
}

/// What became of the DNS record or the tunnel.
#[derive(Debug, PartialEq, Eq)]
pub enum Fate {
    Deleted,
    /// It was gone already, or never made.
    Gone,
    /// Somebody changed it: it is no longer what talia made.
    Kept(String),
}

/// Takes away the DNS record and the tunnel of `made`, and nothing else.
///
/// # Errors
/// What stood in the way; what is left can be taken away with another call.
pub async fn take_away(api: &Cloudflare, files: &Files, mut made: Made) -> Result<(Fate, Fate)> {
    let tunnel = match api.tunnel(&made.account_id, &made.tunnel_id).await {
        Ok(tunnel) if tunnel.deleted_at.is_some() => None,
        Ok(tunnel) => Some(tunnel),
        Err(error) if error.is_missing() => None,
        Err(error) => return Err(error.into()),
    };
    // Before anything is taken away: another connector may run it.
    let is_open = |open: &Vec<_>| !open.is_empty();
    if { tunnel.as_ref() }.is_some_and(|tunnel| tunnel.connections.as_ref().is_some_and(is_open)) {
        return Err(MakeError::InUse);
    }
    let record = take_record(api, &made).await?;
    if made.record_id.take().is_some() {
        files.note(&made)?;
    }
    let tunnel = if tunnel.is_some() {
        api.delete_tunnel(&made.account_id, &made.tunnel_id).await?;
        Fate::Deleted
    } else {
        Fate::Gone
    };
    files.forget_made()?;
    Ok((record, tunnel))
}

async fn take_record(api: &Cloudflare, made: &Made) -> Result<Fate> {
    let Some(id) = ours(api, made).await? else {
        return Ok(Fate::Gone);
    };
    let record = match api.record(&made.zone_id, &id).await {
        Ok(record) => record,
        Err(error) if error.is_missing() => return Ok(Fate::Gone),
        Err(error) => return Err(error.into()),
    };
    if !record.is(&made.host, &made.target()) {
        let Record {
            kind,
            name,
            content,
            ..
        } = record;
        return Ok(Fate::Kept(format!("{name} {kind} {content}")));
    }
    api.delete_record(&made.zone_id, &id).await?;
    Ok(Fate::Deleted)
}
