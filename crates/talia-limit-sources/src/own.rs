//! An HTTP quota source: the address answers with the accounts itself
//! (`HttpQuotaResponse`).

use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use talia_contracts::{Number, ProviderInstanceId, TrimmedNonEmptyString};
use talia_prims::Clock;
use url::Url;

use crate::fetch::{Ask, Http};

const TIMEOUT: Duration = Duration::from_secs(10);
const MOST_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
struct Reply {
    version: Number,
    accounts: Vec<Account>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    id: TrimmedNonEmptyString,
    label: TrimmedNonEmptyString,
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    provider_instance_id: Option<ProviderInstanceId>,
    windows: Vec<Window>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    id: TrimmedNonEmptyString,
    kind: Kind,
    label: TrimmedNonEmptyString,
    used_percent: Number,
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    resets_at: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Session,
    Weekly,
    Monthly,
    Other,
}

/// A key that may be left out, but is not `null` when it is there.
fn given<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

/// The accounts of an answer that has the form.
fn accounts(body: &[u8]) -> Option<Value> {
    let reply: Reply = serde_json::from_slice(body).ok()?;
    let mut windows = reply.accounts.iter().flat_map(|account| &account.windows);
    let in_range = windows.all(|window| (0.0..=100.0).contains(&window.used_percent.get()));
    if reply.version.get() != 1.0 || !in_range {
        return None;
    }
    serde_json::to_value(reply.accounts).ok()
}

pub(crate) async fn read(http: &Http, clock: &dyn Clock, url: &Url, key: &str) -> Option<Value> {
    let ask = Ask {
        url,
        key,
        body: None,
        accept: "application/json",
        limit: TIMEOUT,
        most_bytes: MOST_BYTES,
    };
    accounts(&http.send(clock, ask).await.ok()?)
}
