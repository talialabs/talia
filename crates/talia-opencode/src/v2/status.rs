//! What the provider list says about an instance whose OpenCode is 2.x
//! (`checkOpenCode2` of `status.ts`, and the folder's lists of `driver.ts`).

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_kernel::FolderCatalog;
use talia_prims::collate::locale_compare;
use talia_prims::{js, timeout};

use super::api::{Api, Failure};
use super::catalog::{Names, Source, provider_models};
use crate::adapter::Instance;
use crate::catalog::with_custom;
use crate::client::Events;
use crate::server::probe_timeout;

const WORKSPACE_TIMEOUT: Duration = Duration::from_secs(10);

/// What the check of a second generation finds, without the user's own models.
pub(crate) struct Checked {
    pub status: &'static str,
    pub signed_in: bool,
    pub message: String,
    pub models: Vec<Value>,
}

/// The folders whose scan talia has seen end, on the server at `url`: one is
/// announced only once.
#[derive(Default)]
pub(crate) struct Scans(Mutex<(String, HashSet<String>)>);

impl Scans {
    fn seen(&self, url: &str, directory: &str) -> bool {
        let mut scans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if scans.0 != url {
            *scans = (url.to_owned(), HashSet::new());
        }
        scans.1.contains(directory)
    }

    fn note(&self, url: &str, directory: &str) {
        let mut scans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if scans.0 == url {
            scans.1.insert(directory.to_owned());
        }
    }
}

pub(crate) async fn check(instance: &Instance, version: &str) -> Checked {
    let folder = instance.host.cwd.display().to_string();
    let listed = async {
        let server = instance.v2.connect(&folder, &instance.env).await?;
        let source = Source {
            api: &server.api,
            // An external server may not have this machine's folders.
            directory: (!server.external).then_some(folder.as_str()),
            names: Names::Optional,
            env: &instance.env,
            clock: &*instance.host.env.clock,
        };
        let listed = instance.loader.load(&source).await;
        listed.map_err(|failure| failure.to_string())
    };
    let failed = |status, message: String| Checked {
        status,
        signed_in: false,
        message,
        models: Vec::new(),
    };
    match listed.await {
        Err(error) => {
            tracing::warn!(%error, "OpenCode could not list its models");
            failed(
                "error",
                "OpenCode could not load its model list.".to_owned(),
            )
        }
        Ok(listed) if listed.is_empty() => failed(
            "warning",
            "OpenCode 2 is running, but it did not list any models yet.".to_owned(),
        ),
        Ok(listed) => {
            let count = listed.len();
            let plural = if count == 1 { "" } else { "s" };
            Checked {
                status: "ready",
                signed_in: true,
                message: format!("OpenCode {version} lists {count} model{plural}."),
                models: provider_models(&listed),
            }
        }
    }
}

/// `path.resolve`: OpenCode names a location without `..` or a trailing slash.
fn resolved(directory: &str) -> String {
    let mut out = PathBuf::new();
    for part in Path::new(directory).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out.display().to_string()
}

fn text(value: &Value) -> Option<String> {
    let text = js::trim(value.as_str()?);
    (!text.is_empty()).then(|| text.to_owned())
}

/// `openCode2SkillsToServerProviderSkills`.
fn skills(listed: &[Value]) -> Vec<Value> {
    let mut skills: Vec<(String, Value)> = listed
        .iter()
        .filter_map(|skill| {
            let id = skill["id"].as_str()?;
            let path = skill["path"].as_str()?;
            // Built-ins report a virtual file; no client should look for it.
            let path = if path == format!("/builtin/{id}.md") {
                format!("skill://{id}")
            } else {
                path.to_owned()
            };
            let mut out = json!({ "name": id, "path": path, "enabled": true });
            if let Some(name) = skill["name"].as_str().filter(|name| *name != id) {
                out["displayName"] = name.into();
            }
            if let Some(description) = text(&skill["description"]) {
                out["description"] = description.clone().into();
                out["shortDescription"] = description.into();
            }
            Some((id.to_owned(), out))
        })
        .collect();
    skills.sort_by(|left, right| locale_compare(&left.0, &right.0));
    skills.into_iter().map(|(_, skill)| skill).collect()
}

