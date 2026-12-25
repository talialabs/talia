//! What another server's settings say and these do not: for an import into a
//! server that has settings of its own, which stay.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use talia_kernel::{Cause, SettingsTaken, cause};
use talia_store::{StateDir, Store};

use crate::error::ServerSettingsError;
use crate::file::whole_keys;
use crate::keybindings::{Keybindings, Rule};
use crate::schema;
use crate::service::SettingsService;
use crate::value::Object;

const PROJECTS: &str = "projectSettingsOverrides";
const PULL: &str = "defaultAutoPull";

/// How a keybinding is named in the answer.
fn named(rule: &Rule) -> String {
    format!("{} ({})", rule.command, rule.key)
}

/// [`talia_kernel::SettingsWriter::take_in`].
pub(crate) async fn take_in(
    service: &Arc<SettingsService>,
    keybindings: &Arc<Keybindings>,
    state: &Path,
    projects: &BTreeMap<String, String>,
    before: &BTreeSet<String>,
) -> Result<SettingsTaken, Cause> {
    // Loaded as the server they belong to would, so that both are in the form
    // of today.
    let database = Store::beside(StateDir::new(state)).await.map_err(cause)?;
    let other = SettingsService::new(state).with_database(Arc::new(database.clone()));
    let other = Arc::new(other);
    let loaded = other.load().await.map(|()| other.stored());
    database.close().await;
    let mut theirs = loaded.map_err(cause)?.map_err(cause)?;
    rename_projects(&mut theirs, projects);
    let (mut taken, mut kept) = service.merge(theirs, before.clone()).await.map_err(cause)?;
    taken.sort();
    kept.sort();

    let path = state.join("keybindings.json");
    let (keybindings, before) = (keybindings.clone(), before.clone());
    let rules = tokio::task::spawn_blocking(move || match std::fs::read(&path) {
        Ok(bytes) => {
            let theirs = String::from_utf8_lossy(&bytes);
            let came_before = |rule: &Rule| before.contains(&named(rule));
            keybindings.take_in(&theirs, came_before).map_err(cause)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(cause(error)),
    });
    let (came, stayed) = rules.await.map_err(cause)??;
    let told = |rules: Vec<Rule>| rules.iter().map(named).collect();
    Ok(SettingsTaken {
        taken,
        kept,
        keybindings_taken: told(came),
        keybindings_kept: told(stayed),
    })
}

/// The settings of projects under the ids the projects have here.
fn rename_projects(settings: &mut Value, projects: &BTreeMap<String, String>) {
    let Some(entries) = settings.get_mut(PROJECTS).and_then(Value::as_object_mut) else {
        return;
    };
    *entries = { std::mem::take(entries).into_iter() }
        .filter_map(|(id, entry)| Some((projects.get(&id)?.clone(), entry)))
        .collect();
}

/// `mine` with what `theirs` has besides, and what came and what stayed.
/// `before` are the paths that came earlier.
///
/// # Errors
///
/// When the defaults do not decode.
pub(crate) fn merged(
    mine: &Value,
    theirs: &Value,
    before: &BTreeSet<String>,
) -> Result<(Value, Vec<String>, Vec<String>), schema::Failed> {
    let defaults = schema::default_settings()?;
    let whole = whole_keys(&defaults);
    let mut merge = Merge {
        whole: &whole,
        before,
        taken: Vec::new(),
        kept: Vec::new(),
    };
    let mut next = mine.clone();
    if let (Some(mine), Some(theirs)) = (next.as_object_mut(), theirs.as_object()) {
        merge.fields(mine, theirs, defaults.as_object(), "");
    }
    Ok((next, merge.taken, merge.kept))
}

struct Merge<'a> {
    /// Settings that are one value though they are objects.
    whole: &'a [&'a str],
    before: &'a BTreeSet<String>,
    taken: Vec<String>,
    kept: Vec<String>,
}

