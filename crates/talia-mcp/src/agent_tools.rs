//! The user's own MCP servers and skill switches for a thread
//! (`resolveAgentTools.ts`, `mcpEnvironmentReferences.ts`, and the parts of
//! `shared/agentTools.ts` and `shared/projectSettings.ts` they use).

use std::cell::RefCell;
use std::collections::BTreeSet;

use indexmap::{IndexMap, IndexSet};
use talia_agent_names::{DIRECT_SERVER, SERVER, STORED_DIRECT_SERVER, STORED_SERVER};
use talia_contracts::{
    McpServerTransport, McpStartupFailure, McpStartupFailureDefinedBy, ThreadToolOverrides,
};
use talia_model::ServerSettings;
use talia_prims::collate::locale_compare;
use talia_provider::{McpServer, McpTools};

/// `mergeProjectDisabledSkills`: names match ignoring case, the first spelling
/// stays.
fn switch_skills<'a>(
    disabled: Vec<String>,
    switches: impl Iterator<Item = (&'a str, bool)>,
) -> Vec<String> {
    let mut by_key: IndexMap<String, String> = disabled
        .into_iter()
        .map(|name| (name.to_lowercase(), name))
        .collect();
    for (name, off) in switches {
        if off {
            by_key
                .entry(name.to_lowercase())
                .or_insert_with(|| name.to_owned());
        } else {
            by_key.shift_remove(&name.to_lowercase());
        }
    }
    let mut names: Vec<String> = by_key.into_values().collect();
    names.sort_unstable();
    names
}

/// Whether the server itself gives agents a server of this name
/// (`isT3McpServer`).
fn is_own_server(settings: &ServerSettings, name: &str) -> bool {
    settings.mcp_servers.contains_key(name)
        || settings.project_settings_overrides.values().any(|project| {
            let servers = project.mcp_servers.as_ref();
            servers
                .and_then(|servers| servers.get(name))
                .is_some_and(|server| server.transport.is_some())
        })
}

/// The servers the project's settings add; its other entries only switch.
pub fn project_servers(settings: &ServerSettings, project_id: &str) -> BTreeSet<String> {
    let project = settings.project_settings_overrides.get(project_id);
    let servers = project.and_then(|project| project.mcp_servers.as_ref());
    let own = servers.into_iter().flatten();
    own.filter(|(_, server)| server.transport.is_some())
        .map(|(name, _)| name.to_string())
        .collect()
}

/// Whether a change of the settings makes a report of a server that did not
/// start out of date: a server that is removed or off will not start again to
/// say that it works.
pub fn settles(before: &ServerSettings, now: &ServerSettings, failure: &McpStartupFailure) -> bool {
    let name = failure.name.as_str();
    if failure.defined_by == McpStartupFailureDefinedBy::Agent {
        // `isAgentMcpServerOff`.
        let mut off = now.disabled_agent_mcp_servers.iter();
        return off.any(|off| off == name) && !is_own_server(now, name);
    }
    let Some(project) = &failure.project_id else {
        return before.mcp_servers.get(name) != now.mcp_servers.get(name);
    };
    let of = |settings: &ServerSettings| {
        let project = settings.project_settings_overrides.get(project.as_str())?;
        project.mcp_servers.as_ref()?.get(name).cloned()
    };
    of(before) != of(now)
}

fn unique(names: impl Iterator<Item = String>) -> Vec<String> {
    names.collect::<BTreeSet<_>>().into_iter().collect()
}

/// The servers of a project, switched off ones included: the machine's, with
/// the project's own added or in their place and its switches applied. Each
/// with whether it is on.
pub(crate) fn servers_of<'a>(
    settings: &'a ServerSettings,
    project_id: Option<&str>,
) -> IndexMap<&'a str, (bool, &'a McpServerTransport)> {
    let mut servers: IndexMap<&str, (bool, &McpServerTransport)> = settings
        .mcp_servers
        .iter()
        .map(|(name, server)| (name.as_str(), (server.enabled, &server.transport)))
        .collect();
    let project = project_id.and_then(|id| settings.project_settings_overrides.get(id));
    for (name, entry) in project
        .and_then(|project| project.mcp_servers.as_ref())
        .into_iter()
        .flatten()
    {
        if let Some(transport) = &entry.transport {
            servers.insert(name.as_str(), (entry.enabled, transport));
        } else if let Some((enabled, _)) = servers.get_mut(name.as_str()) {
            *enabled = entry.enabled;
        }
    }
    servers
}

