//! What agents are given: the server's MCP servers, the ones the agents configure themselves, and
//! the sign-ins the server holds (the web app's `ToolsSettingsPanel`, `McpServerDialog`,
//! `mcpServerForm.logic.ts` and `toolsSettings.ts`).
//!
//! A sensitive value is never read back from the server: it comes empty and marked, and an empty
//! marked value sent back keeps it. What the user types goes into [`config`] and nowhere else, so
//! nothing here that holds a value is `Debug`.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::client::Call;
use crate::settings::UPDATE;

const SERVERS: &str = "mcpGateway.servers";
const AGENT_SERVERS: &str = "tools.agentMcpServers";
const SIGN_IN_START: &str = "mcpGateway.signIn.start";
const SIGN_IN_COMPLETE: &str = "mcpGateway.signIn.complete";
const SIGN_OUT: &str = "mcpGateway.signOut";

/// The names that are the server's own, for agents now and before.
const RESERVED: [&str; 4] = ["talia", "talia-direct", "t3-code", "t3-code-direct"];
const NAME_MAX: usize = 48;

/// The environment's servers with their state. It asks each server, so it can take a while.
#[must_use]
pub fn servers() -> Call {
    Call::read(SERVERS, json!({}))
}

/// The servers the agents' own config files name.
#[must_use]
pub fn agent_servers() -> Call {
    Call::read(AGENT_SERVERS, json!({}))
}

fn update(patch: Value) -> Call {
    // Holds secrets when a server is saved, so none of these is written out.
    Call::change(UPDATE, json!({ "patch": patch })).private()
}

/// Adds the server, or replaces the one of this name.
#[must_use]
pub fn save(name: &str, config: &Value) -> Call {
    update(json!({ "mcpServers": { name: config } }))
}

#[must_use]
pub fn remove(name: &str) -> Call {
    update(json!({ "mcpServers": { name: null } }))
}

/// Turns one of the server's own servers on or off; `config` is the one it has now.
#[must_use]
pub fn switch(name: &str, config: &Value, on: bool) -> Call {
    let mut config = config.clone();
    config["enabled"] = on.into();
    save(name, &config)
}

/// Turns a server an agent configures itself on or off for the agents here.
#[must_use]
pub fn switch_agent(name: &str, on: bool) -> Call {
    update(json!({ "setAgentMcpServerOff": { "name": name, "off": !on } }))
}

/// Whether `name` is a server an agent configures itself that can be turned off for the agents
/// here (`McpSignInAction.tsx`): Codex splits the keys of its overrides at every dot.
#[must_use]
pub fn can_turn_off(settings: &Value, name: &str) -> bool {
    settings.is_object() && !name.contains('.') && !is_ours(settings, name)
}

/// Whether the notice that `server` needs a sign-in can be asked not to come again. The setting
/// is missing on older servers.
#[must_use]
pub fn can_dismiss_sign_in(settings: &Value, server: &str) -> bool {
    let dismissed = settings["dismissedMcpSignIns"].as_array();
    dismissed.is_some_and(|all| all.iter().all(|one| one != server))
}

/// "Don't ask again": the server stays in use and its notice stays away until it is signed in.
#[must_use]
pub fn dismiss_sign_in(settings: &Value, server: &str) -> Call {
    let mut dismissed = list(&settings["dismissedMcpSignIns"]).to_vec();
    dismissed.push(server.into());
    update(json!({ "dismissedMcpSignIns": dismissed }))
}

/// The gateway, which signs HTTP servers in and passes agents' calls on.
#[must_use]
pub fn turn_gateway_on() -> Call {
    update(json!({ "mcpGatewayEnabled": true }))
}

/// A server of the environment, or of `project`'s own.
fn of(server: &str, project: Option<&str>) -> Value {
    let mut payload = json!({ "server": server });
    if let Some(project) = project {
        payload["projectId"] = project.into();
    }
    payload
}

#[must_use]
pub fn sign_in_start(server: &str, project: Option<&str>) -> Call {
    Call::change(SIGN_IN_START, of(server, project)).within(Duration::from_secs(120))
}

