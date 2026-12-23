//! What each tool's `auth status` means. Upstream's `parseAuth` of every
//! provider.

use indexmap::IndexMap;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use super::probe::{Auth, Ran};
use crate::forgejo::{default_login, server_of};

/// The first line of `text` that is not about a token.
fn safe_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| {
        let start = line
            .trim_start_matches(|c: char| c == '-' || c.is_whitespace())
            .to_lowercase();
        let token = start.strip_prefix("token").is_some_and(|rest| {
            let scopes = rest.trim_start();
            rest.starts_with(':')
                || (scopes.len() < rest.len()
                    && (scopes.starts_with("scope:") || scopes.starts_with("scopes:")))
        });
        !line.is_empty() && !token
    })
}

fn first_safe_line(text: &str) -> Option<&str> {
    safe_lines(text).next()
}

/// A host name, with a port or without.
fn is_host(text: &str) -> bool {
    let (name, port) = match text.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (text, None),
    };
    port.is_none_or(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

#[derive(Deserialize)]
struct GhStatus {
    hosts: IndexMap<String, Vec<GhEntry>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhEntry {
    state: String,
    error: Option<String>,
    active: bool,
    host: String,
    login: String,
    token_source: Option<String>,
}

struct GhAccount {
    host: String,
    account: String,
    authenticated: bool,
    active: bool,
    error: Option<String>,
    variable: Option<String>,
}

/// `parseGitHubAuthStatus`; `None` for anything but the JSON asked for.
fn gh_accounts(text: &str) -> Option<Vec<GhAccount>> {
    let status: GhStatus = serde_json::from_str(text).ok()?;
    let accounts = status.hosts.into_values().flatten().filter_map(|entry| {
        let host = entry.host.trim().to_lowercase();
        let login = entry.login.trim();
        if host.is_empty() || login.is_empty() {
            return None;
        }
        let variable = entry.token_source.filter(|source| {
            let source = source.strip_suffix("_TOKEN").unwrap_or_default();
            let source = source.strip_suffix("_ENTERPRISE").unwrap_or(source);
            source == "GH" || source == "GITHUB"
        });
        Some(GhAccount {
            host,
            account: login.to_owned(),
            authenticated: entry.state == "success",
            active: entry.active,
            error: entry
                .error
                .map(|error| error.trim().to_owned())
                .filter(|error| !error.is_empty()),
            variable,
        })
    });
    Some(accounts.collect())
}

/// `findAuthenticatedGitHubAccount`.
fn signed_in<'a>(accounts: impl Iterator<Item = &'a GhAccount> + Clone) -> Option<&'a GhAccount> {
    accounts
        .clone()
        .find(|entry| entry.authenticated && entry.active)
        .or_else(|| accounts.clone().find(|entry| entry.authenticated))
}

/// `parseGitHubAuth`. `choices` is `sourceControlHosts.github.hosts`.
pub(super) fn github(ran: &Ran, choices: &Value) -> Auth {
    let parsed = gh_accounts(&ran.stdout);
    let readable = parsed.is_some();
    let accounts = parsed.unwrap_or_default();
    let listed = readable.then(|| {
        accounts
            .iter()
            .map(|entry| {
                let mut account = json!({
                    "host": entry.host,
                    "account": entry.account,
                    "active": entry.active,
                    "authenticated": entry.authenticated,
                });
                if let Some(error) = &entry.error {
                    account["error"] = json!(error);
                }
                if let Some(variable) = &entry.variable {
                    account["environmentVariable"] = json!(variable);
                }
                account
            })
            .collect::<Value>()
    });
    let fallback = signed_in(accounts.iter());
    let hosts = fallback
        .into_iter()
        .chain(accounts.iter())
        .map(|entry| entry.host.as_str());
    // `effectiveGitHubAccount`, host by host.
    let chosen = hosts
        .filter_map(|host| {
            let choice = &choices[host];
            if choice["enabled"] == Value::Bool(false) {
                return None;
            }
            let usable = || {
                accounts
                    .iter()
                    .filter(|entry| entry.host == host && entry.authenticated)
            };
            usable()
                .find(|entry| entry.variable.is_some())
                .or_else(|| {
                    let wanted = choice["account"].as_str()?;
                    usable().find(|entry| entry.account == wanted)
                })
                .or_else(|| signed_in(usable()))
        })
        .next();
    let mut auth = if let Some(chosen) = chosen {
        let auth = Auth::new("authenticated")
            .account(&chosen.account)
            .host(&chosen.host);
        match &chosen.variable {
            Some(variable) => auth.detail(format!(
                "Using {variable} from the server environment; it overrides the account chosen in Settings."
            )),
            None => auth,
        }
    } else if let Some(fallback) = fallback {
        Auth::new("unauthenticated").host(&fallback.host).detail(
            "Every GitHub host gh is signed in to is turned off in Settings → Source control & issues.",
        )
    } else if readable {
        let failed = accounts
            .iter()
            .find(|entry| entry.active)
            .or_else(|| accounts.first());
        Auth::new("unauthenticated")
            .host(failed.map_or("", |entry| entry.host.as_str()))
            .detail(failed.and_then(|entry| entry.error.as_deref()).unwrap_or(
                "Run `gh auth login` to authenticate GitHub CLI with an active account.",
            ))
    } else {
        let output = ran.combined();
        if ran.code != 0 && output.contains("unknown flag: --json") {
            return Auth::new("unknown").detail(
                "GitHub CLI is too old to report sign-in status. Update `gh` to 2.81.0 or newer (for example `brew upgrade gh`) and rescan.",
            );
        }
        if ran.code != 0 {
            return Auth::new("unauthenticated").detail(
                first_safe_line(&output)
                    .unwrap_or("Run `gh auth login` to authenticate GitHub CLI."),
            );
        }
        return Auth::new("unknown").detail(
            first_safe_line(&output).unwrap_or("GitHub CLI auth status could not be parsed."),
        );
    };
    auth.accounts = listed;
    auth
}

