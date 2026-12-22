//! Whether a person signed in to an instance's agent here
//! (`authenticationState.ts`), and what signing in and out needs of this crate.
//! The signing in itself is `talia-sign-ins`'.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use talia_app::{Need, ServerOptions};
use talia_claude_cli::{Command, Spawner};
use talia_kernel::{Cause, Env};

use crate::agents::Shared;
use crate::feature::Caches;
use crate::launch;
use crate::settings::{Instance, Source};
use crate::snapshot::Inspection;

/// Variables that move where an agent keeps its login.
const PROFILES: [&str; 6] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "APPDATA",
    "LOCALAPPDATA",
];

pub(crate) fn hex(value: &Value) -> String {
    use std::fmt::Write;

    let digest = Sha256::digest(value.to_string().as_bytes());
    digest.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// Agents of one kind are assumed to share their credentials (`agentKey`).
#[must_use]
pub fn agent_key(id: &str, instance: &Instance) -> String {
    match &instance.source {
        Source::Local => format!("local:{id}"),
        Source::Registry(agent) => agent.clone(),
    }
}

/// What a confirmed sign-in of one instance holds for, and where it is kept.
#[derive(Clone)]
pub struct Record {
    file: PathBuf,
    /// Cosmetic settings and models do not change the account.
    binding: String,
    pub(crate) agent_key: String,
}

impl Record {
    #[must_use]
    pub fn new(base: &Path, id: &str, instance: &Instance) -> Self {
        let local = instance.source == Source::Local;
        let profiles: Vec<Option<String>> = PROFILES
            .iter()
            .map(|name| talia_claude::settings::var(&instance.env, name).map(str::to_owned))
            .collect();
        let binding = json!({
            "source": local.then_some("local"),
            "commandArgs": local.then_some(&instance.command_args),
            "agentId": Shared::registry_id(instance),
            "commandPath": instance.command_path,
            "distribution": instance.distribution.map(|kind| format!("{kind:?}")),
            "authMethodId": instance.auth_method_id,
            "environment": instance.variables,
            "profiles": profiles,
        });
        let name = format!("acp-auth-{}.json", hex(&json!(id)));
        Self {
            file: base.join("caches").join(name),
            binding: hex(&binding),
            agent_key: agent_key(id, instance),
        }
    }

    /// Whether a sign-in was confirmed for these settings. One for others is
    /// forgotten.
    #[must_use]
    pub fn confirmed(&self) -> bool {
        let saved = std::fs::read_to_string(&self.file).ok();
        let saved: Option<Value> = saved.and_then(|text| serde_json::from_str(&text).ok());
        let Some(saved) = saved else { return false };
        if saved["binding"] != self.binding.as_str() {
            self.keep(false);
            return false;
        }
        saved["authenticated"] == true
    }

    pub(crate) fn keep(&self, signed_in: bool) {
        let text = json!({"binding": self.binding, "authenticated": signed_in}).to_string();
        if let Err(error) = write(&self.file, &text) {
            tracing::warn!(%error, "could not save ACP sign-in confirmation");
        }
    }
}

/// All of the file at once, or what was there.
fn write(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;

    let folder = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    new.write_all(text.as_bytes())?;
    new.persist(file).map_err(|error| error.error)?;
    Ok(())
}

/// What the registry's driver lends to whoever signs in to its agents.
pub struct Accounts {
    pub(crate) agents: Arc<Shared>,
    pub(crate) env: Need<Env>,
    pub(crate) options: Need<ServerOptions>,
    pub(crate) caches: Caches,
}

impl Accounts {
    /// The instance as its entry in the settings has it.
    pub fn instance(&self, entry: &Value) -> Result<Arc<Instance>, Cause> {
        crate::feature::read(entry)
    }

    /// Whether the agent is there to be started, which signing in does not do
    /// for a person who has not prepared it.
    pub async fn ready(&self, instance: &Arc<Instance>) -> bool {
        match (Shared::registry_id(instance), self.agents.agents()) {
            (Some(id), Some(agents)) => agents.inspect(instance, id).await.is_ready(),
            _ => {
                let instance = Arc::clone(instance);
                let looked = tokio::task::spawn_blocking(move || launch::inspect(&instance));
                matches!(looked.await, Ok(Inspection::Ready))
            }
        }
    }

    /// How the agent is started.
    pub async fn command(&self, instance: &Arc<Instance>) -> Result<Command, String> {
        launch::start(&self.agents, instance, &self.cwd(), Vec::new()).await
    }

    #[must_use]
    pub fn cwd(&self) -> PathBuf {
        self.options.get().cwd.clone()
    }

    /// What starts the agent.
    #[must_use]
    pub fn spawner(&self) -> Arc<dyn Spawner> {
        Arc::new(self.agents.spawner(Arc::clone(&self.env.get().uuids)))
    }

    /// Keeps what a sign-in or a sign-out came to, and has the next check ask
    /// the agent again. A sign-out holds for all that share the credentials.
    pub fn signed_in(&self, id: &str, instance: &Instance, signed_in: bool) {
        let record = Record::new(&self.options.get().base_dir, id, instance);
        record.keep(signed_in);
        let caches = self.caches.lock().unwrap_or_else(PoisonError::into_inner);
        for ((other, _), cache) in caches.iter() {
            let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
            let shares = cache.agent_key() == Some(record.agent_key.as_str());
            if other == id || (shares && !signed_in) {
                cache.account_changed(signed_in);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_claude_cli::Env;

    use super::*;

    fn instance(home: &Path, method: &str) -> Instance {
        let entry = json!({"config": {"agentId": "shared", "authMethodId": method}});
        Instance::read(&entry, &Env::default(), home).unwrap()
    }

    #[test]
    fn a_confirmed_sign_in_holds_for_the_settings_it_was_made_with() {
        let folder = tempfile::tempdir().unwrap();
        let record = Record::new(folder.path(), "one", &instance(folder.path(), "web"));
        assert!(!record.confirmed());
        record.keep(true);
        assert!(record.confirmed());

        let other = Record::new(folder.path(), "one", &instance(folder.path(), "key"));
        assert!(!other.confirmed());
        // It was forgotten, also for the settings from before.
        assert!(!record.confirmed());
    }
}
