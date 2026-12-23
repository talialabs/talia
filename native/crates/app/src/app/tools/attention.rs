//! "Needs attention" and the projects' own servers: the first two sections of Settings, Tools.

use std::collections::BTreeMap;

use serde_json::Value;
use talia_native_client::tools::{self, Failure, Held, Listed};

use super::{Main, Signer};

/// A project's own servers as last heard.
#[derive(Default)]
pub struct Own {
    /// The settings' entries they were asked for: other ones are asked about again.
    asked_for: Value,
    /// The number of the request that is under way.
    checking: Option<u64>,
    /// None until the server has answered.
    pub servers: Option<Vec<Listed>>,
    pub lost: Option<String>,
}

impl Own {
    #[must_use]
    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }
}

/// The projects that have servers of their own, each with them.
pub(super) fn own_servers(settings: &Value) -> BTreeMap<String, Value> {
    let projects = settings["projectSettingsOverrides"].as_object();
    let projects = projects.into_iter().flatten();
    projects
        .filter(|(id, _)| !tools::project_configs(settings, id).is_empty())
        .map(|(id, project)| (id.clone(), project["mcpServers"].clone()))
        .collect()
}

impl Main {
    /// Asks for the lists of the projects whose servers changed, and forgets those of the others.
    pub(super) fn sync_project_servers(&mut self, now: BTreeMap<String, Value>) {
        self.tools.projects.retain(|id, _| now.contains_key(id));
        for (id, entries) in now {
            let own = self.tools.projects.entry(id.clone()).or_default();
            if own.asked_for != entries {
                own.asked_for = entries;
                self.check_project_servers(&id);
            }
        }
    }

    /// Asks for one project's list; also "Check again" and "Try again".
    pub fn check_project_servers(&mut self, project: &str) {
        let number = self.tools.number();
        let Some(own) = self.tools.projects.get_mut(project) else {
            return;
        };
        own.checking = Some(number);
        own.lost = None;
        let id = project.to_owned();
        self.call(tools::project_servers(project), move |main, answer| {
            let own = main.tools.projects.get(&id);
            if own.is_none_or(|own| own.checking != Some(number)) {
                return;
            }
            match answer {
                Ok(answer) => main.set_project_servers(&id, &answer),
                Err(refusal) => {
                    if let Some(own) = main.tools.projects.get_mut(&id) {
                        own.checking = None;
                        own.lost = Some(refusal.text);
                    }
                }
            }
        });
    }

    /// An answer about a project's own servers. Scenes give their own.
    pub fn set_project_servers(&mut self, project: &str, answer: &Value) {
        if let Some(own) = self.tools.projects.get_mut(project) {
            own.checking = None;
            // An older server ignores the project and lists the environment's servers.
            own.servers = Some(if answer["projectId"] == project {
                tools::listed(answer)
            } else {
                Vec::new()
            });
        }
    }

    /// The environment's list and the projects' again.
    pub(super) fn check_every_list(&mut self) {
        self.check_servers();
        let projects: Vec<String> = self.tools.projects.keys().cloned().collect();
        for project in projects {
            self.check_project_servers(&project);
        }
    }

    #[must_use]
    pub fn project_servers(&self, project: &str) -> Option<&Own> {
        self.tools.projects.get(project)
    }

    /// The servers agents could not start.
    #[must_use]
    pub fn mcp_failures(&self) -> Vec<Failure> {
        tools::failures(self.server_config().value())
    }

    /// How many servers need attention, each counted once.
    #[must_use]
    pub fn mcp_failing(&self) -> usize {
        let mut seen: Vec<(tools::DefinedBy, Option<String>, String)> = Vec::new();
        for failure in self.mcp_failures() {
            let one = (failure.defined_by, failure.project, failure.name);
            if !seen.contains(&one) {
                seen.push(one);
            }
        }
        seen.len()
    }

    fn ask_remove_held(&mut self, name: &str, held: Held) {
        let folder = match &held {
            Held::Project { project, .. } => {
                let mut projects = self.view.shell.projects.iter();
                let found = projects.find(|one| one.id == *project);
                Some(found.map_or_else(|| project.clone(), |one| one.workspace_root.clone()))
            }
            Held::Environment { .. } | Held::Agent => None,
        };
        self.ask_mcp_removal(name, held, folder);
    }

    /// "Remove" of a server that failed: asks first.
    pub fn ask_remove_failed(&mut self, failure: &Failure) {
        if self.mcp_managed(&failure.setting()).is_some() {
            return;
        }
        if let Some(held) = tools::held(self.server_config().settings(), failure) {
            self.ask_remove_held(&failure.name, held);
        }
    }

    /// The bin of a row of a project's own list: asks first.
    pub fn ask_remove_project_server(&mut self, project: &str, name: &str) {
        if self.mcp_managed(&format!("mcpServers.{name}")).is_some() {
            return;
        }
        let configs = tools::project_configs(self.server_config().settings(), project);
        let Some(config) = configs.get(name) else {
            return;
        };
        let held = Held::Project {
            project: project.to_owned(),
            http: tools::address(config).is_some(),
        };
        self.ask_remove_held(name, held);
    }

    /// "Sign in" of a row of a project's own list.
    pub fn begin_project_sign_in(&mut self, project: &str, server: &str) {
        self.begin_sign_in_by(server, Signer::Gateway(Some(project.to_owned())));
    }
}