/// `mcpServerTransportSummary`, of a saved server: a variable's value can be a
/// secret.
pub(crate) fn summary(transport: &McpServerTransport) -> String {
    match transport {
        McpServerTransport::McpStdioTransport(stdio) => {
            let words = std::iter::once(stdio.command.to_string())
                .chain(stdio.args.iter().map(ToString::to_string));
            words.collect::<Vec<_>>().join(" ")
        }
        McpServerTransport::McpHttpTransport(http) => http.url.to_string(),
    }
}

/// `resolveAgentTools`: the machine's servers and skills, then the project's
/// entries, then the thread's switches.
pub fn resolve(
    settings: &ServerSettings,
    project_id: Option<&str>,
    thread: Option<&ThreadToolOverrides>,
) -> McpTools {
    let project = project_id.and_then(|id| settings.project_settings_overrides.get(id));
    let mut servers = servers_of(settings, project_id);
    for (name, on) in thread
        .and_then(|thread| thread.mcp_servers.as_ref())
        .into_iter()
        .flatten()
    {
        if let Some((enabled, _)) = servers.get_mut(name.as_str()) {
            *enabled = *on;
        }
    }
    let mut servers: Vec<McpServer> = servers
        .into_iter()
        .filter(|(_, (enabled, _))| *enabled)
        .map(|(name, (_, transport))| McpServer {
            name: name.to_owned(),
            transport: transport.clone(),
        })
        .collect();
    servers.sort_by(|left, right| locale_compare(&left.name, &right.name));

    let disabled = &settings.disabled_skills.0;
    let mut skills: Vec<String> = disabled
        .iter()
        .map(|name| name.as_str().to_owned())
        .collect();
    if let Some(switches) = project.and_then(|project| project.disabled_skills.as_ref()) {
        let switches = switches.iter().map(|(name, off)| (name.as_str(), *off));
        skills = switch_skills(skills, switches);
    }
    if let Some(switches) = thread.and_then(|thread| thread.skills.as_ref()) {
        let switches = switches.iter().map(|(name, on)| (name.as_str(), !*on));
        skills = switch_skills(skills, switches);
    }

    let agents_own = settings.disabled_agent_mcp_servers.iter();
    McpTools {
        servers,
        disabled_skills: unique(skills.into_iter()),
        disabled_agent_servers: unique(
            agents_own
                .filter(|name| !is_own_server(settings, name))
                .cloned(),
        ),
    }
}

/// `${NAME}`, `${env:NAME}` and `${NAME:-default}` in `text` replaced. `None`
/// names a variable that is not set and has no default.
fn expand(
    text: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    missing: &mut IndexSet<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let inside = &rest[start + 2..];
        let Some((reference, length)) = reference(inside) else {
            out.push_str("${");
            rest = inside;
            continue;
        };
        let value = lookup(reference.name);
        match (reference.fallback, value) {
            // As in a shell, a default also stands in for an empty variable.
            (Some(fallback), value) => {
                let value = value.filter(|value| !value.is_empty());
                out.push_str(value.as_deref().unwrap_or(fallback));
            }
            (None, Some(value)) => out.push_str(&value),
            (None, None) => {
                missing.insert(reference.name.to_owned());
            }
        }
        rest = &inside[length..];
    }
    out.push_str(rest);
    out
}

struct Reference<'a> {
    name: &'a str,
    fallback: Option<&'a str>,
}

/// What follows `${`, with its length up to and including the `}`.
fn reference(inside: &str) -> Option<(Reference<'_>, usize)> {
    let named = inside.strip_prefix("env:").unwrap_or(inside);
    let skipped = inside.len() - named.len();
    let length = named
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(named.len());
    let name = &named[..length];
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let after = &named[length..];
    if after.starts_with('}') {
        let reference = Reference {
            name,
            fallback: None,
        };
        return Some((reference, skipped + length + 1));
    }
    let fallback = after.strip_prefix(":-")?;
    let end = fallback.find('}')?;
    let reference = Reference {
        name,
        fallback: Some(&fallback[..end]),
    };
    Some((reference, skipped + length + 2 + end + 1))
}

/// The variables the servers name, each once, in the order they come
/// (`environmentReferenceNames`).
pub fn reference_names(tools: &McpTools) -> Vec<String> {
    let names = RefCell::new(IndexSet::new());
    // Every name that is looked up, also one with a default: it may be set in
    // the login shell only.
    let note = |name: &str| {
        names.borrow_mut().insert(name.to_owned());
        None
    };
    for server in &tools.servers {
        // The values are filled into a copy that is thrown away.
        let mut transport = server.transport.clone();
        for_each_value(&mut transport, &mut |text| {
            expand(text, &note, &mut IndexSet::new());
        });
    }
    names.into_inner().into_iter().collect()
}

