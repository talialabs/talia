//! What another server's settings say and these do not: for an import into a
//! server that has settings of its own, which stay.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use talia_kernel::{Cause, KeysToTake, OF_AN_OLD_IMPORT, SettingsTaken, StoredSettings, cause};
use talia_store::{StateDir, Store};

use crate::error::ServerSettingsError;
use crate::file::whole_keys;
use crate::keybindings::{Keybindings, Rule};
use crate::migrate::{
    derive_legacy_project_overrides, migrate_provider_display_names, with_idle_compaction,
};
use crate::schema;
use crate::service::SettingsService;
use crate::take_keys::bare;
use crate::value::{Object, set};

const PROJECTS: &str = "projectSettingsOverrides";
const PULL: &str = "defaultAutoPull";
/// Whether the settings of projects have moved here from their rows. It has to
/// come, or a start would read those of the other app from the rows again.
const FOLDED: &str = "projectSettingsFolded";
/// These repeat other settings for older clients: a merge makes them anew.
const REPEATED: [&str; 4] = [
    "compactIdleThreads",
    "projectAgentBrowserAccessOverrides",
    "projectAutoPullOverrides",
    "projectScriptOverrides",
];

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
    keys: Option<KeysToTake<'_>>,
) -> Result<SettingsTaken, Cause> {
    // Loaded as the server they belong to would, so that both are in the form
    // of today.
    let database = Store::beside(StateDir::new(state)).await.map_err(cause)?;
    let other = SettingsService::new(state).with_database(Arc::new(database.clone()));
    let other = Arc::new(other);
    let loaded = other.load().await;
    database.close().await;
    loaded.map_err(cause)?;
    // What a server runs with instead of a file that it cannot read is nothing
    // that anybody set.
    let failure = other.failure().map_err(cause)?;
    let mut sorted = Sorted::default();
    let mut taken_keys = None;
    if failure.is_none() {
        let mut theirs = other.stored().map_err(cause)?;
        rename_projects(&mut theirs, projects);
        let merged = service.merge(theirs.clone(), before.clone());
        sorted = merged.await.map_err(cause)?;
        // Now the entries are here that they belong to.
        if let Some(keys) = keys {
            taken_keys = service.take_keys(theirs, keys).await;
        }
    }
    sorted.taken.sort();
    sorted.kept.sort();

    let path = state.join("keybindings.json");
    let (keybindings, before) = (keybindings.clone(), before.clone());
    let rules = tokio::task::spawn_blocking(move || match std::fs::read(&path) {
        Ok(bytes) => {
            let theirs = String::from_utf8_lossy(&bytes);
            let came_before = |rule: &Rule| before.contains(&named(rule));
            keybindings.take_in(&theirs, came_before).map_err(cause)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((Sorted::default(), 0)),
        Err(error) => Err(cause(error)),
    });
    // The settings are here already, whatever becomes of these.
    let (rules, keybindings_failed) = match rules.await.map_err(cause).and_then(|rules| rules) {
        Ok((rules, 0)) => (rules, None),
        Ok((rules, count)) => (rules, Some(format!("{count} of the file cannot be read"))),
        Err(error) => (Sorted::default(), Some(error.to_string())),
    };
    let told = |rules: &[Rule]| -> Vec<String> { rules.iter().map(named).collect() };
    let mut on_both = sorted.same;
    on_both.extend(told(&rules.same));
    Ok(SettingsTaken {
        taken: sorted.taken,
        kept: sorted.kept,
        settings_failed: failure.map(|failure| unread(&failure.message)),
        keybindings_taken: told(&rules.taken),
        keybindings_kept: told(&rules.kept),
        keybindings_failed,
        on_both,
        keys: taken_keys,
        here: StoredSettings(service.stored().map_err(cause)?),
    })
}

/// Which place in a file of settings cannot be read. The rest of what the
/// failure says may quote a value, which may be a key.
fn unread(message: &str) -> String {
    let place = { message.lines().map(str::trim) }.find(|line| line.starts_with("at ["));
    let place = place.map(|place| format!(" {place}")).unwrap_or_default();
    format!("this version of talia cannot read settings.json{place}")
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

/// What becomes of the settings, or the keybindings, of another server.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Sorted<T> {
    /// It is here now.
    pub taken: Vec<T>,
    /// It is another here, or somebody took it back.
    pub kept: Vec<T>,
    /// It was the same here.
    pub same: Vec<T>,
}

impl<T> Default for Sorted<T> {
    fn default() -> Self {
        Self {
            taken: Vec::new(),
            kept: Vec::new(),
            same: Vec::new(),
        }
    }
}

/// The stored settings of a server on which nobody has set anything: what a load
/// adds to the defaults is nothing that anybody chose.
fn untouched() -> Result<Value, schema::Failed> {
    let mut settings = schema::default_settings()?;
    with_idle_compaction(&mut settings);
    migrate_provider_display_names(&mut settings);
    Ok(settings)
}

/// `mine` with what `theirs` has besides, and what became of each setting there
/// that is no default. `before` are the paths that came earlier.
///
/// # Errors
///
/// When the defaults do not decode.
pub(crate) fn merged(
    mine: &Value,
    theirs: &Value,
    before: &BTreeSet<String>,
) -> Result<(Value, Sorted<String>), schema::Failed> {
    let defaults = untouched()?;
    let whole = whole_keys(&defaults);
    let mut before = Cow::Borrowed(before);
    if before.contains(OF_AN_OLD_IMPORT) {
        before.to_mut().remove("idleCompaction");
    }
    let mut merge = Merge {
        whole: &whole,
        before: &before,
        sorted: Sorted::default(),
    };
    let mut next = mine.clone();
    // An entry whose key is saved here is the one that comes without it.
    let (here, there) = (without_secrets(mine), without_secrets(theirs));
    let bare = Pair(Some(&here), Some(&there));
    if let (Some(mine), Some(theirs)) = (next.as_object_mut(), theirs.as_object()) {
        merge.fields(mine, theirs, defaults.as_object(), "", bare);
    }
    if theirs.get(FOLDED) == Some(&Value::Bool(true)) {
        set(&mut next, FOLDED, Value::Bool(true));
    }
    with_idle_compaction(&mut next);
    derive_legacy_project_overrides(&mut next);
    Ok((next, merge.sorted))
}

/// `settings` with every secret empty and none marked as saved, to compare the
/// entries that have them.
fn without_secrets(settings: &Value) -> Value {
    fn empty(value: &mut Value) {
        match value {
            // A variable or a header of an MCP server.
            Value::Object(fields) => {
                let is_secret = ["sensitive", "valueRedacted"]
                    .iter()
                    .any(|flag| fields.get(*flag) == Some(&Value::Bool(true)));
                if is_secret && fields.get("value").is_none_or(Value::is_string) {
                    fields.insert("value".to_owned(), Value::from(""));
                    fields.shift_remove("valueRedacted");
                    fields.shift_remove("storedAs");
                }
                fields.values_mut().for_each(empty);
            }
            Value::Array(entries) => entries.iter_mut().for_each(empty),
            _ => {}
        }
    }
    let mut bare = bare(settings);
    empty(&mut bare);
    bare
}

/// The same place in the settings here and there, without secrets.
#[derive(Clone, Copy)]
struct Pair<'a>(Option<&'a Value>, Option<&'a Value>);

impl Pair<'_> {
    fn at(self, key: &str) -> Self {
        let Self(here, there) = self;
        Self(
            here.and_then(|settings| settings.get(key)),
            there.and_then(|settings| settings.get(key)),
        )
    }

    fn is_same(self) -> bool {
        self.0.is_some() && self.0 == self.1
    }
}

