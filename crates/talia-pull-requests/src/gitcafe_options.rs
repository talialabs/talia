//! The labels and authors a list's filter completes to in a `GitCafe`
//! repository, which also completes a mention (`listRepositoryLabels`,
//! `searchRepositoryAuthors`).

use serde_json::{Value, json};
use talia_prims::js::trim;

use crate::gitcafe::{GitCafe, query, repository_path, unreadable};
use crate::gitcafe_json::avatar;
use crate::hosted::ApiError;
use crate::list::Repository;

/// How many people one read asks for.
const PEOPLE: &str = "50";

/// The text of `value`, trimmed, where it holds any.
fn named(value: &Value) -> Option<&str> {
    value.as_str().map(trim).filter(|text| !text.is_empty())
}

/// A field that may be missing, null or text.
fn optional(value: &Value) -> Result<Option<&str>, ApiError> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text)),
        _ => Err(unreadable()),
    }
}

fn label(label: &Value) -> Result<Value, ApiError> {
    named(&label["id"]).ok_or_else(unreadable)?;
    let name = named(&label["name"]).ok_or_else(unreadable)?;
    let color = optional(&label["color"])?;
    optional(&label["description"])?;
    Ok(json!({ "name": name, "color": color }))
}

fn person(person: &Value, host: &str) -> Result<Value, ApiError> {
    let handle = named(&person["handle"]).ok_or_else(unreadable)?;
    let name = optional(&person["displayName"])?;
    optional(&person["avatarUrl"])?;
    Ok(json!({
        "login": handle,
        "name": name,
        "avatarUrl": avatar(&person["avatarUrl"], host),
    }))
}

/// What `repository` offers of `kind`, and whether there is more of it. There
/// are no references to complete.
pub(crate) async fn offered(
    api: &GitCafe,
    repository: &Repository,
    kind: &str,
    asked: Option<&str>,
) -> Result<(Vec<Value>, bool), ApiError> {
    let host = &repository.host;
    match kind {
        "labels" => {
            let path = format!("{}/labels", repository_path(&repository.name)?);
            let (labels, more) = api.pages(host, &path).await?;
            let labels = labels.iter().map(label).collect::<Result<_, _>>()?;
            Ok((labels, more))
        }
        "authors" => {
            let asked = trim(asked.unwrap_or_default());
            // A search needs two characters; until then the repository's own
            // people stand in.
            let path = if asked.encode_utf16().count() < 2 {
                let path = repository_path(&repository.name)?;
                format!("{path}/collaborators?{}", query(&[("limit", PEOPLE)]))
            } else {
                repository_path(&repository.name)?;
                format!("/users?{}", query(&[("q", asked), ("limit", PEOPLE)]))
            };
            let page = api.get(host, &path).await?;
            let more = optional(&page["next"])?.is_some();
            let people = page["items"].as_array().ok_or_else(unreadable)?;
            let people = people.iter().map(|one| person(one, host));
            Ok((people.collect::<Result<_, _>>()?, more))
        }
        _ => Ok((Vec::new(), false)),
    }
}