/// `callback` is the address the browser ended on: it holds the code, once.
#[must_use]
pub fn sign_in_complete(server: &str, project: Option<&str>, callback: &str) -> Call {
    let mut payload = of(server, project);
    payload["callbackUrl"] = callback.into();
    Call::change(SIGN_IN_COMPLETE, payload)
        .within(Duration::from_secs(120))
        .private()
}

#[must_use]
pub fn sign_out(server: &str, project: Option<&str>) -> Call {
    Call::change(SIGN_OUT, of(server, project))
}

/// Before a server is removed, from the environment or from `project`: its sign-in is kept if
/// another configuration uses it.
#[must_use]
pub fn sign_out_removing(server: &str, project: Option<&str>) -> Call {
    let payload = json!({ "server": server, "removingFrom": project });
    Call::change(SIGN_OUT, payload)
}

/// The authorization page to open; none when the server is already signed in.
#[must_use]
pub fn authorization_url(answer: &Value) -> Option<String> {
    answer["authorizationUrl"].as_str().map(str::to_owned)
}

/// Why the organisation's managed policy keeps the setting at `path` as it is, if it does: the
/// web app's `isManagedSettingPath` over the server's whole configuration.
#[must_use]
pub fn managed(config: &Value, path: &str) -> Option<String> {
    let under = |one: &str, of: &str| {
        one.strip_prefix(of)
            .is_some_and(|rest| rest.starts_with('.'))
    };
    locked_by(config, |locked| {
        locked == path || under(locked, path) || under(path, locked)
    })
}

/// The same for adding a server, which only a lock on all of them forbids.
#[must_use]
pub fn managed_adding(config: &Value) -> Option<String> {
    locked_by(config, |locked| locked == "mcpServers")
}

fn locked_by(config: &Value, locks: impl Fn(&str) -> bool) -> Option<String> {
    let policy = &config["managedPolicy"];
    let locked = policy["lockedSettings"].as_array()?;
    let organization = policy["organization"].as_str()?;
    let any = locked.iter().filter_map(Value::as_str).any(locks);
    any.then(|| format!("Managed by {organization}."))
}

/// The configured servers of the settings, by name.
#[must_use]
pub fn configs(settings: &Value) -> Map<String, Value> {
    settings["mcpServers"]
        .as_object()
        .cloned()
        .unwrap_or_default()
}

#[must_use]
pub fn gateway_on(settings: &Value) -> bool {
    settings["mcpGatewayEnabled"] == json!(true)
}

#[must_use]
pub fn switched_on(config: &Value) -> bool {
    config["enabled"] != json!(false)
}

/// The web address of the server, for one that is reached over HTTP.
#[must_use]
pub fn address(config: &Value) -> Option<&str> {
    let transport = &config["transport"];
    (transport["type"] == "http")
        .then(|| transport["url"].as_str())
        .flatten()
}

/// What a row shows for a server: its command line or address, never a secret.
#[must_use]
pub fn summary(transport: &Value) -> String {
    if transport["type"] == "http" {
        return text(&transport["url"]);
    }
    let mut words = vec![text(&transport["command"])];
    words.extend(strings(&transport["args"]));
    words.join(" ")
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn strings(value: &Value) -> Vec<String> {
    list(value).iter().map(text).collect()
}

// ---- the list ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    SignedIn,
    SignedOut,
    NoSignIn,
    Unreachable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    LabsOff,
    TurnedOff,
    RunsLocally,
    InsecureAddress,
}

/// One server as the server sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub summary: String,
    pub sign_in: SignIn,
    pub unavailable: Option<Unavailable>,
    /// It did not answer because its certificate was not trusted.
    pub untrusted: bool,
}

impl Listed {
    /// Why it cannot be used, apart from the gateway being off, which is said once for all.
    fn own_reason(&self) -> Option<Unavailable> {
        self.unavailable
            .filter(|reason| *reason != Unavailable::LabsOff)
    }

    /// Whether signing in can be started now.
    #[must_use]
    pub fn offers_sign_in(&self) -> bool {
        self.sign_in == SignIn::SignedOut && self.unavailable.is_none()
    }

    #[must_use]
    pub fn group(&self) -> Group {
        match self.sign_in {
            SignIn::SignedIn => Group::SignedIn,
            SignIn::SignedOut if self.own_reason().is_none() => Group::NeedsSignIn,
            _ => Group::Other,
        }
    }

