//! Settings → Source control: the tools and hosts the server finds, the tokens it keeps for a host,
//! and the accounts of the issue trackers. A token goes into a payload made here and nowhere else;
//! nothing read here holds one.

use std::time::Duration;

use serde_json::{Value, json};

use crate::own_words;
use crate::providers::Reference;
use crate::refusals;
use crate::settings::UPDATE;
use crate::trackers_rules::{self, Found};
use crate::{Call, Refusal};

pub const DISCOVER: &str = "server.discoverSourceControl";
pub const LIST: &str = "issueTrackers.list";
pub const CONNECT: &str = "issueTrackers.connect";

/// The server runs every hosting tool to answer.
#[must_use]
pub fn discover() -> Call {
    Call::read(DISCOVER, json!({})).within(Duration::from_secs(120))
}

#[must_use]
pub fn list() -> Call {
    Call::read(LIST, json!({}))
}

/// A host whose tokens the server keeps by host name, as the web app's `credentials` hosts.
#[derive(Debug, PartialEq, Eq)]
pub struct Keyed {
    pub kind: &'static str,
    pub label: &'static str,
    pub public_host: &'static str,
    /// The variable and the command line login a saved token goes before.
    pub variable: &'static str,
    pub cli: &'static str,
    pub cli_label: &'static str,
    pub access: &'static str,
    /// Where a token is made, on the host itself.
    pub token_path: &'static str,
}

impl Keyed {
    /// The page of `host` that makes a token. None for what is no host name.
    #[must_use]
    pub fn new_token_url(&self, typed: &str) -> Option<String> {
        let host = match host_name(typed) {
            host if host.is_empty() => self.public_host.to_owned(),
            host => host,
        };
        let plain = |one: char| one.is_alphanumeric() || matches!(one, '.' | '-' | ':');
        (host.chars().all(plain)).then(|| format!("https://{host}{}", self.token_path))
    }
}

pub const KEYED: [Keyed; 2] = [
    Keyed {
        kind: "github",
        label: "GitHub",
        public_host: "github.com",
        variable: "GH_TOKEN",
        cli: "gh",
        cli_label: "GitHub CLI",
        access: "read and write access to pull requests and contents",
        token_path: "/settings/personal-access-tokens/new",
    },
    Keyed {
        kind: "tanstack-source",
        label: "TanStack Source",
        public_host: "source.tanstack.com",
        variable: "SRC_TOKEN",
        cli: "src",
        cli_label: "Source CLI",
        access: "read and write access to repositories, issues and pull requests",
        token_path: "/settings/tokens",
    },
];

#[must_use]
pub fn keyed(kind: &str) -> Option<&'static Keyed> {
    KEYED.iter().find(|one| one.kind == kind)
}

/// The hosts with a saved token, from the settings as the server shows them: a token is only ever a
/// mark there, or the name of a secret.
#[must_use]
pub fn saved_hosts(settings: &Value, kind: &str) -> Vec<String> {
    let tokens = settings["sourceControlHosts"][kind]["tokens"].as_object();
    let saved = tokens.into_iter().flatten().filter(|(_, token)| {
        token.is_object() || token.as_str().is_some_and(|text| !text.is_empty())
    });
    saved.map(|(host, _)| host.clone()).collect()
}

/// One field of a host that keeps its credentials whole, not by host name.
#[derive(Debug, PartialEq, Eq)]
pub struct Slot {
    pub key: &'static str,
    pub label: &'static str,
    pub about: &'static str,
    pub placeholder: &'static str,
    pub secret: bool,
}

/// A host with such fields, as the web app's host settings forms.
#[derive(Debug, PartialEq, Eq)]
pub struct Fielded {
    pub kind: &'static str,
    pub label: &'static str,
    pub slots: &'static [Slot],
    /// A page that makes one of them: the link's words and its address.
    pub link: Option<(&'static str, &'static str)>,
}

