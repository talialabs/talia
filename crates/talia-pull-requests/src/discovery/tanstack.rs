//! TanStack Source in `server.discoverSourceControl` (upstream `makeDiscovery`
//! and `parseTanStackSourceAuthStatus`). `src` has no version command, so its
//! sign-in status is the only question it is asked; a saved token or
//! `SRC_TOKEN`, which `src` knows nothing of or puts first, is checked against
//! the API.

use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_kernel::{read_secret, secret_reference};

use super::probe::{Auth, Failure, Probed};
use super::{Discovery, Item, TANSTACK_HINT, TIMEOUT};
use crate::hosted::{Api, Forge, HostReason};
use crate::tanstack::{HOST, KIND};

const LOGIN: &str = "Run `src auth login --web --hostname source.tanstack.com` to sign the src CLI \
     in.";

struct Account {
    host: String,
    account: String,
    authenticated: bool,
    active: bool,
    error: Option<String>,
    /// Set when the login is `SRC_TOKEN`.
    variable: Option<String>,
}

/// `src auth status` speaks the text of `gh auth status`: a host line, then per
/// login a mark and indented `- key: value` lines, the last of a failed one its
/// reason.
fn accounts(text: &str) -> Vec<Account> {
    static HOST_LINE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)^([a-z0-9][a-z0-9.-]*(?::[0-9]+)?)$").ok());
    static ACCOUNT_LINE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:✓|X)\s+(Logged in|Failed to log in) to (\S+) (?:account (\S+)(?: \(([A-Z][A-Z0-9_]*)\))?|using token \(([A-Z][A-Z0-9_]*)\))",
        )
        .ok()
    });
    static ACTIVE_LINE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^\s*-\s+Active account:\s+(true|false)\s*$").ok());
    static DETAIL_LINE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^\s*-\s+(.+)$").ok());
    let (Some(host_line), Some(account_line), Some(active_line), Some(detail_line)) = (
        HOST_LINE.as_ref(),
        ACCOUNT_LINE.as_ref(),
        ACTIVE_LINE.as_ref(),
        DETAIL_LINE.as_ref(),
    ) else {
        return Vec::new();
    };
    let mut found: Vec<Account> = Vec::new();
    // The login the indented lines belong to.
    let mut open = false;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if host_line.is_match(talia_prims::js::trim(line)) && !line.starts_with(' ') {
            open = false;
            continue;
        }
        if let Some(login) = account_line.captures(line) {
            let group = |index| login.get(index).map(|group| group.as_str().to_owned());
            found.push(Account {
                host: group(2).unwrap_or_default().to_lowercase(),
                // A refused `SRC_TOKEN` names no account.
                account: group(3).unwrap_or_default(),
                authenticated: &login[1] == "Logged in",
                active: false,
                error: None,
                variable: group(4).or_else(|| group(5)),
            });
            open = true;
            continue;
        }
        let Some(current) = found.last_mut().filter(|_| open) else {
            continue;
        };
        if let Some(active) = active_line.captures(line) {
            current.active = &active[1] == "true";
            continue;
        }
        let detail = detail_line.captures(line).and_then(|found| found.get(1));
        let detail = detail.map(|detail| talia_prims::js::trim(detail.as_str()));
        if let Some(detail) = detail
            && !current.authenticated
            && !detail.starts_with("Token:")
            && !detail.starts_with("Git operations protocol:")
        {
            current.error = Some(detail.to_owned());
        }
    }
    found
}

fn listed(accounts: &[Account]) -> Option<Value> {
    let listed = accounts.iter().filter(|entry| !entry.account.is_empty());
    let listed = listed.map(|entry| {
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
    });
    let listed: Vec<Value> = listed.collect();
    (!accounts.is_empty()).then(|| Value::Array(listed))
}

/// The account a request would use: `SRC_TOKEN`, else the one picked in
/// Settings, else the active one.
fn effective<'a>(accounts: &'a [Account], choice: Option<&str>) -> Option<&'a Account> {
    let usable = || {
        let here = accounts.iter().filter(|entry| entry.host == HOST);
        here.filter(|entry| entry.authenticated)
    };
    usable()
        .find(|entry| entry.variable.is_some())
        .or_else(|| usable().find(|entry| Some(entry.account.as_str()) == choice))
        .or_else(|| usable().find(|entry| entry.active))
        .or_else(|| usable().next())
}

#[derive(Deserialize)]
struct User {
    username: String,
}