    fn rank(&self) -> u8 {
        if self.sign_in == SignIn::SignedIn {
            return u8::from(self.own_reason().is_some());
        }
        match self.unavailable {
            Some(Unavailable::TurnedOff) => 3,
            Some(Unavailable::InsecureAddress) => 2,
            Some(Unavailable::RunsLocally) => 1,
            _ => u8::from(self.sign_in != SignIn::Unreachable),
        }
    }
}

/// The answer of [`servers`].
#[must_use]
pub fn listed(answer: &Value) -> Vec<Listed> {
    list(&answer["servers"])
        .iter()
        .map(|server| Listed {
            name: text(&server["name"]),
            summary: text(&server["summary"]),
            sign_in: match server["signIn"].as_str() {
                Some("signed-in") => SignIn::SignedIn,
                Some("signed-out") => SignIn::SignedOut,
                Some("unreachable") => SignIn::Unreachable,
                _ => SignIn::NoSignIn,
            },
            unavailable: match server["unavailable"].as_str() {
                Some("labs-off") => Some(Unavailable::LabsOff),
                Some("turned-off") => Some(Unavailable::TurnedOff),
                Some("runs-locally") => Some(Unavailable::RunsLocally),
                Some("insecure-address") => Some(Unavailable::InsecureAddress),
                _ => None,
            },
            untrusted: server["unreachableReason"] == "untrusted-certificate",
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    SignedIn,
    NeedsSignIn,
    Other,
}

impl Group {
    #[must_use]
    pub fn heading(self) -> &'static str {
        match self {
            Self::SignedIn => "Signed in",
            Self::NeedsSignIn => "Needs sign-in",
            Self::Other => "Other servers",
        }
    }
}

/// The servers in the groups the list shows, and whether the groups have headings.
#[must_use]
pub fn grouped(servers: &[Listed]) -> (Vec<(Group, Vec<&Listed>)>, bool) {
    let mut groups = Vec::new();
    for group in [Group::SignedIn, Group::NeedsSignIn, Group::Other] {
        let mut of: Vec<&Listed> = servers.iter().filter(|one| one.group() == group).collect();
        if of.is_empty() {
            continue;
        }
        of.sort_by(|left, right| {
            (left.rank(), left.name.as_str()).cmp(&(right.rank(), right.name.as_str()))
        });
        groups.push((group, of));
    }
    let headings = groups.len() > 1 || groups.first().is_some_and(|(one, _)| *one != Group::Other);
    (groups, headings)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ready,
    Muted,
    Warning,
    Error,
}

/// A row's short status and the sentence behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub label: &'static str,
    pub detail: &'static str,
    pub tone: Tone,
}

const fn note_of(label: &'static str, tone: Tone, detail: &'static str) -> Option<Note> {
    Some(Note {
        label,
        detail,
        tone,
    })
}

/// What a row says when its group's heading does not say enough. `config` is the server's in the
/// settings.
#[must_use]
pub fn note(server: &Listed, config: Option<&Value>) -> Option<Note> {
    if server.sign_in == SignIn::SignedIn {
        return match server.unavailable {
            Some(Unavailable::TurnedOff) => note_of(
                "Turned off",
                Tone::Warning,
                "Turned off in settings. talia still holds its sign-in.",
            ),
            Some(Unavailable::RunsLocally) => note_of(
                "Local",
                Tone::Warning,
                "Runs on this machine. talia still holds its sign-in.",
            ),
            Some(Unavailable::InsecureAddress) => note_of(
                "Plain HTTP",
                Tone::Warning,
                "Plain HTTP to another machine; talia won't send it a sign-in. talia still holds \
                 its sign-in.",
            ),
            _ => None,
        };
    }
    if server.group() == Group::NeedsSignIn {
        return None;
    }
    match server.unavailable {
        Some(Unavailable::TurnedOff) => {
            note_of("Turned off", Tone::Muted, "Turned off in settings.")
        }
        Some(Unavailable::RunsLocally) => note_of(
            "Local",
            Tone::Ready,
            "Runs on this machine; agents start it themselves.",
        ),
        Some(Unavailable::InsecureAddress) => note_of(
            "Plain HTTP",
            Tone::Warning,
            "Plain HTTP to another machine; talia won't send it a sign-in.",
        ),
        _ if server.sign_in == SignIn::Unreachable && server.untrusted => note_of(
            "Untrusted certificate",
            Tone::Error,
            "talia couldn't verify the MCP server's TLS certificate when checking for sign-in. If \
             you use a private CA, set NODE_EXTRA_CA_CERTS to its PEM file and restart the talia \
             server.",
        ),
        _ if server.sign_in == SignIn::Unreachable => note_of(
            "Unreachable",
            Tone::Error,
            "Couldn't reach it to check for a sign-in.",
        ),
        _ if server.sign_in == SignIn::NoSignIn => {
            let headers = config.is_some_and(|config| {
                address(config).is_some() && !list(&config["transport"]["headers"]).is_empty()
            });
            if headers {
                note_of(
                    "Uses headers",
                    Tone::Ready,
                    "Uses the headers set here. Every agent gets it.",
                )
            } else {
                note_of(
                    "No sign-in",
                    Tone::Ready,
                    "Needs no sign-in. Every agent gets it.",
                )
            }
        }
        _ => None,
    }
}