/// Every text of a server that may name a variable.
fn for_each_value(transport: &mut McpServerTransport, change: &mut dyn FnMut(&mut String)) {
    match transport {
        McpServerTransport::McpStdioTransport(stdio) => {
            refill(&mut stdio.command, change);
            stdio.args.iter_mut().for_each(&mut *change);
            for variable in &mut stdio.env {
                change(&mut variable.value);
            }
        }
        McpServerTransport::McpHttpTransport(http) => {
            refill(&mut http.url, change);
            for variable in &mut http.headers {
                change(&mut variable.value);
            }
            if let Some(oauth) = &mut http.oauth {
                refill(&mut oauth.client_id, change);
                if let Some(secret) = &mut oauth.client_secret {
                    change(&mut secret.value);
                }
            }
        }
    }
}

/// Gives a server of the person's another name if agents know this server by
/// it: one saved as `talia` before agents called this server so would take its
/// place, and with it its trust. `talia_<rest>` is as bad, for agents that name
/// a call `mcp_talia_<tool>`. The settings keep the name.
pub fn rename_reserved(tools: &mut McpTools) {
    let is_reserved = |name: &str| {
        let ours = [SERVER, DIRECT_SERVER, STORED_SERVER, STORED_DIRECT_SERVER];
        ours.iter().any(|own| {
            let rest = name.strip_prefix(own);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
        })
    };
    let mut taken: BTreeSet<String> = { tools.servers.iter() }
        .map(|server| server.name.clone())
        .collect();
    for server in &mut tools.servers {
        if !is_reserved(&server.name) {
            continue;
        }
        let base = server.name.replace('_', "-");
        let free = (2..).map(|number| format!("{base}-{number}"));
        let mut free = free.filter(|name| !taken.contains(name));
        if let Some(name) = free.next() {
            taken.insert(name.clone());
            server.name = name;
        }
    }
}

/// `expandEnvironmentReferences`: a server that names a variable that is not
/// set is left out, because it would start without its credential. Returns
/// what was missing, as `<server> <variable>`.
pub fn expand_references(
    tools: &mut McpTools,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut left_out = Vec::new();
    tools.servers.retain_mut(|server| {
        let mut missing = IndexSet::new();
        for_each_value(&mut server.transport, &mut |text| {
            *text = expand(text, lookup, &mut missing);
        });
        left_out.extend(missing.iter().map(|name| format!("{} {name}", server.name)));
        missing.is_empty()
    });
    left_out
}

/// Fills a text that may not become empty. Upstream has no such check here; a
/// command that expands to nothing cannot start either way, so it stays.
fn refill<T>(text: &mut T, fill: &mut dyn FnMut(&mut String))
where
    T: AsRef<str> + TryFrom<String>,
{
    let mut filled = text.as_ref().to_owned();
    fill(&mut filled);
    if let Ok(filled) = T::try_from(filled) {
        *text = filled;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_server_of_the_persons_never_has_this_servers_name() {
        let transport = json!({ "type": "stdio", "command": "x", "args": [], "env": [] });
        let names = [
            "docs",
            "t3-code",
            "talia",
            "talia-2",
            "talia-notes",
            "talia_thread",
        ];
        let mut tools = McpTools {
            servers: { names.iter() }
                .map(|name| McpServer {
                    name: (*name).to_owned(),
                    transport: serde_json::from_value(transport.clone()).unwrap(),
                })
                .collect(),
            ..McpTools::default()
        };
        rename_reserved(&mut tools);
        let given: Vec<_> = tools.servers.iter().map(|it| it.name.as_str()).collect();
        let wanted = [
            "docs",
            "t3-code-2",
            "talia-3",
            "talia-2",
            "talia-notes",
            "talia-thread-2",
        ];
        assert_eq!(given, wanted);
    }

    /// What upstream's `environmentReferenceNames` answers for the same texts.
    #[test]
    fn a_name_with_a_default_is_asked_for_too() {
        let transport = json!({
            "type": "stdio",
            "command": "${A}",
            "args": ["${B:-x}", "${env:C:-}", "${A}", "$D", "${1E:-x}", "${env}"],
            "env": [],
        });
        let server = McpServer {
            name: "one".to_owned(),
            transport: serde_json::from_value(transport).unwrap(),
        };
        let tools = McpTools {
            servers: vec![server],
            ..McpTools::default()
        };
        assert_eq!(reference_names(&tools), ["A", "B", "C", "env"]);
    }
}
