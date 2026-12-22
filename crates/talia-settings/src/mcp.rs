//! The sensitive values of MCP servers (`mcpServerSecrets.ts`): variables,
//! headers and OAuth client secrets. They live in the secret store, never in
//! `settings.json` or on the wire, as `{value: "", valueRedacted: true}`, and
//! sending that back keeps the secret. A server is one of the machine's or of a
//! project's.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::slots::encode;
use crate::value::{bool_at, object_mut, set, str_at};

/// Where one value is.
#[derive(Clone)]
struct Site {
    project: Option<String>,
    server: String,
    /// `env`, `header` or `oauth`.
    kind: &'static str,
    variable: String,
}

impl Site {
    fn secret_name(&self) -> String {
        let owner = self
            .project
            .as_ref()
            .map_or_else(|| "env".to_owned(), |id| format!("project-{}", encode(id)));
        format!(
            "mcp-{owner}-{}-{}-{}",
            encode(&self.server),
            self.kind,
            encode(&self.variable)
        )
    }
}

fn walk_servers(
    servers: &mut Value,
    project: Option<&str>,
    visit: &mut dyn FnMut(&Site, &mut Value),
) {
    for (server, entry) in servers.as_object_mut().into_iter().flatten() {
        let Some(transport) = entry.get_mut("transport") else {
            continue;
        };
        let site = |kind, variable: &str| Site {
            project: project.map(str::to_owned),
            server: server.clone(),
            kind,
            variable: variable.to_owned(),
        };
        let stdio = str_at(transport, "type") == Some("stdio");
        let (list, kind) = if stdio {
            ("env", "env")
        } else {
            ("headers", "header")
        };
        for variable in transport
            .get_mut(list)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let name = str_at(variable, "name").unwrap_or_default();
            visit(&site(kind, name), variable);
        }
        // An OAuth client secret is handled as a header is.
        if !stdio
            && let Some(secret) = transport
                .get_mut("oauth")
                .and_then(|oauth| oauth.get_mut("clientSecret"))
        {
            visit(&site("oauth", "clientSecret"), secret);
        }
    }
}

/// Every value of every server, the machine's first.
fn walk(settings: &mut Value, visit: &mut dyn FnMut(&Site, &mut Value)) {
    if let Some(servers) = settings.get_mut("mcpServers") {
        walk_servers(servers, None, visit);
    }
    for (id, overrides) in object_mut(settings, "projectSettingsOverrides")
        .into_iter()
        .flatten()
    {
        if let Some(servers) = overrides.get_mut("mcpServers") {
            walk_servers(servers, Some(id), visit);
        }
    }
}

fn sensitive(variable: &Value) -> bool {
    bool_at(variable, "sensitive") == Some(true)
}

fn redacted(variable: &Value) -> bool {
    bool_at(variable, "valueRedacted") == Some(true)
}

fn value_of(variable: &Value) -> &str {
    str_at(variable, "value").unwrap_or_default()
}

/// Whether the value is in the store and not beside its field.
fn elsewhere(variable: &Value) -> bool {
    sensitive(variable) && redacted(variable) && value_of(variable).is_empty()
}

/// The secrets whose values the settings need filled in.
pub(crate) fn names(settings: &Value) -> Vec<String> {
    let mut names = Vec::new();
    walk(&mut settings.clone(), &mut |site, variable| {
        if elsewhere(variable) {
            names.push(site.secret_name());
        }
    });
    names
}

/// Shows a redacted value with nothing stored as empty, as of a server renamed
/// by hand in the file, and returns each as `server variable`.
pub(crate) fn forget_missing(settings: &mut Value, stored: &HashSet<String>) -> Vec<String> {
    let mut missing = Vec::new();
    walk(settings, &mut |site, variable| {
        if elsewhere(variable) && !stored.contains(&site.secret_name()) {
            missing.push(format!("{} {}", site.server, site.variable));
            crate::value::remove(variable, "valueRedacted");
            set(variable, "value", json!(""));
        }
    });
    missing
}

/// Fills the stored values in, for the server's own use. A value typed into
/// the file wins.
pub(crate) fn materialize(settings: &mut Value, stored: &HashMap<String, String>) {
    walk(settings, &mut |site, variable| {
        if elsewhere(variable)
            && let Some(value) = stored.get(&site.secret_name())
        {
            set(variable, "value", json!(value));
        }
    });
}

/// What a save does to the secret files.
pub(crate) enum Change {
    Write {
        name: String,
        value: String,
    },
    /// A server or variable was renamed; its value goes along.
    Copy {
        name: String,
        from: String,
    },
    Remove {
        name: String,
    },
}

/// Takes the values out of `next` and says what that does to the secrets, given
/// the settings as they are stored now. A redacted variable keeps its secret,
/// which follows a rename that `storedAs` names; a typed value replaces it; an
/// empty or no longer sensitive one removes it.
pub(crate) fn plan(current: &Value, next: &mut Value) -> Vec<Change> {
    let mut stored = Vec::new();
    let mut before = HashMap::new();
    walk(&mut current.clone(), &mut |site, variable| {
        if sensitive(variable) {
            let name = site.secret_name();
            if before.insert(name.clone(), variable.clone()).is_none() {
                stored.push(name);
            }
        }
    });
    let mut changes = Vec::new();
    let mut kept = HashSet::new();
    walk(next, &mut |site, variable| {
        let claimed = redacted(variable);
        let stored_as = variable.get("storedAs").cloned();
        crate::value::remove(variable, "valueRedacted");
        crate::value::remove(variable, "storedAs");
        if !sensitive(variable) {
            return;
        }
        let name = site.secret_name();
        let typed = value_of(variable).to_owned();
        if !typed.is_empty() {
            changes.push(Change::Write {
                name: name.clone(),
                value: typed,
            });
        } else {
            if !claimed {
                return;
            }
            let from = stored_as.as_ref().map_or_else(
                || name.clone(),
                |old| {
                    Site {
                        server: str_at(old, "server").unwrap_or_default().to_owned(),
                        // A client secret's old name says only the server.
                        variable: str_at(old, "variable").unwrap_or(&site.variable).to_owned(),
                        ..site.clone()
                    }
                    .secret_name()
                },
            );
            let Some(previous) = before.get(&from) else {
                return;
            };
            if !redacted(previous) && !value_of(previous).is_empty() {
                changes.push(Change::Write {
                    name: name.clone(),
                    value: value_of(previous).to_owned(),
                });
            } else if from != name {
                changes.push(Change::Copy {
                    name: name.clone(),
                    from,
                });
            }
        }
        kept.insert(name);
        set(variable, "value", json!(""));
        set(variable, "valueRedacted", Value::Bool(true));
    });
    let gone = stored.into_iter().filter(|name| !kept.contains(name));
    changes.extend(gone.map(|name| Change::Remove { name }));
    changes
}