/// What is said once for the list while the gateway is off.
#[must_use]
pub fn gateway_off(on: bool, servers: &[Listed]) -> Option<&'static str> {
    if on {
        return None;
    }
    let off = |sign_in| {
        servers
            .iter()
            .any(|one| one.unavailable == Some(Unavailable::LabsOff) && one.sign_in == sign_in)
    };
    match (off(SignIn::SignedIn), off(SignIn::SignedOut)) {
        (true, true) => Some("The MCP gateway is off. Turn it on to use sign-ins here."),
        (false, true) => Some("The MCP gateway is off, so you can't sign in here."),
        (true, false) => Some("The MCP gateway is off, so agents don't use these sign-ins."),
        (false, false) => None,
    }
}

// ---- the agents' own servers ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The agent as the user knows it.
    pub agent: String,
    pub driver: String,
    /// The config file, the home folder written `~`.
    pub file: String,
    pub project: Option<String>,
    pub disabled: bool,
}

/// A server an agent configures itself, as talia would save it. Its written values are not sent.
#[derive(Clone, PartialEq)]
pub struct Found {
    pub name: String,
    /// None when talia cannot run it (`sse`).
    pub transport: Option<Value>,
    /// Settings of the agent's that talia keeps no place for.
    pub dropped: Vec<String>,
    pub sources: Vec<Source>,
}

impl Found {
    /// What it keeps of being switched off: off only when every agent has it off.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.sources.iter().any(|source| !source.disabled)
    }
}

/// The answer of [`agent_servers`].
#[must_use]
pub fn found(answer: &Value) -> Vec<Found> {
    list(&answer["servers"])
        .iter()
        .map(|server| Found {
            name: text(&server["name"]),
            transport: server
                .get("transport")
                .filter(|one| one.is_object())
                .cloned(),
            dropped: strings(&server["dropped"]),
            sources: list(&server["sources"])
                .iter()
                .map(|source| Source {
                    agent: text(&source["agent"]),
                    driver: text(&source["driver"]),
                    file: text(&source["file"]),
                    project: source["project"].as_str().map(str::to_owned),
                    disabled: source["disabled"] == json!(true),
                })
                .collect(),
        })
        .collect()
}

fn folder_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
}

fn once(labels: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = Vec::new();
    for label in labels {
        if !seen.contains(&label) {
            seen.push(label);
        }
    }
    seen
}

/// The "From" column: the agents, and the project folders' names.
#[must_use]
pub fn from_short(sources: &[Source]) -> String {
    once(sources.iter().map(|source| match &source.project {
        None => source.agent.clone(),
        Some(project) => format!("{} · {}", source.agent, folder_name(project)),
    }))
    .join(", ")
}

/// The same in full, with the files.
#[must_use]
pub fn from_long(sources: &[Source]) -> String {
    once(sources.iter().map(|source| match &source.project {
        None => format!("{} ({})", source.agent, source.file),
        Some(project) => format!("{} · {project} ({})", source.agent, source.file),
    }))
    .join("\n")
}