struct Merge<'a> {
    /// Settings that are one value though they are objects.
    whole: &'a [&'a str],
    before: &'a BTreeSet<String>,
    sorted: Sorted<String>,
}

impl Merge<'_> {
    fn fields(
        &mut self,
        mine: &mut Object,
        theirs: &Object,
        defaults: Option<&Object>,
        place: &str,
        bare: Pair<'_>,
    ) {
        for (key, their) in theirs {
            let at = match place {
                "" => key.clone(),
                place => format!("{place}.{key}"),
            };
            let default = defaults.and_then(|defaults| defaults.get(key));
            let is_told = at != FOLDED && !REPEATED.contains(&&*at);
            if default == Some(their) || !is_told {
                continue;
            }
            // Each setting of a project for itself, also where the project has
            // none here: the next import has to know them one by one.
            let of_defaults = default.and_then(Value::as_object);
            let within =
                place == PROJECTS || (of_defaults.is_some() && !self.whole.contains(&key.as_str()));
            if let (true, Value::Object(theirs)) = (within, their) {
                let is_new = !mine.contains_key(key);
                let entry = mine
                    .entry(key.clone())
                    .or_insert_with(|| Value::Object(Object::new()));
                if let Value::Object(entry) = entry {
                    self.fields(entry, theirs, of_defaults, &at, bare.at(key));
                    if is_new && entry.is_empty() {
                        mine.remove(key);
                    }
                    continue;
                }
            }
            let own = mine.get(key);
            if own == Some(their) || bare.at(key).is_same() {
                self.sorted.same.push(at);
            } else if (own == default || own.is_none()) && !self.before.contains(&at) {
                mine.insert(key.clone(), their.clone());
                self.sorted.taken.push(at);
            } else {
                self.sorted.kept.push(at);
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
    ) -> Result<Sorted<String>, ServerSettingsError> {
        let path = self.path().to_owned();
        let (told, hears) = std::sync::mpsc::channel();
        self.change(move |current| {
            let (next, sorted) = merged(current, &theirs, &before).map_err(|error| {
                ServerSettingsError::new("normalize", &path).because("Error", error)
            })?;
            // The one who asked waits for it.
            let _ = told.send(sorted);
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
            // The load before this has moved what the rows of the projects here
            // say. The rows that are about to come may be older than the settings
            // that come after them, and nothing is to be read from them.
            if !projects.is_empty() {
                set(&mut next, FOLDED, Value::Bool(true));
            }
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

    /// Or a setting that somebody chose there would not come, as it looked as if
    /// somebody had chosen another one here.
    #[tokio::test]
    async fn a_server_that_nobody_changed_has_nothing_set() {
        let folder = tempfile::tempdir().unwrap();
        let state = StateDir::new(folder.path());
        let database = Store::open(talia_store::Options::new(state)).await.unwrap();
        let service = SettingsService::new(folder.path()).with_database(Arc::new(database));
        let service = Arc::new(service);
        service.load().await.unwrap();
        assert_eq!(service.stored().unwrap(), untouched().unwrap());
    }

    /// The mode is one setting, though the file has it twice.
    #[test]
    fn the_mode_of_compaction_comes_whole_or_not_at_all() {
        let nothing = BTreeSet::new();
        let fresh = untouched().unwrap();
        let with = |mode: &str| {
            let mut settings = fresh.clone();
            crate::migrate::set_idle_compaction(&mut settings, mode);
            settings
        };
        let theirs = with("beforeCacheExpires");
        let (next, sorted) = merged(&fresh, &theirs, &nothing).unwrap();
        assert_eq!(
            (next, sorted.taken),
            (theirs.clone(), vec!["idleCompaction".to_owned()])
        );
        assert_eq!((sorted.kept, sorted.same), (vec![], vec![]));

        // A note of it counts, but not one from when it could not come.
        let mut before = BTreeSet::from(["idleCompaction".to_owned()]);
        let again = merged(&fresh, &theirs, &before).unwrap().1;
        assert_eq!((again.taken.len(), again.kept.len()), (0, 1));
        before.insert(OF_AN_OLD_IMPORT.to_owned());
        let again = merged(&fresh, &theirs, &before).unwrap().1;
        assert_eq!((again.taken.len(), again.kept.len()), (1, 0));

        let mine = with("off");
        let (next, sorted) = merged(&mine, &theirs, &nothing).unwrap();
        assert_eq!(
            (next, sorted.kept),
            (mine, vec!["idleCompaction".to_owned()])
        );
        assert_eq!((sorted.taken, sorted.same), (vec![], vec![]));
    }

    /// Under the ids that the projects have here, and nobody is told of it.
    #[test]
    fn what_repeats_other_settings_is_made_anew() {
        let mine = untouched().unwrap();
        let mut theirs = mine.clone();
        theirs[PROJECTS] = json!({"here": {PULL: true}});
        theirs["projectAutoPullOverrides"] = json!({"there": true});
        theirs["projectScriptOverrides"] = json!({"there": []});
        theirs[FOLDED] = json!(true);
        let (next, sorted) = merged(&mine, &theirs, &BTreeSet::new()).unwrap();
        assert_eq!(
            sorted.taken,
            ["projectSettingsOverrides.here.defaultAutoPull"]
        );
        assert_eq!((sorted.kept, sorted.same), (vec![], vec![]));
        assert_eq!(next["projectAutoPullOverrides"], json!({"here": true}));
        assert_eq!(next["projectScriptOverrides"], json!({}));
        assert_eq!(next[FOLDED], json!(true));
    }

    /// The one whose key came the last time, and lacks another one still.
    #[test]
    fn an_entry_is_the_same_whatever_secrets_are_saved() {
        let secret = |name: &str, is_saved: bool| {
            let mut secret = json!({"name": name, "value": "", "sensitive": true});
            if is_saved {
                secret["valueRedacted"] = json!(true);
                secret["storedAs"] = json!("elsewhere");
            }
            secret
        };
        let with = |is_saved: bool, address: &str| {
            let mut settings = untouched().unwrap();
            settings["providerInstances"] = json!({"work": {"driver": "claudeAgent",
                "environment": [secret("KEY", is_saved), secret("TOKEN", false)]}});
            settings["mcpServers"] = json!({"docs": {"transport": {"type": "http",
                "url": address, "headers": [secret("Authorization", is_saved)]}}});
            settings
        };
        let nothing = BTreeSet::new();
        let (mine, theirs) = (
            with(true, "https://a.invalid"),
            with(false, "https://a.invalid"),
        );
        let (next, mut sorted) = merged(&mine, &theirs, &nothing).unwrap();
        assert_eq!(
            (next, sorted.kept, sorted.taken),
            (mine.clone(), vec![], vec![])
        );
        sorted.same.sort();
        assert_eq!(sorted.same, ["mcpServers.docs", "providerInstances.work"]);
        // What is not a secret still counts.
        let theirs = with(false, "https://b.invalid");
        let kept = merged(&mine, &theirs, &nothing).unwrap().1.kept;
        assert_eq!(kept, ["mcpServers.docs"]);
    }

    #[test]
    fn what_is_set_here_stays_and_the_rest_comes() {
        let base = untouched().unwrap();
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
        let (next, Sorted { taken, kept, same }) = merged(&mine, &theirs, &nothing).unwrap();
        assert_eq!(same, [""; 0]);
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
                "projectSettingsOverrides.q.branchNamePrefix",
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
        let again = merged(&next, &theirs, &nothing).unwrap().1;
        assert_eq!(
            (sorted(again.same), again.taken.len()),
            (sorted(taken.clone()), 0)
        );
        let mut before: BTreeSet<String> = taken.into_iter().collect();
        let (again, Sorted { taken, kept, .. }) = merged(&mine, &theirs, &before).unwrap();
        assert_eq!((again, taken), (mine.clone(), Vec::new()));
        assert_eq!(kept.len(), 8);
        // One that is new there comes, also of a project that came before.
        before.remove("projectSettingsOverrides.q.branchNamePrefix");
        let taken = merged(&mine, &theirs, &before).unwrap().1.taken;
        assert_eq!(taken, ["projectSettingsOverrides.q.branchNamePrefix"]);
    }
}