impl Merge<'_> {
    /// Whether the setting, or one that it is in, came earlier.
    fn came_before(&self, at: &str) -> bool {
        self.before.iter().any(|path| {
            at.strip_prefix(path.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
    }

    fn fields(
        &mut self,
        mine: &mut Object,
        theirs: &Object,
        defaults: Option<&Object>,
        place: &str,
    ) {
        for (key, their) in theirs {
            let at = match place {
                "" => key.clone(),
                place => format!("{place}.{key}"),
            };
            let default = defaults.and_then(|defaults| defaults.get(key));
            let own = mine.get(key);
            if default == Some(their) || own == Some(their) {
                continue;
            }
            let is_free = (own == default || own.is_none()) && !self.came_before(&at);
            // Of a project that is on both sides, each setting for itself.
            let is_project = place == PROJECTS;
            let of_defaults = default.and_then(Value::as_object);
            let within = is_project || (of_defaults.is_some() && !self.whole.contains(&&**key));
            match (mine.get_mut(key), their) {
                (Some(Value::Object(mine)), Value::Object(theirs)) if within => {
                    self.fields(mine, theirs, of_defaults, &at);
                }
                _ if is_free => {
                    mine.insert(key.clone(), their.clone());
                    self.taken.push(at);
                }
                _ => self.kept.push(at),
            }
        }
    }
}

impl SettingsService {
    /// Takes what `theirs`, settings in the stored form, has and these do not.
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub(crate) async fn merge(
        self: &Arc<Self>,
        theirs: Value,
        before: BTreeSet<String>,
    ) -> Result<(Vec<String>, Vec<String>), ServerSettingsError> {
        let path = self.path().to_owned();
        let (told, hears) = std::sync::mpsc::channel();
        self.change(move |current| {
            let (next, taken, kept) = merged(current, &theirs, &before).map_err(|error| {
                ServerSettingsError::new("normalize", &path).because("Error", error)
            })?;
            // The one who asked waits for it.
            let _ = told.send((taken, kept));
            Ok(next)
        })
        .await?;
        Ok(hears.recv().unwrap_or_default())
    }

    /// [`talia_kernel::SettingsWriter::hold_pulls`].
    ///
    /// # Errors
    ///
    /// As [`Self::update`].
    pub(crate) async fn hold_pulls(
        self: &Arc<Self>,
        projects: Vec<String>,
    ) -> Result<bool, ServerSettingsError> {
        let (told, hears) = std::sync::mpsc::channel();
        self.change(move |current| {
            let mut next = current.clone();
            let is_on = next.get(PULL) == Some(&Value::Bool(true));
            let _ = told.send(is_on);
            let writes = is_on && !projects.is_empty();
            if let Some(settings) = next.as_object_mut().filter(|_| writes) {
                let entries = settings
                    .entry(PROJECTS)
                    .or_insert_with(|| Value::Object(Object::new()));
                for project in projects {
                    let entry = entries.as_object_mut().map(|entries| {
                        entries
                            .entry(project)
                            .or_insert_with(|| Value::Object(Object::new()))
                    });
                    if let Some(entry) = entry.and_then(Value::as_object_mut) {
                        entry.entry(PULL).or_insert(Value::Bool(false));
                    }
                }
            }
            Ok(next)
        })
        .await?;
        Ok(hears.recv().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_is_set_here_stays_and_the_rest_comes() {
        let base = schema::default_settings().unwrap();
        let with = |changes: Value| {
            let mut settings = base.clone();
            for (key, value) in changes.as_object().unwrap() {
                settings[key] = value.clone();
            }
            settings
        };
        let model = |model: &str| json!({"instanceId": "claudeAgent", "model": model});
        let account = |name: &str| json!({"driver": "claudeAgent", "displayName": name});
        let mine = with(json!({
            "sidebarAutoSettleAfterDays": 9,
            "textGenerationModelSelection": model("mine"),
            "providerInstances": {"both": account("Mine")},
            "projectSettingsOverrides": {"p": {"branchNamePrefix": "mine"}},
        }));
        let theirs = with(json!({
            "sidebarAutoSettleAfterDays": 3,
            "threadGroupsEnabled": true,
            "textGenerationModelSelection": model("theirs"),
            "providerInstances": {"both": account("Theirs"), "work": account("Work")},
            "projectSettingsOverrides": {
                "p": {"branchNamePrefix": "theirs", "defaultThreadEnvMode": "worktree"},
                "q": {"branchNamePrefix": "q"},
            },
        }));
        let nothing = BTreeSet::new();
        let (next, taken, kept) = merged(&mine, &theirs, &nothing).unwrap();
        assert_eq!(
            next,
            with(json!({
                "sidebarAutoSettleAfterDays": 9,
                "threadGroupsEnabled": true,
                "textGenerationModelSelection": model("mine"),
                "providerInstances": {"both": account("Mine"), "work": account("Work")},
                "projectSettingsOverrides": {
                    "p": {"branchNamePrefix": "mine", "defaultThreadEnvMode": "worktree"},
                    "q": {"branchNamePrefix": "q"},
                },
            }))
        );
        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };
        assert_eq!(
            sorted(taken.clone()),
            [
                "projectSettingsOverrides.p.defaultThreadEnvMode",
                "projectSettingsOverrides.q",
                "providerInstances.work",
                "threadGroupsEnabled",
            ]
        );
        assert_eq!(
            sorted(kept),
            [
                "projectSettingsOverrides.p.branchNamePrefix",
                "providerInstances.both",
                "sidebarAutoSettleAfterDays",
                "textGenerationModelSelection",
            ]
        );
        // A second time nothing is left to come, and what somebody took back
        // since does not come again.
        assert_eq!(
            merged(&next, &theirs, &nothing).unwrap().1,
            Vec::<String>::new()
        );
        let before: BTreeSet<String> = sorted(taken).into_iter().collect();
        let (again, taken, kept) = merged(&mine, &theirs, &before).unwrap();
        assert_eq!((again, taken), (mine, Vec::new()));
        assert_eq!(kept.len(), 8);
    }
}