/// `openCode2CommandsToServerProviderSlashCommands`: compaction first, then
/// each command once.
fn commands(listed: &[Value]) -> Vec<Value> {
    let mut names = vec!["compact".to_owned()];
    let mut out = crate::catalog::commands(&Value::Null);
    for command in listed {
        let Some(name) = text(&command["name"]) else {
            continue;
        };
        if names.contains(&name) {
            continue;
        }
        names.push(name.clone());
        let mut entry = json!({ "name": name });
        if let Some(description) = text(&command["description"]) {
            entry["description"] = description.into();
        }
        out.push(entry);
    }
    out
}

/// Until both events of the folder's scan came, or the stream ends.
async fn scanned(events: &mut Events, directory: &str) {
    let (mut commands, mut skills) = (false, false);
    while let Some(Ok(event)) = events.next().await {
        if event["location"]["directory"] != directory {
            continue;
        }
        commands |= event["type"] == "command.updated";
        skills |= event["type"] == "skill.updated";
        if commands && skills {
            return;
        }
    }
}

/// `loadOpenCode2Workspace`: until its scan ends a location lists only
/// built-ins, so a folder not seen before is read, waited for and read again.
async fn workspace(
    instance: &Instance,
    api: &Api,
    directory: &str,
) -> Result<(Vec<Value>, Vec<Value>), Failure> {
    // Subscribed before the read: no event from before it is sent.
    let events = api.events().await.ok();
    let read = || async {
        tokio::try_join!(
            api.list("/api/skill", Some(directory)),
            api.list("/api/command", Some(directory)),
        )
    };
    let first = read().await?;
    let seen = instance.scans.seen(&api.base, directory);
    let Some(mut events) = events.filter(|_| !seen) else {
        instance.scans.note(&api.base, directory);
        return Ok(first);
    };
    let limit = probe_timeout(WORKSPACE_TIMEOUT, &instance.env);
    let clock = &*instance.host.env.clock;
    let _ = timeout(clock, limit, scanned(&mut events, directory)).await;
    // A folder loaded before talia listened never announces its scan.
    instance.scans.note(&api.base, directory);
    read().await
}

/// `snapshotForCwd` of a second generation.
pub(crate) async fn folder(
    instance: &Instance,
    cwd: &str,
    machine: &Value,
) -> Option<FolderCatalog> {
    let home = instance.host.cwd.display().to_string();
    let server = instance.v2.connect(&home, &instance.env).await.ok()?;
    let clock = &*instance.host.env.clock;
    let models = Source {
        api: &server.api,
        directory: Some(cwd),
        // A project's configuration can define providers of its own.
        names: Names::Required,
        env: &instance.env,
        clock,
    };
    let directory = resolved(cwd);
    let listed = workspace(instance, &server.api, &directory);
    let limit = 2 * probe_timeout(WORKSPACE_TIMEOUT, &instance.env);
    let (models, listed) = tokio::join!(models.settled(), timeout(clock, limit, listed));
    let (skill_list, command_list) = listed?.ok()?;
    let custom = &instance.settings.custom_models;
    let models = models.map(|listed| Value::Array(with_custom(provider_models(&listed), custom)));
    let models_pending = models.is_none();
    Some(FolderCatalog {
        skills: Value::Array(skills(&skill_list)),
        slash_commands: Value::Array(commands(&command_list)),
        pending: false,
        models: models.filter(|models| *models != machine["models"]),
        models_pending,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against what upstream makes of the same lists (`tests/oracle`).
    #[test]
    fn upstream_lists_the_same() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/catalog2.json"))
                .expect("generated");
        let items = |value: &Value| value.as_array().expect("a list").clone();
        let found = Value::Array(skills(&items(&fixture["skills"]["input"])));
        assert_eq!(found, fixture["skills"]["expected"]);
        let found = Value::Array(commands(&items(&fixture["commands"]["input"])));
        assert_eq!(found, fixture["commands"]["expected"]);
    }
}