/// Bitbucket's page for a new API token, with the scopes the server needs already chosen.
const BITBUCKET_TOKEN: &str = concat!(
    "https://id.atlassian.com/manage-profile/security/api-tokens?autofillToken=&appId=bitbucket",
    "&selectedScopes=%5B%22read%3Auser%3Abitbucket%22%2C%22read%3Aworkspace%3Abitbucket%22",
    "%2C%22read%3Arepository%3Abitbucket%22%2C%22write%3Arepository%3Abitbucket%22",
    "%2C%22admin%3Arepository%3Abitbucket%22%2C%22read%3Apullrequest%3Abitbucket%22",
    "%2C%22write%3Apullrequest%3Abitbucket%22%2C%22read%3Apipeline%3Abitbucket%22",
    "%2C%22write%3Apipeline%3Abitbucket%22%5D&expiryDays=30",
);

pub const FIELDED: [Fielded; 2] = [
    Fielded {
        kind: "bitbucket",
        label: "Bitbucket",
        slots: &[
            Slot {
                key: "accessToken",
                label: "Access token",
                about: "Scoped to one repository, project, or workspace. Create it in that item's \
                        Bitbucket settings.",
                placeholder: "",
                secret: true,
            },
            Slot {
                key: "email",
                label: "Atlassian account email",
                about: "With an API token instead of an access token.",
                placeholder: "you@example.com",
                secret: false,
            },
            Slot {
                key: "apiToken",
                label: "API token",
                about: "Reaches every repository your Atlassian account can.",
                placeholder: "",
                secret: true,
            },
        ],
        link: Some(("Create an API token", BITBUCKET_TOKEN)),
    },
    Fielded {
        kind: "gitcafe",
        label: "GitCafe",
        slots: &[Slot {
            key: "token",
            label: "Token",
            about: "A git.cafe token, used before CAFE_TOKEN and the cafe login, so GitCafe works \
                    without the CLI signed in.",
            placeholder: "",
            secret: true,
        }],
        link: None,
    },
];

#[must_use]
pub fn fielded(kind: &str) -> Option<&'static Fielded> {
    FIELDED.iter().find(|one| one.kind == kind)
}

/// A saved field's value when it is no secret, and whether there is one at all.
#[must_use]
pub fn saved_field<'a>(settings: &'a Value, kind: &str, key: &str) -> Option<&'a str> {
    match &settings["sourceControlHosts"][kind][key] {
        // A reference to a secret: saved, with nothing to show.
        Value::Object(_) => Some(""),
        value => value.as_str().filter(|text| !text.is_empty()),
    }
}

/// Changes these fields of a host; an empty value takes one away. The others stay.
#[must_use]
pub fn set_fields(kind: &str, fields: &[(&str, &str)]) -> Call {
    let fields = fields
        .iter()
        .map(|(key, value)| ((*key).to_owned(), json!(value)));
    let patch = json!({ "sourceControlHosts": { kind: Value::Object(fields.collect()) } });
    Call::change(UPDATE, json!({ "patch": patch })).private()
}

/// Whether the pickers for adding and publishing a project offer this host.
#[must_use]
pub fn offer(kind: &str, on: bool) -> Call {
    let patch = json!({ "offeredSourceControlProviders": { kind: on } });
    Call::change(UPDATE, json!({ "patch": patch }))
}

/// A host's name as the server keys it.
#[must_use]
pub fn host_name(typed: &str) -> String {
    typed.trim().to_lowercase()
}

/// Saves `token` for one host; an empty one takes the host's token away. Other hosts keep theirs.
#[must_use]
pub fn set_token(kind: &str, host: &str, token: &str) -> Call {
    let patch = json!({ "sourceControlHosts": { kind: { "tokens": { host: token } } } });
    Call::change(UPDATE, json!({ "patch": patch })).private()
}

/// The reference a host's token is read from, when it is read from a secret provider.
#[must_use]
pub fn saved_reference(settings: &Value, kind: &str, host: &str) -> Option<Reference> {
    let held = &settings["sourceControlHosts"][kind]["tokens"][host];
    held.get("provider").map(|_| Reference::read(held))
}

/// Saves where one host's token is read from. Other hosts keep theirs.
#[must_use]
pub fn set_token_reference(kind: &str, host: &str, from: &Reference) -> Call {
    let held = from.value();
    let patch = json!({ "sourceControlHosts": { kind: { "tokens": { host: held } } } });
    Call::change(UPDATE, json!({ "patch": patch })).private()
}

fn option(value: &Value) -> Option<String> {
    let text = value["value"].as_str()?;
    (value["_tag"] == "Some" && !text.is_empty()).then(|| text.to_owned())
}