/// `parseGitLabAuthStatusHosts`: the host and the account of each block.
pub(crate) fn gitlab_hosts(text: &str) -> Vec<(String, Option<String>)> {
    let logged_in = Regex::new(r"(?i)Logged in to .+? as\s+([^\s(]+)").ok();
    let mut hosts: Vec<(String, Vec<&str>)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if raw.len() == raw.trim_start().len() && (is_host(line) || line.starts_with('[')) {
            hosts.push((line.to_lowercase(), Vec::new()));
        } else if let Some((_, lines)) = hosts.last_mut() {
            lines.push(line);
        }
    }
    hosts
        .into_iter()
        .map(|(host, lines)| {
            let lines = lines.join("\n");
            let account = logged_in
                .as_ref()
                .and_then(|pattern| pattern.captures(&lines))
                .map(|found| found[1].to_owned());
            (host, account)
        })
        .collect()
}

/// `parseGitLabAuth`.
pub(super) fn gitlab(ran: &Ran) -> Auth {
    let output = ran.combined();
    let found = gitlab_hosts(&output)
        .into_iter()
        .find_map(|(host, account)| account.map(|account| (host, account)));
    let account = found.as_ref().map(|(_, a)| a.clone()).or_else(|| {
        [
            r"(?i)Logged in to .* as\s+([^\s(]+)",
            r"(?i)Logged in to .* account\s+([^\s(]+)",
            r"(?i)account:\s*([^\s(]+)",
        ]
        .into_iter()
        .filter_map(|pattern| Regex::new(pattern).ok())
        .find_map(|pattern| Some(pattern.captures(&output)?[1].to_owned()))
    });
    let host = found.map(|(host, _)| host).or_else(|| {
        safe_lines(&output)
            .map(|line| line.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()))
            .find(|line| is_host(line))
            .map(str::to_owned)
    });
    let host = host.unwrap_or_default();
    if let Some(account) = account {
        return Auth::new("authenticated").account(account).host(host);
    }
    let (status, otherwise) = if ran.code != 0 {
        (
            "unauthenticated",
            "Run `glab auth login` to authenticate GitLab CLI.",
        )
    } else {
        ("unknown", "GitLab CLI auth status could not be parsed.")
    };
    Auth::new(status)
        .host(host)
        .detail(first_safe_line(&output).unwrap_or(otherwise))
}

/// `parseAzureAuth`.
pub(super) fn azure(ran: &Ran) -> Auth {
    if ran.code != 0 {
        return Auth::new("unauthenticated").detail(
            first_safe_line(&ran.combined()).unwrap_or("Run `az login` to authenticate Azure CLI."),
        );
    }
    match ran.stdout.trim().lines().next().map(str::trim) {
        Some(account) if !account.is_empty() => Auth::new("authenticated")
            .account(account)
            .host("dev.azure.com"),
        _ => Auth::new("unknown")
            .host("dev.azure.com")
            .detail("Azure CLI account status could not be parsed."),
    }
}

/// Cursor Origin. Upstream then names the account by its namespace, which
/// talia does not ask for.
pub(super) fn origin(ran: &Ran) -> Auth {
    let status: Option<Value> = serde_json::from_str(&ran.stdout).ok();
    let Some(authenticated) = status.as_ref().and_then(|s| s["authenticated"].as_bool()) else {
        return Auth::new("unknown");
    };
    let valid = status.is_some_and(|s| s["tokenValid"] != Value::Bool(false));
    if authenticated && valid {
        Auth::new("authenticated").host("origin.cursor.com")
    } else {
        Auth::new("unauthenticated").detail("Run `origin auth login` to sign in to Cursor Origin.")
    }
}