fn name_base(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut base = String::new();
    let mut run = false;
    for letter in lower.chars() {
        if letter.is_ascii_lowercase() || letter.is_ascii_digit() || matches!(letter, '_' | '-') {
            base.push(letter);
            run = false;
        } else if !run {
            base.push('-');
            run = true;
        }
    }
    let base = base.trim_start_matches(|letter: char| !letter.is_ascii_lowercase());
    let base: String = base.trim_end_matches('-').chars().take(NAME_MAX).collect();
    if base.is_empty() {
        "server".to_owned()
    } else {
        base
    }
}

fn numbered(base: &str, suffix: u32) -> String {
    let suffix = suffix.to_string();
    let room = NAME_MAX.saturating_sub(suffix.len() + 1);
    let base: String = base.chars().take(room).collect();
    format!("{base}-{suffix}")
}

/// A name talia accepts for a server an agent named `name`, unused among `taken`.
#[must_use]
pub fn suggest_name(name: &str, taken: &BTreeSet<String>) -> String {
    let base = name_base(name);
    let free = |one: &str| !taken.contains(one) && !RESERVED.contains(&one);
    if free(&base) {
        return base;
    }
    let mut suffix = 2;
    loop {
        let one = numbered(&base, suffix);
        if free(&one) {
            return one;
        }
        suffix += 1;
    }
}

fn suggested(name: &str, candidate: &str) -> bool {
    if RESERVED.contains(&candidate) {
        return false;
    }
    let base = name_base(name);
    let suffix = candidate.rsplit_once('-').and_then(|(_, n)| n.parse().ok());
    candidate == base || suffix.is_some_and(|n: u32| n >= 2 && candidate == numbered(&base, n))
}

fn variables_of(transport: &Value) -> &[Value] {
    if transport["type"] == "http" {
        list(&transport["headers"])
    } else {
        list(&transport["env"])
    }
}

fn same_address(found: &Value, saved: &Value) -> bool {
    match (found["type"].as_str(), saved["type"].as_str()) {
        (Some("http"), Some("http")) => found["url"] == saved["url"],
        (Some("stdio"), Some("stdio")) => {
            found["command"] == saved["command"] && found["args"] == saved["args"]
        }
        _ => false,
    }
}

fn same_variables(found: &Value, saved: &Value) -> bool {
    let theirs = variables_of(found);
    let mut remaining: Vec<&Value> = variables_of(saved).iter().collect();
    if remaining.len() != theirs.len() {
        return false;
    }
    let http = found["type"] == "http";
    let key = |one: &Value| {
        let name = text(&one["name"]);
        if http { name.to_lowercase() } else { name }
    };
    let sensitive = |one: &Value| one["sensitive"] == json!(true);
    // Exact values first, so that a sensitive one, which matches any, cannot take their partner.
    let ordered = theirs
        .iter()
        .filter(|one| !sensitive(one))
        .chain(theirs.iter().filter(|one| sensitive(one)));
    for variable in ordered {
        let at = remaining.iter().position(|own| {
            key(own) == key(variable) && (sensitive(variable) || own["value"] == variable["value"])
        });
        let Some(at) = at else {
            return false;
        };
        remaining.remove(at);
    }
    true
}

/// Whether talia has the server already, at the same address with the same variables.
#[must_use]
pub fn in_talia(found: &Found, configs: &Map<String, Value>) -> bool {
    let Some(transport) = &found.transport else {
        return false;
    };
    configs.iter().any(|(name, config)| {
        suggested(&found.name, name)
            && same_address(transport, &config["transport"])
            && same_variables(transport, &config["transport"])
    })
}

/// Whether the agents here skip the server an agent configures under `name`.
#[must_use]
pub fn agent_server_off(settings: &Value, name: &str) -> bool {
    let off = list(&settings["disabledAgentMcpServers"])
        .iter()
        .any(|one| one == name);
    off && !is_ours(settings, name)
}

/// Whether `name` is a server talia gives the agents (`isT3McpServer`).
fn is_ours(settings: &Value, name: &str) -> bool {
    settings["mcpServers"].get(name).is_some()
        || settings["projectSettingsOverrides"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, project)| project["mcpServers"][name]["transport"].is_object())
}