/// How a row stands, as its chip says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Good,
    Plain,
    Off,
}

/// One version control tool or hosting provider as the server found it.
#[derive(Debug, PartialEq, Eq)]
pub struct Tool {
    pub kind: String,
    pub label: String,
    pub provider: bool,
    pub version: Option<String>,
    pub chip: (&'static str, State),
    /// Who the tool is signed in as. Not in the summary: a screen hides it until asked.
    pub account: Option<String>,
    /// The rest of what is said of it; empty when there is nothing besides the account.
    pub summary: String,
    pub logins: Vec<Found>,
    /// The server can sign in here with its own app.
    pub app_sign_in: bool,
}

impl Tool {
    fn read(item: &Value) -> Self {
        let text = |name: &str| item[name].as_str().unwrap_or_default().to_owned();
        let label = text("label");
        let auth = &item["auth"];
        let provider = auth.is_object();
        let available = item["status"] == "available";
        let status = auth["status"].as_str().unwrap_or_default();
        let coming = !provider && item["implemented"] == false;
        let chip = if coming {
            ("Coming soon", State::Plain)
        } else if !available {
            ("Not installed", State::Off)
        } else if !provider {
            ("Ready", State::Good)
        } else if status == "authenticated" {
            ("Authenticated", State::Good)
        } else if status == "unauthenticated" {
            ("Not authenticated", State::Plain)
        } else {
            ("Available", State::Plain)
        };
        let executable = item["executable"].as_str();
        let hint = text("installHint");
        let logins: Vec<Found> = auth["accounts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|one| Found {
                host: one["host"].as_str().unwrap_or_default().to_owned(),
                account: one["account"].as_str().unwrap_or_default().to_owned(),
                active: one["active"] == true,
                authenticated: one["authenticated"] == true,
                error: one["error"]
                    .as_str()
                    .map(|text| own_words::said(text).into_owned()),
                variable: one["environmentVariable"].as_str().map(str::to_owned),
            })
            .collect();
        let detail = option(&auth["detail"]).map(|text| own_words::said(&text).into_owned());
        let account = option(&auth["account"])
            .filter(|_| !coming && available && provider && status == "authenticated");
        let summary = if coming {
            format!("Support for {label} is coming soon.")
        } else if !available {
            format!("Not available on this server: {hint}")
        } else if !provider {
            "Available".to_owned()
        } else if status == "authenticated" {
            match (&account, detail) {
                (Some(_), detail) => detail.unwrap_or_default(),
                (None, Some(detail)) => format!("Signed in · {detail}"),
                (None, None) => "Signed in".to_owned(),
            }
        } else if status == "unauthenticated" {
            match executable {
                None => format!("Available. {hint}"),
                Some(_) if logins.iter().any(|one| one.authenticated) => {
                    detail.unwrap_or_else(|| format!("Every {label} host is turned off."))
                }
                Some(tool) => {
                    format!(
                        "Sign in with {tool} on the server host to enable change request features."
                    )
                }
            }
        } else {
            match (detail, executable) {
                (Some(detail), _) => format!("Could not verify {label}. {detail}"),
                (None, Some(tool)) => format!("{tool} found on this environment"),
                (None, None) => "Available".to_owned(),
            }
        };
        Self {
            kind: text("kind"),
            version: option(&item["version"]),
            label,
            provider,
            chip,
            account,
            summary,
            logins,
            app_sign_in: item["appSignIn"] == true,
        }
    }
}

/// The answer of [`DISCOVER`]: the version control tools, then the providers. None when it is not
/// that answer.
#[must_use]
pub fn tools(answer: &Value) -> Option<Vec<Tool>> {
    let systems = answer["versionControlSystems"].as_array()?;
    let providers = answer["sourceControlProviders"].as_array()?;
    Some(systems.iter().chain(providers).map(Tool::read).collect())
}

/// What a tracker needs beside its key, such as a site and an email.
#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub placeholder: String,
}

