//! What is left for a person after an import into a talia in use, in the order
//! to do it in. An agent goes through them with that person.

use std::fmt;

use serde::Serialize;

use crate::report::{Report, plain};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// Names the kind of step: `accounts`, `machines`.
    pub id: &'static str,
    pub what: &'static str,
    /// What it is about, one by one.
    pub names: Vec<String>,
    pub how: &'static str,
    /// Only for somebody who goes on with talia alone: with both apps in use it
    /// would be done twice.
    pub only_when_moving: bool,
}

/// Whether the setting at `path` is of one that is another here, which stays.
/// One that is nothing but a key has no entry that comes, and is told.
fn is_kept(path: &str, kept: &[String]) -> bool {
    kept.iter().any(|kept| {
        path.strip_prefix(kept.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// What an import brought, for the steps after it.
pub(crate) struct Brought<'a> {
    /// The settings that are others here and stay.
    pub kept: &'a [String],
    /// The places where talia has a key, also one that came: nobody has to enter
    /// those.
    pub saved: &'a [String],
    /// The scheduled tasks that came and the new projects, by title.
    pub tasks: &'a [String],
    pub projects: &'a [String],
    /// Whether projects here are pulled that say nothing else, which the new
    /// ones now do.
    pub pulls_here: bool,
}

/// The steps after an import of what `report` is about.
pub(crate) fn steps(report: &Report, brought: &Brought<'_>) -> Vec<Step> {
    let access = &report.access;
    let mut steps = Vec::new();
    let mut add = |id, what, names: Vec<String>, how| {
        steps.push(Step {
            id,
            what,
            names,
            how,
            only_when_moving: false,
        });
    };
    let accounts: Vec<String> = { report.codex_accounts.iter() }
        .chain(&report.antigravity.sign_in)
        .chain(&access.cursor_accounts)
        .cloned()
        .collect();
    if !accounts.is_empty() {
        add(
            "accounts",
            "Sign in to these agent accounts again. Accounts that an agent's own program keeps on \
             this computer (such as claude, codex and gh) work here already.",
            accounts,
            "Settings > Providers, the account, Sign in.",
        );
    }
    let secrets: Vec<String> = { report.keys_to_enter() }
        .filter(|path| !is_kept(path, brought.kept))
        .filter(|path| !brought.saved.contains(path))
        .cloned()
        .collect();
    if !secrets.is_empty() {
        add(
            "keys",
            "Enter these keys again, those that talia does not have yet. The entries came; these \
             keys were not copied.",
            secrets,
            "Each name is a place in the settings: providerInstances is Settings > Providers, \
             mcpServers is Settings > Tools, sourceControlHosts is Settings > Source control. The \
             person types a key there, never into a chat.",
        );
    }
    if !access.mcp_servers.is_empty() {
        add(
            "mcpServers",
            "Sign in to these MCP servers again.",
            access.mcp_servers.clone(),
            "Settings > Tools, the server, Sign in.",
        );
    }
    let trackers: Vec<String> = { report.sign_ins.iter() }
        .map(ToString::to_string)
        .collect();
    if !trackers.is_empty() {
        add(
            "issueTrackers",
            "Sign in to these issue trackers again. Which project reads what is kept.",
            trackers,
            "Settings > Source control > Issue trackers.",
        );
    }
    let machines: Vec<String> = { access.machines.iter() }
        .map(|machine| match machine.addresses.is_empty() {
            true => machine.name.clone(),
            false => format!("{} ({})", machine.name, machine.addresses.join(", ")),
        })
        .collect();
    if !machines.is_empty() {
        add(
            "machines",
            "Link these machines again. A link holds a key of the app that made it.",
            machines,
            "On that machine, make a pairing code (`talia pair`, or in the other app Settings > \
             Connections). Then here: Settings > Linked machines (Connections in the browser), or \
             `talia environment link <address> --pairing-code <code>`. Machines that you reach over \
             SSH: Settings > Environments > Your machines over SSH, in the app.",
        );
    }
    if !access.devices.is_empty() {
        add(
            "devices",
            "Pair these browsers and devices again where talia should be used from them.",
            access.devices.clone(),
            "`talia pair` prints a link and a QR code for each. A device that is not this computer \
             reaches talia over your network once `talia up` allows it, or over Talia Connect from \
             anywhere (Settings > Environments > Talia Connect, or `talia connect`).",
        );
    }
    if access.is_connected {
        add(
            "connect",
            "T3 Connect is a service of the other app and does not reach talia. Talia Connect does \
             the same for talia, with an account of its own.",
            Vec::new(),
            "Settings > Environments > Talia Connect, or `talia connect` in a terminal. Without an \
             account Tailscale does it: `talia up`.",
        );
    }
    let of_these = |names: &[String]| -> Vec<String> {
        { names.iter() }
            .filter(|name| brought.tasks.contains(name))
            .cloned()
            .collect()
    };
    let webhooks = of_these(&report.switched_off.webhooks);
    if !webhooks.is_empty() {
        add(
            "webhooks",
            "These scheduled tasks are started by an address, which is another one here.",
            webhooks,
            "Settings > Scheduled tasks: edit the task, enter its secret if it had one, and save. \
             Whoever calls it needs the new address.",
        );
    }
    add(
        "drafts",
        "Text that was typed and not sent is kept by each browser and app itself. It cannot be \
         brought.",
        Vec::new(),
        "Send it there, or copy it over.",
    );
    let schedules = of_these(&report.switched_off.tasks);
    if !schedules.is_empty() {
        steps.push(Step {
            id: "schedules",
            what: "These scheduled tasks came switched off, as the other app goes on with them.",
            names: schedules,
            how: "Switch each off there and on here: Settings > Scheduled tasks.",
            only_when_moving: true,
        });
    }
    let off = &report.switched_off;
    let every = (off.pulls_by_default && !brought.pulls_here)
        .then(|| "every project by default".to_owned());
    let pulling = { brought.projects.iter() }
        .filter(|name| brought.pulls_here || off.pulling.contains(name))
        .cloned();
    let pulling: Vec<String> = every.into_iter().chain(pulling).collect();
    if !pulling.is_empty() {
        steps.push(Step {
            id: "pulling",
            what: "\"Automatically pull\" of these projects is off here, as the other app works in \
                   the same folders.",
            names: pulling,
            how: "Switch it off there and on here: Settings > Source control.",
            only_when_moving: true,
        });
    }
    steps
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.what)?;
        for name in &self.names {
            writeln!(f, "  {}", plain(name))?;
        }
        writeln!(f, "  How: {}", self.how)
    }
}