/// Those talia can take first, then those it has, then those it cannot run.
pub fn sort_found(found: &mut [Found], configs: &Map<String, Value>) {
    found.sort_by_cached_key(|one| {
        let rank = if one.transport.is_none() {
            2
        } else {
            u8::from(in_talia(one, configs))
        };
        // Near enough to `localeCompare` for names: letters first, then their case.
        (rank, one.name.to_lowercase(), one.name.clone())
    });
}

// ---- the dialog ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Command,
    Url,
}

/// An environment variable or header of the form.
#[derive(Clone)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub sensitive: bool,
    /// The name the server keeps the value under; the value itself is not sent to clients.
    pub saved_as: Option<String>,
    /// A typed value was sent and the save failed: it is typed again.
    pub retype: bool,
}

impl Default for Variable {
    fn default() -> Self {
        Self {
            name: String::new(),
            value: String::new(),
            sensitive: true,
            saved_as: None,
            retype: false,
        }
    }
}

impl Variable {
    /// A saved secret that was not replaced.
    #[must_use]
    pub fn keeps_saved(&self) -> bool {
        self.saved_as.is_some() && self.value.is_empty()
    }
}

/// What the dialog's fields hold.
#[derive(Clone, Default)]
pub struct Form {
    pub name: String,
    pub kind: Kind,
    pub command: String,
    /// One argument per line, so that an argument can hold spaces.
    pub args: String,
    /// The saved arguments, kept as they are while the text is unchanged.
    pub saved_args: Option<Vec<String>>,
    pub url: String,
    pub variables: Vec<Variable>,
    /// A client the user registered, for servers that do not register one.
    pub manual: bool,
    pub client_id: String,
    pub client_secret: String,
    /// The server holds a secret for this client.
    pub secret_saved: bool,
    /// As [`Variable::retype`], for the client secret.
    pub retype_secret: bool,
    pub issuer: String,
    pub token_endpoint: String,
}

/// The form of a server with this transport; an empty one without.
#[must_use]
pub fn form(name: &str, transport: Option<&Value>) -> Form {
    let mut form = Form {
        name: name.to_owned(),
        ..Form::default()
    };
    let Some(transport) = transport else {
        return form;
    };
    let http = transport["type"] == "http";
    if http {
        form.kind = Kind::Url;
        form.url = text(&transport["url"]);
    } else {
        form.command = text(&transport["command"]);
        let args = strings(&transport["args"]);
        form.args = args.join("\n");
        form.saved_args = Some(args);
    }
    form.variables = variables_of(transport)
        .iter()
        .map(|one| {
            let name = text(&one["name"]);
            Variable {
                value: text(&one["value"]),
                sensitive: one["sensitive"] == json!(true),
                saved_as: (one["valueRedacted"] == json!(true)).then(|| name.clone()),
                name,
                retype: false,
            }
        })
        .collect();
    let oauth = &transport["oauth"];
    if oauth.is_object() {
        form.manual = true;
        form.client_id = text(&oauth["clientId"]);
        form.secret_saved = oauth["clientSecret"]["valueRedacted"] == json!(true);
        if !form.secret_saved {
            form.client_secret = text(&oauth["clientSecret"]["value"]);
        }
        form.issuer = text(&oauth["issuer"]);
        form.token_endpoint = text(&oauth["tokenEndpoint"]);
    }
    form
}

/// The first thing that stops a save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Name { taken: bool },
    Command,
    Url { missing: bool },
    ClientId,
    ClientSecret,
    Issuer,
    TokenEndpoint,
    VariableName { at: usize, duplicate: bool },
    VariableValue { at: usize },
}

impl Problem {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Name { taken: true } => "talia already has a server with this name.",
            Self::Name { taken: false } => {
                "Use lowercase letters, digits, - and _, starting with a letter."
            }
            Self::Command => "Enter the command that starts the server.",
            Self::Url { missing: true } => "Enter the server's URL.",
            Self::Url { missing: false } | Self::Issuer | Self::TokenEndpoint => {
                "Enter an http:// or https:// URL."
            }
            Self::ClientId => "Enter the client ID you registered.",
            Self::ClientSecret => "It was not saved: enter it again.",
            Self::VariableName {
                duplicate: false, ..
            } => "Give it a name without spaces.",
            Self::VariableName {
                duplicate: true, ..
            } => "This name is already used above.",
            Self::VariableValue { .. } => "Enter a value, or remove it.",
        }
    }
}