/// `GitCafe`, whose tool answers in one JSON form, also when it fails.
pub(super) fn gitcafe(ran: &Ran) -> Auth {
    const HOST: &str = "git.cafe";
    let read = |text: &str| -> Option<Value> {
        let value: Value = serde_json::from_str(text).ok()?;
        (value["schemaVersion"] == 1).then_some(value)
    };
    if ran.code == 0
        && let Some(value) = read(ran.stdout.trim())
        && value["data"]["host"].is_string()
        && let Some(username) = value["data"]["username"].as_str()
        && !username.trim().is_empty()
    {
        return Auth::new("authenticated").host(HOST).account(username);
    }
    let failure = [&ran.stderr, &ran.stdout].into_iter().find_map(|output| {
        std::iter::once(output.trim())
            .chain(output.lines().rev().map(str::trim))
            .find_map(|line| {
                let error = read(line)?.get("error")?.clone();
                let status = error.get("status")?;
                let code = error["code"].as_str()?.to_owned();
                let message = error["message"].as_str()?.to_owned();
                let refused = code == "AUTHENTICATION_REQUIRED" || status.as_i64() == Some(401);
                Some((refused, message))
            })
    });
    match failure {
        Some((refused, message)) => {
            let status = if refused {
                "unauthenticated"
            } else {
                "unknown"
            };
            Auth::new(status).host(HOST).detail(message)
        }
        None => Auth::new("unknown").host(HOST).detail(
            "GitCafe authentication status could not be read. Run `cafe auth login --host https://git.cafe/api`.",
        ),
    }
}

#[derive(Deserialize)]
struct GtAccount {
    host: String,
    user: String,
    active: bool,
    verified: Option<bool>,
    error: Option<String>,
}

const NO_DEFAULT_SERVER: &str = "Several gt servers are signed in and gt's default server has no \
     account. Choose one with `gt config set default_host <server-url>`.";

/// How many servers `gt` says it is signed in to.
pub(super) fn gitea_servers(ran: &Ran) -> usize {
    let accounts: Vec<GtAccount> = serde_json::from_str(&ran.stdout).unwrap_or_default();
    let servers: std::collections::HashSet<String> = accounts
        .iter()
        .map(|account| server_of(&account.host))
        .collect();
    servers.len()
}

/// `gtAuth`: with `default_host`, gt's default server's account, else the one
/// `gt` marks as active.
pub(super) fn gitea(ran: &Ran, default_host: Option<&str>) -> Auth {
    let Ok(accounts) = serde_json::from_str::<Vec<GtAccount>>(&ran.stdout) else {
        return Auth::new("unknown")
            .detail(first_safe_line(&ran.combined()).unwrap_or("Could not read gt's accounts."));
    };
    let chosen = match default_host {
        Some(default) => {
            let host = |entry: &GtAccount| entry.host.clone();
            let chosen = default_login(&accounts, default, host, |entry| entry.active);
            if chosen.is_none() && !accounts.is_empty() {
                return Auth::new("unknown").detail(NO_DEFAULT_SERVER);
            }
            chosen
        }
        None => accounts
            .iter()
            .find(|entry| entry.active && entry.verified == Some(true))
            .or_else(|| accounts.iter().find(|entry| entry.active))
            .or_else(|| accounts.first()),
    };
    let Some(account) = chosen else {
        return Auth::new("unauthenticated")
            .detail("Run `gt auth login` to authenticate a Forgejo or Gitea server.");
    };
    let status = if account.verified == Some(true) {
        "authenticated"
    } else if account
        .error
        .as_deref()
        .is_some_and(|error| error.starts_with("cannot reach"))
    {
        // `gt` prints this for a server that did not answer, never for a
        // refused token.
        "unknown"
    } else {
        "unauthenticated"
    };
    let host = url::Url::parse(&account.host).ok().and_then(|url| {
        let name = url.host_str()?.to_owned();
        Some(match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name,
        })
    });
    Auth::new(status)
        .account(&account.user)
        .host(host.as_deref().unwrap_or(&account.host))
        .detail(account.error.as_deref().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::{Ran, gitea, gitlab, safe_lines};

    fn ran(code: i32, stdout: &str) -> Ran {
        Ran {
            code,
            stdout: stdout.to_owned(),
            stderr: String::new(),
        }
    }

    #[test]
    fn no_line_about_a_token_is_repeated() {
        let text = "  - Token: abc\nToken scopes: repo\n token  scope: x\nTokens: kept\n";
        assert_eq!(safe_lines(text).collect::<Vec<_>>(), ["Tokens: kept"]);
    }

    #[test]
    fn a_gitlab_account_is_read_from_its_block() {
        let auth = gitlab(&ran(
            1,
            "gitlab.example.test\n  Logged in to it as octo (x)\n",
        ));
        assert_eq!(auth.status, "authenticated");
        assert_eq!(auth.account.as_deref(), Some("octo"));
        assert_eq!(auth.host.as_deref(), Some("gitlab.example.test"));
    }

    #[test]
    fn a_gitea_login_that_cannot_be_reached_is_not_refused() {
        let text = r#"[{"host":"https://git.example.test","user":"octo","active":true,
            "verified":false,"error":"cannot reach the server"}]"#;
        let auth = gitea(&ran(0, text), None);
        assert_eq!(auth.status, "unknown");
        assert_eq!(auth.host.as_deref(), Some("git.example.test"));
    }
}
