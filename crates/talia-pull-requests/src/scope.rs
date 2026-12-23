//! What a refresh covers (`invalidateRefAndEmit`, `refreshProjectState`), so
//! that a client reads again only what it names.

use serde_json::{Map, Value, json};

use crate::list::{Listing, Repository, lock};

/// The repository entries of a scope, each once however it is spelt.
#[derive(Default)]
struct Named(Vec<(String, String)>);

impl Named {
    fn add(&mut self, host: &str, name: &str) {
        let host = host.to_lowercase();
        let held = self
            .0
            .iter()
            .any(|(held, other)| *held == host && other.eq_ignore_ascii_case(name));
        if !held {
            self.0.push((host, name.to_owned()));
        }
    }

    fn entries(self) -> Vec<Value> {
        self.0
            .into_iter()
            .map(|(host, repository)| json!({ "host": host, "repository": repository }))
            .collect()
    }
}

fn add(projects: &mut Vec<String>, project: &str) {
    if !projects.iter().any(|held| held == project) {
        projects.push(project.to_owned());
    }
}

fn same(one: &Repository, host: &str, name: &str) -> bool {
    one.host.eq_ignore_ascii_case(host) && one.name.eq_ignore_ascii_case(name)
}

impl Listing {
    /// The scope of a refresh of the pull request `input` names.
    pub async fn scope_of_reference(&self, input: &Value) -> Value {
        let project = input["projectId"].as_str().unwrap_or_default();
        let number = &input["number"];
        let Ok(repository) = self.addressed(input).await else {
            let mut reference = Map::new();
            for field in ["projectId", "host", "repository", "number"] {
                if let Some(value) = input.get(field) {
                    reference.insert(field.to_owned(), value.clone());
                }
            }
            return json!({ "projectId": input["projectId"], "reference": reference });
        };
        let checkouts = self.checkouts().await;
        let own = checkouts.iter().find(|one| one.project_id == project);
        let mut projects = vec![repository.project_id.clone()];
        for one in &checkouts {
            let sibling = own.is_some_and(|own| same(one, &own.host, &own.name));
            if sibling || same(one, &repository.host, &repository.name) {
                add(&mut projects, &one.project_id);
            }
        }
        let mut named = Named::default();
        named.add(&repository.host, &repository.name);
        if let (Some(host), Some(name)) = (input["host"].as_str(), input["repository"].as_str()) {
            named.add(host, talia_prims::js::trim(name));
        }
        json!({
            "projectId": repository.project_id,
            "projectIds": projects,
            "repositories": named.entries(),
            "reference": {
                "projectId": repository.project_id,
                "host": repository.host,
                "repository": repository.name,
                "number": number,
            },
        })
    }

    /// A turn can have edited any pull request with the host's tool: the next
    /// read of each asks again, while listings wait for their own time, to
    /// spare the quota. Gives the scope of the refresh and the projects whose
    /// repositories it names.
    pub async fn turn_ended(&self, project: &str) -> (Value, Vec<String>) {
        self.forget_reads();
        let checkouts = self.checkouts().await;
        let mut projects = vec![project.to_owned()];
        let mut named = Named::default();
        for own in checkouts.iter().filter(|one| one.project_id == project) {
            named.add(&own.host, &own.name);
            for one in &checkouts {
                if same(one, &own.host, &own.name) {
                    add(&mut projects, &one.project_id);
                }
            }
        }
        // Nothing seen of these repositories is shown again, except of what
        // has merged.
        lock(&self.seen).retain(|_, (about, detail)| {
            let touched = checkouts.iter().any(|one| {
                projects.contains(&one.project_id) && same(one, &about.host, &about.repository)
            });
            !touched || detail["state"] == "merged"
        });
        let mut scope = Map::new();
        scope.insert("projectId".to_owned(), json!(project));
        scope.insert("projectIds".to_owned(), json!(projects));
        let repositories = named.entries();
        if !repositories.is_empty() {
            scope.insert("repositories".to_owned(), Value::Array(repositories));
        }
        (Value::Object(scope), projects)
    }

    /// Forgets every answer about one pull request; listings stay.
    pub(crate) fn forget_reads(&self) {
        lock(&self.marks).forgot_all();
        self.readings.forget(|_| true);
        lock(&self.cache).retain(|key, _| key.starts_with("list "));
    }
}
