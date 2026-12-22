//! The browser profiles the clients tell of, which agents choose from
//! (`profileReporter` and `resolveOpenProfile` of `ServerBrowser.ts`). Each
//! client knows only its own, so the catalog is their union while they stay
//! connected. The last one is kept on disk for agents and scheduled tasks that
//! open a profile after a restart.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use talia_app::ClientSession;

use super::profiles::{DEFAULT, INCOGNITO};
use crate::tools::broker::HostError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Persistent,
    Incognito,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub kind: Kind,
}

/// The profiles of one client's settings, or of the catalog.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub profiles: Vec<Profile>,
    pub default_profile_id: String,
}

/// `BUILT_IN_BROWSER_PROFILES`.
fn built_in() -> Vec<Profile> {
    [
        (DEFAULT, "Default", Kind::Persistent),
        (INCOGNITO, "Incognito", Kind::Incognito),
    ]
    .map(|(id, name, kind)| Profile {
        id: id.to_owned(),
        name: name.to_owned(),
        kind,
    })
    .into()
}

/// The built-in profiles and then the others, each id once: only the built-in
/// incognito one keeps nothing.
fn resolved(reported: Catalog) -> Catalog {
    let mut profiles = built_in();
    for mut profile in reported.profiles {
        if profiles.iter().all(|held| held.id != profile.id) {
            profile.kind = Kind::Persistent;
            profiles.push(profile);
        }
    }
    let wanted = reported.default_profile_id;
    let known = profiles.iter().any(|profile| profile.id == wanted);
    Catalog {
        default_profile_id: if known { wanted } else { DEFAULT.to_owned() },
        profiles,
    }
}

struct Client {
    /// Gone with the connection.
    session: Weak<ClientSession>,
    report: Catalog,
}

#[derive(Default)]
struct State {
    /// In the order of their last reports.
    clients: Vec<Client>,
    /// The newest one a client said to record at.
    frame_rate: Option<u32>,
    catalog: Option<Catalog>,
    /// What the file holds.
    saved: String,
}

impl State {
    /// Forgets the clients that left and, while some stay, makes the catalog
    /// theirs.
    fn rebuild(&mut self) {
        self.clients
            .retain(|client| client.session.strong_count() > 0);
        let Some(latest) = self.clients.last() else {
            return;
        };
        let default_profile_id = latest.report.default_profile_id.clone();
        let mut profiles: Vec<Profile> = Vec::new();
        for profile in self.clients.iter().flat_map(|c| &c.report.profiles) {
            match profiles.iter_mut().find(|held| held.id == profile.id) {
                Some(held) => held.clone_from(profile),
                None => profiles.push(profile.clone()),
            }
        }
        self.catalog = Some(resolved(Catalog {
            profiles,
            default_profile_id,
        }));
    }
}

pub struct Reported {
    path: PathBuf,
    state: Mutex<State>,
}

impl Reported {
    #[must_use]
    pub fn load(state_dir: &Path) -> Self {
        let path = state_dir.join("server-browser/reported-profiles.json");
        let saved = std::fs::read_to_string(&path).unwrap_or_default();
        let catalog = serde_json::from_str::<Catalog>(&saved).map(resolved);
        if let Err(error) = &catalog
            && !saved.is_empty()
        {
            tracing::warn!(%error, "ignoring invalid saved browser profiles");
        }
        Self {
            path,
            state: Mutex::new(State {
                clients: Vec::new(),
                frame_rate: None,
                catalog: catalog.ok(),
                saved,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Frames a second of an agent's recording.
    #[must_use]
    pub fn frame_rate(&self) -> u32 {
        self.lock().frame_rate.unwrap_or(30)
    }

    /// Takes what one client's settings hold.
    pub fn report(&self, session: &Arc<ClientSession>, report: Catalog, frame_rate: Option<u32>) {
        let mut state = self.lock();
        state.frame_rate = frame_rate.or(state.frame_rate);
        let gone = Arc::downgrade(session);
        state.clients.retain(|c| !c.session.ptr_eq(&gone));
        state.clients.push(Client {
            session: gone,
            report,
        });
        state.rebuild();
        if let Err(error) = self.save(&mut state) {
            tracing::warn!(%error, "failed to save reported browser profiles");
        }
    }

    fn save(&self, state: &mut State) -> std::io::Result<()> {
        let Some(catalog) = &state.catalog else {
            return Ok(());
        };
        let own = |profile: &&Profile| built_in().iter().all(|held| held.id != profile.id);
        let contents = talia_json::stringify(&json!({
            "profiles": catalog.profiles.iter().filter(own).collect::<Vec<_>>(),
            "defaultProfileId": catalog.default_profile_id,
        }));
        if contents == state.saved {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let written = self.path.with_extension("json.tmp");
        std::fs::write(&written, &contents)?;
        std::fs::rename(&written, &self.path)?;
        state.saved = contents;
        Ok(())
    }

    fn profiles(&self) -> (Vec<Profile>, Option<String>) {
        let mut state = self.lock();
        state.rebuild();
        match &state.catalog {
            Some(catalog) => (
                catalog.profiles.clone(),
                Some(catalog.default_profile_id.clone()),
            ),
            None => (built_in(), None),
        }
    }

    /// The profiles as an agent is told of them, and the default once a client
    /// has said which.
    #[must_use]
    pub fn status(&self) -> (Value, Option<String>) {
        let (profiles, default) = self.profiles();
        let listed = profiles
            .into_iter()
            .map(|profile| {
                let mut listed = json!({ "id": profile.id, "name": profile.name });
                if profile.kind == Kind::Incognito {
                    listed["incognito"] = true.into();
                }
                listed
            })
            .collect();
        (listed, default)
    }

    /// The profile a new agent tab gets: the one asked for by id or name, or
    /// the reported default.
    pub fn resolve(&self, asked: Option<&str>) -> Result<Option<String>, HostError> {
        let (profiles, default) = self.profiles();
        let Some(asked) = asked else {
            return Ok(default);
        };
        let wanted = asked.to_lowercase();
        let found = profiles.iter().find(|p| p.id == asked).or_else(|| {
            profiles
                .iter()
                .find(|profile| profile.name.to_lowercase() == wanted)
        });
        match found {
            Some(profile) => Ok(Some(profile.id.clone())),
            None => {
                let choices: Vec<String> = profiles
                    .iter()
                    .map(|p| format!("{} (id {})", p.name, p.id))
                    .collect();
                Err(HostError {
                    tag: "PreviewAutomationUnknownProfileError".to_owned(),
                    message: format!(
                        "No browser profile is named \"{asked}\". Use one of: {}.",
                        choices.join(", ")
                    ),
                    detail: None,
                })
            }
        }
    }
}