/// One account of a tracker. A tracker's first account has no id.
#[derive(Debug, PartialEq, Eq)]
pub struct Account {
    pub tracker: String,
    pub id: Option<String>,
    pub name: String,
    pub workspace: Option<String>,
    pub connected: bool,
    /// Who the key is; none when the tracker did not accept it.
    pub account: Option<String>,
    pub detail: Option<String>,
    pub key_label: String,
    pub fields: Vec<Field>,
    /// The saved values beside the key, which are not secret.
    pub values: Vec<(String, String)>,
    /// How many projects read their issues through this account.
    pub projects: usize,
    /// What a project can be bound to, as key and name, and what the tracker calls one.
    pub scopes: Vec<(String, String)>,
    pub scope_noun: String,
    /// The scopes each bound project reads through this account.
    pub bound: Vec<(String, Vec<String>)>,
}

impl Account {
    fn read(one: &Value) -> Self {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let fields = one["credential"]["fields"].as_array();
        Self {
            tracker: text(&one["tracker"]).unwrap_or_default(),
            id: text(&one["accountId"]),
            name: text(&one["displayName"]).unwrap_or_default(),
            workspace: text(&one["workspace"]),
            connected: one["connected"] == true,
            account: text(&one["account"]),
            detail: text(&one["detail"]).map(|text| own_words::said(&text).into_owned()),
            key_label: text(&one["credential"]["label"]).unwrap_or_default(),
            fields: fields
                .into_iter()
                .flatten()
                .map(|field| Field {
                    key: text(&field["key"]).unwrap_or_default(),
                    label: text(&field["label"]).unwrap_or_default(),
                    placeholder: text(&field["placeholder"]).unwrap_or_default(),
                })
                .collect(),
            values: one["fields"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(key, value)| Some((key.clone(), text(value)?)))
                .collect(),
            projects: 0,
            scopes: one["scopes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|scope| Some((text(&scope["key"])?, text(&scope["name"])?)))
                .collect(),
            scope_noun: text(&one["scopeNoun"]).unwrap_or_else(|| "scope".to_owned()),
            bound: Vec::new(),
        }
    }

    /// The account's name in an element's key.
    #[must_use]
    pub fn key(&self) -> String {
        format!(
            "{}:{}",
            self.tracker,
            self.id.as_deref().unwrap_or_default()
        )
    }

    /// The scopes this account has `project` read.
    #[must_use]
    pub fn bound_scopes(&self, project: &str) -> Vec<String> {
        let found = self.bound.iter().find(|(id, _)| id == project);
        found.map_or_else(Vec::new, |(_, scopes)| scopes.clone())
    }

    /// The line under the tracker's name.
    #[must_use]
    pub fn summary(&self) -> String {
        match (&self.account, self.connected) {
            (Some(account), true) => {
                let linked = match self.projects {
                    0 => "no projects linked yet".to_owned(),
                    1 => "1 project linked".to_owned(),
                    n => format!("{n} projects linked"),
                };
                format!("Connected as {account} · {linked}")
            }
            (None, true) => self
                .detail
                .clone()
                .unwrap_or_else(|| "Credential rejected".to_owned()),
            (_, false) => "Not connected".to_owned(),
        }
    }
}

/// The answer of [`LIST`]: each tracker's first account, followed by the added ones. None when it
/// is not that answer.
#[must_use]
pub fn accounts(answer: &Value) -> Option<Vec<Account>> {
    let part = |name: &str| answer[name].as_array().into_iter().flatten();
    answer["trackers"].as_array()?;
    let bindings = trackers_rules::bindings(answer);
    let all = part("trackers")
        .flat_map(|first| {
            let added = part("accounts").filter(move |one| one["tracker"] == first["tracker"]);
            std::iter::once(first).chain(added)
        })
        .map(|one| {
            let mut account = Account::read(one);
            let (tracker, id) = (account.tracker.as_str(), account.id.as_deref());
            account.bound = bindings
                .iter()
                .filter_map(|(project, binding)| {
                    let scopes = trackers_rules::bound(tracker, id, Some(binding));
                    (!scopes.is_empty()).then(|| (project.clone(), scopes))
                })
                .collect();
            account.projects = account.bound.len();
            account
        })
        .collect();
    Some(all)
}

/// Stores `token` for a tracker: a new account with `add`, else the one of `id`.
#[must_use]
pub fn connect(
    tracker: &str,
    id: Option<&str>,
    add: bool,
    token: &str,
    fields: &[(String, String)],
) -> Call {
    let mut payload = json!({ "tracker": tracker, "token": token });
    if add {
        payload["addAccount"] = json!(true);
    }
    if let Some(id) = id {
        payload["accountId"] = json!(id);
    }
    if !fields.is_empty() {
        let fields = fields
            .iter()
            .map(|(key, value)| (key.clone(), json!(value.trim())));
        payload["fields"] = Value::Object(fields.collect());
    }
    // The tracker is asked about the key before it is stored.
    Call::change(CONNECT, payload)
        .private()
        .within(Duration::from_secs(120))
}

/// Takes the key of this account away, and the projects bound to it.
#[must_use]
pub fn disconnect(tracker: &str, id: Option<&str>) -> Call {
    let mut payload = json!({ "tracker": tracker, "token": null });
    if let Some(id) = id {
        payload["accountId"] = json!(id);
    }
    Call::change(CONNECT, payload)
}

/// A refused call in the server's words. `secret` is taken out of them, should they repeat it.
#[must_use]
pub fn why(refusal: &Refusal, secret: &str) -> String {
    let said = refusals::said(refusal);
    let said = match said.trim() {
        "" => "The request failed.".to_owned(),
        said => said.to_owned(),
    };
    if secret.is_empty() {
        return said;
    }
    // Also as JSON writes it, should the words be the error as it came.
    let written = Value::from(secret).to_string();
    said.replace(secret, "…")
        .replace(written.trim_matches('"'), "…")
}

/// Upstream's sentence for a `ServerSettingsError`, which carries none of its own.
pub(crate) fn settings_error(error: &Value) -> String {
    let text = |name: &str| error[name].as_str();
    let operation = text("operation").unwrap_or("change");
    let manager = text("managedBy");
    match operation {
        "write-managed-setting" => {
            let setting = text("managedSetting").unwrap_or("This setting");
            let manager = manager.unwrap_or("your organization");
            return format!("{setting} is managed by {manager} and cannot be changed.");
        }
        "use-disallowed-provider" => {
            let whose = manager.map_or_else(
                || "Your organization".to_owned(),
                |name| format!("{name}'s"),
            );
            let provider = { text("providerLabel") }.or_else(|| text("providerInstanceId"));
            let provider = provider.unwrap_or("this");
            return format!("{whose} policy does not allow the {provider} provider.");
        }
        _ => {}
    }
    let part = |before: &str, name: &str| {
        text(name).map_or_else(String::new, |value| format!(" {before} {value}"))
    };
    format!(
        "Server settings {operation} failed{}{}{}.",
        part("for provider", "providerInstanceId"),
        part("and environment variable", "environmentVariable"),
        part("at", "settingsPath")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_in_the_payload_and_in_nothing_printed() {
        let one = set_token("github", "github.com", "ghp_secret");
        let two = connect("linear", None, true, "ghp_secret", &[]);
        for call in [one, two] {
            assert!(call.payload.to_string().contains("ghp_secret"));
            let printed = format!("{call:?}");
            assert!(!printed.contains("ghp_secret"), "{printed}");
        }
        let printed = format!("{:?}", disconnect("linear", Some("a1")));
        assert!(printed.contains("a1"), "{printed}");
    }

    #[test]
    fn a_refusal_does_not_repeat_the_secret() {
        let refusal = Refusal {
            tag: "IssueTrackerConnectionError".to_owned(),
            text: r#"{"detail":"ghp_secret was not accepted."}"#.to_owned(),
        };
        assert_eq!(why(&refusal, "ghp_secret"), "… was not accepted.");
    }

    #[test]
    fn a_settings_error_is_said_in_words() {
        // The two shapes a server writes: talia's `ServerSettingsError::wire`, and a managed
        // setting as the contract has it.
        let said = |text: Value| {
            let refusal = Refusal {
                tag: "ServerSettingsError".to_owned(),
                text: text.to_string(),
            };
            why(&refusal, "ghp_secret")
        };
        let failed = json!({"_tag": "ServerSettingsError", "settingsPath": "/srv/settings.json",
            "operation": "write-secret", "cause": {"name": "Error", "message": "no"}});
        assert_eq!(
            said(failed),
            "Server settings write-secret failed at /srv/settings.json."
        );
        let managed = json!({"_tag": "ServerSettingsError", "settingsPath": "/srv/settings.json",
            "operation": "write-managed-setting", "managedSetting": "sourceControlHosts",
            "managedBy": "Harbour IT"});
        assert_eq!(
            said(managed),
            "sourceControlHosts is managed by Harbour IT and cannot be changed."
        );
    }

    #[test]
    fn a_link_that_makes_a_token_is_only_built_for_a_host_name() {
        let github = keyed("github").unwrap();
        assert_eq!(
            github.new_token_url(" GitHub.Example ").as_deref(),
            Some("https://github.example/settings/personal-access-tokens/new")
        );
        assert!(github.new_token_url("evil.example/x?").is_none());
        assert!(github.new_token_url("a@evil.example").is_none());
    }

    #[test]
    fn fields_are_sent_as_typed_and_not_printed() {
        let call = set_fields("bitbucket", &[("apiToken", "bb_secret"), ("email", "")]);
        assert_eq!(
            call.payload["patch"]["sourceControlHosts"]["bitbucket"],
            json!({"apiToken": "bb_secret", "email": ""})
        );
        assert!(!format!("{call:?}").contains("bb_secret"));
        let settings = json!({"sourceControlHosts": {"bitbucket": {
            "accessToken": "", "apiToken": "••••••", "email": "m@example.com"}}});
        assert_eq!(saved_field(&settings, "bitbucket", "accessToken"), None);
        assert_eq!(
            saved_field(&settings, "bitbucket", "email"),
            Some("m@example.com")
        );
    }

    #[test]
    fn saved_hosts_are_those_with_a_mark() {
        let settings = json!({"sourceControlHosts": {"github": {"tokens": {
            "github.com": "••••••", "gone.example": "", "vault.example": {"ref": "x"}}}}});
        let mut hosts = saved_hosts(&settings, "github");
        hosts.sort();
        assert_eq!(hosts, ["github.com", "vault.example"]);
    }

    #[test]
    fn tools_say_how_they_stand() {
        let some = |value: &str| json!({"_tag": "Some", "value": value});
        let found = tools(&json!({
            "versionControlSystems": [
                {"kind": "jj", "label": "Jujutsu", "implemented": false, "status": "missing",
                 "installHint": "Install it.", "version": {"_tag": "None"}}],
            "sourceControlProviders": [
                {"kind": "github", "label": "GitHub", "executable": "gh", "status": "available",
                 "installHint": "", "version": {"_tag": "None"},
                 "auth": {"status": "authenticated", "account": some("octo"),
                          "detail": {"_tag": "None"},
                          "accounts": [{"host": "github.com", "account": "octo",
                                        "authenticated": true}]}},
                {"kind": "gitlab", "label": "GitLab", "executable": "glab", "status": "missing",
                 "installHint": "Install glab.", "version": {"_tag": "None"},
                 "auth": {"status": "unknown"}}],
        }))
        .unwrap();
        assert!(tools(&json!({})).is_none());
        assert_eq!(found[0].chip.0, "Coming soon");
        assert_eq!(found[1].account.as_deref(), Some("octo"));
        assert_eq!(found[1].summary, "");
        assert_eq!(found[1].logins[0].account, "octo");
        assert_eq!(found[2].chip, ("Not installed", State::Off));
        assert_eq!(
            found[2].summary,
            "Not available on this server: Install glab."
        );
    }

    #[test]
    fn added_accounts_follow_their_tracker() {
        let found = accounts(&json!({
            "trackers": [{"tracker": "linear", "displayName": "Linear", "connected": false},
                         {"tracker": "jira", "displayName": "Jira", "connected": false}],
            "accounts": [{"tracker": "linear", "accountId": "a2", "displayName": "Linear",
                          "connected": true, "account": "mira"}],
            "bindings": {"p1": {"tracker": "linear", "scope": "A"}},
        }))
        .unwrap();
        assert!(accounts(&json!({})).is_none());
        let keys: Vec<String> = found.iter().map(Account::key).collect();
        assert_eq!(keys, ["linear:", "linear:a2", "jira:"]);
        assert_eq!(found[0].projects, 1);
        assert_eq!(
            found[1].summary(),
            "Connected as mira · no projects linked yet"
        );
    }
}