/// Who the saved token or `SRC_TOKEN` is for.
async fn viewer(api: &Api, saved: bool) -> Auth {
    let source = if saved {
        "the token saved in Settings"
    } else {
        "SRC_TOKEN"
    };
    let unchecked = |why: &str| {
        Auth::new("unknown").detail(format!("Could not check {source}: {why}"))
    };
    match api
        .request(Forge::TanStackSource, HOST, "GET", "/user", None)
        .await
    {
        Ok(body) => match serde_json::from_str::<User>(&body) {
            Ok(user) => Auth::new("authenticated")
                .account(user.username)
                .detail(if saved {
                    "Using the token saved in Settings; it overrides SRC_TOKEN and the src login."
                } else {
                    "Using SRC_TOKEN from the server environment; it overrides the account chosen \
                     in Settings."
                }),
            Err(_) => unchecked("TanStack Source returned an unreadable account."),
        },
        Err(error) if error.reason == HostReason::Unauthenticated => Auth::new("unauthenticated")
            .detail(if saved {
                "TanStack Source refused the token saved in Settings. Replace or remove it in \
                 Settings → Source control & issues."
            } else {
                "TanStack Source refused the token in SRC_TOKEN. Replace it, or unset it to use \
                 `src auth login`."
            }),
        Err(error) => unchecked(&error.detail),
    }
}

impl Discovery {
    pub(super) async fn tanstack(&self) -> Item {
        let item = |available: bool, auth: Auth, accounts: &[Account]| {
            let mut auth = auth;
            auth.accounts = listed(accounts);
            Item {
                kind: KIND,
                label: "TanStack Source",
                executable: Some("src"),
                probed: Probed {
                    available,
                    version: None,
                    install_hint: TANSTACK_HINT.to_owned(),
                    detail: None,
                },
                auth,
                app_sign_in: false,
            }
        };
        // An absent `src` is never spawned.
        let ran = match self.runner.found("src") {
            false => None,
            true => {
                let env = [("SRC_NO_TELEMETRY", "1")];
                let args = ["auth", "status"];
                let ran = self.runner.run("src", &args, &self.cwd, &env, TIMEOUT);
                Some(ran.await)
            }
        };
        let installed = !matches!(ran, None | Some(Err(Failure::Missing)));
        let ran = ran.and_then(Result::ok);
        let accounts = ran
            .as_ref()
            .map(|ran| accounts(&format!("{}\n{}", ran.stdout, ran.stderr)))
            .unwrap_or_default();
        let api = self.hosted.as_deref();
        let (settings, providers) = api
            .map(|api| api.logins.settings().host(KIND))
            .unwrap_or_default();
        if settings["hosts"][HOST]["enabled"] == Value::Bool(false) {
            let auth = Auth::new("unauthenticated").host(HOST).detail(
                "source.tanstack.com is turned off in Settings → Source control & issues.",
            );
            return item(installed, auth, &accounts);
        }
        if let Some(api) = api {
            let saved = &settings["tokens"][HOST];
            // A saved token may name a secret, which has to be readable.
            let mut referenced = false;
            if let Some(provider) = saved.get("provider").and_then(Value::as_str) {
                let secrets = api.logins.settings().secrets();
                let read = match secret_reference(saved) {
                    Some(reference) => read_secret(secrets.as_deref(), &reference).await.ok(),
                    None => None,
                };
                let Some(secret) = read else {
                    let label = providers[provider]["label"].as_str().map(str::trim);
                    let label = label.filter(|label| !label.is_empty()).unwrap_or(provider);
                    let auth = Auth::new("unauthenticated").host(HOST).detail(format!(
                        "Could not read the credential from the secret provider \"{label}\". \
                         Unlock or fix it in Settings, then try again."
                    ));
                    return item(true, auth, &accounts);
                };
                referenced = !secret.reveal().trim().is_empty();
            }
            let saved = referenced || saved.as_str().is_some_and(|token| !token.trim().is_empty());
            let set = |name| {
                let value = self.runner.variable(name)?.trim();
                (!value.is_empty()).then_some(value)
            };
            let configured = set("SRC_HOST").map(str::to_lowercase);
            let variable = configured.is_none_or(|configured| configured == HOST)
                && set("SRC_TOKEN").is_some();
            if saved || variable {
                return item(true, viewer(api, saved).await.host(HOST), &accounts);
            }
        }
        if !installed {
            return item(false, Auth::new("unknown").detail(TANSTACK_HINT), &accounts);
        }
        let choice = settings["hosts"][HOST]["account"].as_str();
        if let Some(chosen) = effective(&accounts, choice) {
            let auth = Auth::new("authenticated")
                .host(HOST)
                .account(&chosen.account);
            return item(true, auth, &accounts);
        }
        let failed = accounts.iter().find(|entry| entry.host == HOST);
        let status = if ran.is_some() {
            "unauthenticated"
        } else {
            "unknown"
        };
        let detail = failed.and_then(|entry| entry.error.as_deref());
        let auth = Auth::new(status)
            .host(HOST)
            .detail(detail.unwrap_or(LOGIN));
        item(true, auth, &accounts)
    }
}