fn valid_name(name: &str) -> bool {
    name.len() <= NAME_MAX
        && !RESERVED.contains(&name)
        && name.starts_with(|letter: char| letter.is_ascii_lowercase())
        && name.chars().all(|letter| {
            letter.is_ascii_lowercase() || letter.is_ascii_digit() || matches!(letter, '_' | '-')
        })
}

fn web_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// The length of the reference (`${NAME}`, `${NAME:-default}`, `${env:NAME}`) at the start.
fn reference(rest: &str) -> Option<usize> {
    let inside = rest.strip_prefix("${")?;
    let end = inside.find('}')?;
    let body = &inside[..end];
    let body = body.strip_prefix("env:").unwrap_or(body);
    let name = body.split_once(":-").map_or(body, |(name, _)| name);
    let first = name.chars().next()?;
    let ok = (first.is_ascii_alphabetic() || first == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ok.then_some(end + 3)
}

/// Whether the address is an http(s) one once its `${NAME}` are filled in. One at the start can
/// bring the scheme.
fn http_address(url: &str) -> bool {
    if reference(url).is_some() {
        return true;
    }
    let mut filled = String::new();
    let mut rest = url;
    while let Some(letter) = rest.chars().next() {
        if let Some(length) = reference(rest) {
            // A port needs digits, a last host label of digits would be read as an IPv4 address.
            let port = filled
                .rsplit_once(':')
                .is_some_and(|(_, after)| after.chars().all(|c| c.is_ascii_digit()));
            filled.push(if port { '0' } else { 'x' });
            rest = &rest[length..];
        } else {
            filled.push(letter);
            rest = &rest[letter.len_utf8()..];
        }
    }
    web_url(&filled)
}

/// `taken` holds the other servers' names.
#[must_use]
pub fn problem(form: &Form, taken: &BTreeSet<String>) -> Option<Problem> {
    let name = form.name.trim();
    if !valid_name(name) {
        return Some(Problem::Name { taken: false });
    }
    if taken.contains(name) {
        return Some(Problem::Name { taken: true });
    }
    match form.kind {
        Kind::Command if form.command.trim().is_empty() => return Some(Problem::Command),
        Kind::Command => {}
        Kind::Url => {
            let url = form.url.trim();
            if url.is_empty() {
                return Some(Problem::Url { missing: true });
            }
            if !http_address(url) {
                return Some(Problem::Url { missing: false });
            }
            if form.manual {
                if form.client_id.trim().is_empty() {
                    return Some(Problem::ClientId);
                }
                if form.retype_secret && form.client_secret.is_empty() {
                    return Some(Problem::ClientSecret);
                }
                let issuer = form.issuer.trim();
                if !issuer.is_empty() && !web_url(issuer) {
                    return Some(Problem::Issuer);
                }
                let endpoint = form.token_endpoint.trim();
                if !endpoint.is_empty() && !web_url(endpoint) {
                    return Some(Problem::TokenEndpoint);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    for (at, variable) in form.variables.iter().enumerate() {
        let name = variable.name.trim();
        if name.is_empty()
            || name
                .chars()
                .any(|c| c.is_whitespace() || c == '=' || c == ':')
        {
            return Some(Problem::VariableName {
                at,
                duplicate: false,
            });
        }
        let key = if form.kind == Kind::Url {
            name.to_lowercase()
        } else {
            name.to_owned()
        };
        if !seen.insert(key) {
            return Some(Problem::VariableName {
                at,
                duplicate: true,
            });
        }
        let missing = variable.retype || variable.sensitive && !variable.keeps_saved();
        if variable.value.is_empty() && missing {
            return Some(Problem::VariableValue { at });
        }
    }
    None
}

fn variable(server: &str, variable: &Variable) -> Value {
    let name = variable.name.trim();
    let Some(saved_as) = variable.saved_as.as_deref() else {
        return json!({"name": name, "value": variable.value, "sensitive": variable.sensitive});
    };
    if !variable.value.is_empty() {
        return json!({"name": name, "value": variable.value, "sensitive": variable.sensitive});
    }
    let mut kept = json!({"name": name, "value": "", "sensitive": true, "valueRedacted": true});
    // A renamed variable says where its secret is kept, so that the save moves it.
    if saved_as != name {
        kept["storedAs"] = json!({"server": server, "variable": saved_as});
    }
    kept
}

fn oauth(form: &Form) -> Option<Value> {
    let client = form.client_id.trim();
    if !form.manual || client.is_empty() {
        return None;
    }
    let mut oauth = json!({ "clientId": client });
    for (key, value) in [
        ("issuer", &form.issuer),
        ("tokenEndpoint", &form.token_endpoint),
    ] {
        if !value.trim().is_empty() {
            oauth[key] = value.trim().into();
        }
    }
    if !form.client_secret.is_empty() {
        oauth["clientSecret"] = json!({"value": form.client_secret, "sensitive": true});
    } else if form.secret_saved {
        oauth["clientSecret"] = json!({"value": "", "sensitive": true, "valueRedacted": true});
    }
    Some(oauth)
}

/// What is saved. `enabled` is the switch of the server being edited or taken over.
#[must_use]
pub fn config(form: &Form, enabled: bool) -> Value {
    let name = form.name.trim();
    let variables: Vec<Value> = form
        .variables
        .iter()
        .map(|one| variable(name, one))
        .collect();
    let transport = match form.kind {
        Kind::Command => {
            let args = match &form.saved_args {
                // Lines cannot hold an empty argument or a line break: untouched ones stay.
                Some(saved) if saved.join("\n") == form.args => saved.clone(),
                _ => form
                    .args
                    .split('\n')
                    .filter(|arg| !arg.trim().is_empty())
                    .map(str::to_owned)
                    .collect(),
            };
            json!({"type": "stdio", "command": form.command.trim(), "args": args, "env": variables})
        }
        Kind::Url => {
            let mut transport =
                json!({"type": "http", "url": form.url.trim(), "headers": variables});
            if let Some(oauth) = oauth(form) {
                transport["oauth"] = oauth;
            }
            transport
        }
    };
    json!({ "enabled": enabled, "transport": transport })
}

/// The whole command the form would have agents run. A word with a space or a quote in it is
/// quoted as a shell would, so that it shows where each argument ends.
#[must_use]
pub fn command_line(form: &Form) -> Option<String> {
    if form.kind != Kind::Command || form.command.trim().is_empty() {
        return None;
    }
    let transport = &config(form, true)["transport"];
    let mut words = vec![text(&transport["command"])];
    words.extend(strings(&transport["args"]));
    let quoted = words.iter().map(|word| {
        let plain = !word.is_empty()
            && !word.contains(|c: char| c.is_whitespace() || c == '\'' || c == '"');
        if plain {
            word.clone()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    });
    Some(quoted.collect::<Vec<_>>().join(" "))
}

/// `words` without any of the values typed into the form, for a server that repeats them.
#[must_use]
pub fn without_secrets(words: &str, form: &Form) -> String {
    let mut words = words.to_owned();
    let typed = form
        .variables
        .iter()
        .filter(|one| one.sensitive)
        .map(|one| one.value.as_str())
        .chain([form.client_secret.as_str()]);
    for secret in typed.filter(|secret| !secret.is_empty()) {
        words = words.replace(secret, "•••");
    }
    words
}

mod approvals;
mod attention;

pub use approvals::*;
pub use attention::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod managed_tests {
    use serde_json::json;

    use super::{managed, managed_adding};

    #[test]
    fn a_lock_covers_what_is_under_it_and_what_holds_it() {
        let config = json!({"managedPolicy": {"organization": "Example Corp",
            "lockedSettings": ["mcpServers.board"]}});
        let why = Some("Managed by Example Corp.".to_owned());
        assert_eq!(managed(&config, "mcpServers.board"), why);
        assert_eq!(managed(&config, "mcpServers"), why);
        assert_eq!(managed(&config, "mcpServers.board.enabled"), why);
        assert_eq!(managed(&config, "mcpServers.boards"), None);
        assert_eq!(managed_adding(&config), None);
        assert_eq!(managed(&json!({}), "mcpServers"), None);
    }
}
