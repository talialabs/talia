//! A repository on TanStack Source: where it is cloned from, and making one
//! (`getRepositoryCloneUrls` and `createRepository` of
//! `TanStackSourceSourceControlProvider.ts`). The address is made here, not
//! taken from an answer: git goes where the token's own host is.

use serde::Deserialize;
use serde_json::json;

use crate::gitlab::Unmade;
use crate::hosted::{Api, ApiError, Forge};
use crate::tanstack::{self, Client, HOST, decoded, failed};

pub(crate) const NAMED: &str =
    "A TanStack Source repository is named owner/name or by its source.tanstack.com URL.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    owner: String,
    name: String,
    default_branch: Option<String>,
}

pub(crate) struct Found {
    /// `owner/name`
    pub name: String,
    /// TanStack Source serves git over HTTPS only.
    pub url: String,
    pub default_branch: Option<String>,
}

fn found(body: &str) -> Result<Found, ApiError> {
    let answer: Answer = decoded(body)?;
    let name = format!("{}/{}", answer.owner, answer.name);
    let name = tanstack::named(&name).filter(|served| *served == name);
    let name =
        name.ok_or_else(|| failed("TanStack Source returned an unreadable response."))?;
    Ok(Found {
        url: clone_url(&name),
        name,
        default_branch: answer.default_branch,
    })
}

/// Where `repository`, an `owner/name`, is cloned from.
pub(crate) fn clone_url(repository: &str) -> String {
    format!("https://{HOST}/@{repository}.git")
}

pub(crate) async fn read(api: &Api, repository: &str) -> Result<Found, ApiError> {
    let client = Client {
        api,
        host: HOST,
        repository,
    };
    let path = tanstack::contents_path(HOST, repository)?;
    found(&client.get(&path).await?)
}

/// Makes `repository`, an `owner/name`, with one request that is not sent
/// again.
pub(crate) async fn create(
    api: &Api,
    repository: &str,
    visibility: &str,
) -> Result<Found, ApiError> {
    let (owner, name) = repository.split_once('/').ok_or_else(|| failed(NAMED))?;
    let new = json!({ "name": name, "owner": owner, "visibility": visibility });
    let sent = api.request(Forge::TanStackSource, HOST, "POST", "/repos", Some(&new));
    found(&sent.await?)
}

/// Where the repository somebody named is cloned from, for "Add project".
/// Upstream tells the reader nothing of why it could not say.
pub(crate) async fn looked_up(api: &Api, asked: &str) -> Option<Found> {
    let repository = tanstack::named(asked)?;
    read(api, &repository).await.ok()
}

/// Makes the repository the publish dialog asks for. Without a clear answer it
/// may have been made, also when the answer to a success cannot be read.
pub(crate) async fn publish(api: &Api, asked: &str, private: bool) -> Result<Found, Unmade> {
    let repository = tanstack::named(asked).ok_or(Unmade::Refused)?;
    let visibility = if private { "private" } else { "public" };
    let made = create(api, &repository, visibility).await;
    made.map_err(|error| {
        let unread = error.detail == "TanStack Source returned an unreadable response.";
        match unread || tanstack::unclear(&error).is_some() {
            true => Unmade::Unsure,
            false => Unmade::Refused,
        }
    })
}
