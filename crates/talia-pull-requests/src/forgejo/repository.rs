//! The repository somebody names by hand, with no checkout to say where it is
//! (`ForgejoCli.resolveRepository` without a host, and the clone URLs of
//! `ForgejoSourceControlProvider`), and the one that publishing makes there
//! (its `createRepository`).

use serde_json::json;
use url::Url;

use super::{Account, ForgejoCli, ForgejoError, Keys, Login, Reach, Target, repository_path};
use crate::forgejo_act::turned_down;
use crate::forgejo_fj;
use crate::hosted::Urls;
use crate::remote;

const NO_DEFAULT: &str = "Several Gitea servers are signed in and gt's default instance does not \
     name one. Set it with `gt config set default_host <server-url>`, or enter the repository's \
     full server URL.";

/// Why no repository can be told of.
pub(crate) enum Unpublished {
    /// Nothing was made.
    Refused,
    /// The server that would be asked is not the one the reader was shown.
    Elsewhere,
    /// The server, named here, may have made it.
    Unsure(String),
}

/// A URL's host, with its port when it names one.
fn authority(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?.to_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// A repository URL, over HTTP or SSH (`parseForgejoRemote`).
pub(crate) struct Remote {
    pub(crate) host: String,
    pub(crate) ssh: bool,
    path: String,
}

/// A server's address as `gt` lists and configures it, to compare.
pub(crate) fn server_of(url: &str) -> String {
    url.trim_end_matches('/').to_lowercase()
}

/// `defaultGtLogin`: the account to take on `default`, or on the only server
/// there is; the active one first. `None` where several servers are left.
pub(crate) fn default_login<'a, T>(
    logins: &'a [T],
    default: &str,
    url: impl Fn(&T) -> String,
    active: impl Fn(&T) -> bool,
) -> Option<&'a T> {
    let default = server_of(default);
    let on: Vec<&T> = logins
        .iter()
        .filter(|login| server_of(&url(login)) == default)
        .collect();
    let candidates = match on.is_empty() {
        true => logins.iter().collect(),
        false => on,
    };
    let first = *candidates.first()?;
    let server = server_of(&url(first));
    if candidates
        .iter()
        .any(|login| server_of(&url(login)) != server)
    {
        return None;
    }
    candidates
        .iter()
        .copied()
        .find(|login| active(login))
        .or(Some(first))
}

pub(crate) fn parsed(value: &str) -> Option<Remote> {
    let lower = value.to_ascii_lowercase();
    let spelled = ["http://", "https://", "ssh://"];
    if spelled.iter().any(|scheme| lower.starts_with(scheme)) {
        let url = Url::parse(value).ok()?;
        let host = url.host_str()?.to_lowercase();
        let ssh = url.scheme() == "ssh";
        // An SSH port says nothing about where the server's web side is.
        let host = match url.port() {
            Some(port) if !ssh => format!("{host}:{port}"),
            _ => host,
        };
        let path = url.path().trim_matches('/');
        return Some(Remote {
            host,
            ssh,
            path: path.strip_suffix(".git").unwrap_or(path).to_owned(),
        });
    }
    // `[user@]host:path`
    let (authority, path) = value.split_once(':')?;
    let host = authority
        .split_once('@')
        .map_or(authority, |(_, host)| host);
    let fits = |part: &str| !part.is_empty() && !part.contains('/');
    if !fits(host) || authority.starts_with('@') || path.is_empty() || path.starts_with('/') {
        return None;
    }
    Some(Remote {
        host: host.to_lowercase(),
        ssh: true,
        path: path.strip_suffix(".git").unwrap_or(path).to_owned(),
    })
}

/// A path without the page of a pull request and `.git`.
fn named(path: &str) -> &str {
    let pull = path.match_indices("/pulls/").find(|(at, found)| {
        path[at + found.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    });
    let path = pull.map_or(path, |(at, _)| &path[..at]);
    path.strip_suffix(".git").unwrap_or(path)
}

impl ForgejoCli {
    /// Where the repository `asked` for is cloned from. A failure comes with
    /// the repository's name, when one was made out.
    pub(crate) async fn looked_up(
        &self,
        cwd: &str,
        asked: &str,
    ) -> Result<Urls, (ForgejoError, String)> {
        let unnamed = |error| (error, String::new());
        let target = self.named_target(cwd, asked).await.map_err(unnamed)?;
        let name = target.repository.strip_prefix("repos/").unwrap_or_default();
        let name = talia_prims::js::decode_uri_component(name).unwrap_or_default();
        let failed = |error| (error, name.clone());
        let reply = self
            .api(cwd, &target, "GET", &target.repository, None)
            .await
            .map_err(failed)?;
        let found = reply.json().map_err(failed)?;
        let text = |key: &str| {
            let text = found[key].as_str();
            text.map(str::to_owned)
                .ok_or_else(|| failed(ForgejoError::unreadable()))
        };
        Ok(Urls {
            name_with_owner: text("full_name")?,
            url: text("clone_url")?,
            ssh_url: text("ssh_url")?,
        })
    }

    /// A new repository, empty. `shown` is the host of the account the reader
    /// was shown: a name alone says no server, so it goes to that one, and
    /// with none shown only where there is no other it could be. Upstream does
    /// not look.
    pub(crate) async fn create_repository(
        &self,
        cwd: &str,
        asked: &str,
        private: bool,
        shown: Option<&str>,
    ) -> Result<Urls, Unpublished> {
        let refused = |_: ForgejoError| Unpublished::Refused;
        let target = self.named_target(cwd, asked).await.map_err(refused)?;
        let host = authority(&target.base_url).ok_or(Unpublished::Refused)?;
        let meant = parsed(asked).is_some()
            || match shown {
                Some(shown) => authority(&format!("https://{shown}")).as_ref() == Some(&host),
                // Nothing was shown, which is unclear only between servers.
                None => {
                    matches!(target.account, Account::Fj { .. })
                        || one_server(&self.logins(cwd).await.map_err(refused)?)
                }
            };
        if !meant {
            return Err(Unpublished::Elsewhere);
        }
        let path = target.repository.strip_prefix("repos/");
        let path = path.and_then(|path| talia_prims::js::decode_uri_component(path).ok());
        let (owner, name) = path
            .as_deref()
            .and_then(|path| path.split_once('/'))
            .ok_or(Unpublished::Refused)?;
        let login = self.signed_in_user(cwd, &target).await;
        let login = login.map_err(refused)?;
        let path = match owner.to_lowercase() == login.to_lowercase() {
            true => "user/repos".to_owned(),
            false => format!("orgs/{}/repos", remote::encode_component(owner)),
        };
        let body = json!({ "name": name, "private": private, "auto_init": false });
        let unsure = || Unpublished::Unsure(host.clone());
        let reply = self.api(cwd, &target, "POST", &path, Some(&body)).await;
        let reply = reply.map_err(|error| match turned_down(&error) {
            true => Unpublished::Refused,
            false => unsure(),
        })?;
        let made = reply.json().map_err(|_| unsure())?;
        let text = |key: &str| {
            let text = made[key].as_str().map(str::trim);
            let text = text.filter(|text| !text.is_empty());
            text.map(str::to_owned).ok_or_else(unsure)
        };
        Ok(Urls {
            name_with_owner: text("full_name")?,
            url: text("clone_url")?,
            ssh_url: text("ssh_url")?,
        })
    }

    /// The account and the repository a name or a URL means.
    pub(crate) async fn named_target(
        &self,
        cwd: &str,
        asked: &str,
    ) -> Result<Target, ForgejoError> {
        if let Some(remote) = parsed(asked) {
            // A token is not sent in the clear on the word of a typed address.
            let reach = match remote.ssh {
                true => Reach::Ssh,
                false => Reach::Web { plain: false },
            };
            return self
                .target_over(cwd, &remote.host, named(&remote.path), reach)
                .await;
        }
        let target = match self.only_fj(cwd).await? {
            Some(target) => target,
            None => self.default_gt(cwd).await?,
        };
        // An instance below a path is not part of the repository's name.
        let base = Url::parse(&target.base_url).ok();
        let base = base.as_ref().map_or("", |url| url.path().trim_matches('/'));
        let below = !base.is_empty() && asked.split('/').count() > 2;
        let path = below
            .then(|| asked.strip_prefix(base)?.strip_prefix('/'))
            .flatten()
            .unwrap_or(asked);
        let name = named(path);
        let name = match name.contains('/') {
            true => name.to_owned(),
            // A name of its own is one of the account's repositories.
            false => format!("{}/{name}", self.account_name(cwd, &target).await?),
        };
        if name.contains(char::is_whitespace) {
            return Err(ForgejoError::failed(
                "Forgejo repository names hold no space.",
            ));
        }
        Ok(Target {
            repository: repository_path(&name)?,
            ..target
        })
    }

    async fn account_name(&self, cwd: &str, target: &Target) -> Result<String, ForgejoError> {
        match &target.account {
            Account::Gt { user } => Ok(user.clone()),
            Account::Fj { .. } => self.signed_in_user(cwd, target).await,
        }
    }

    /// `fj`'s one server, when `fj` is there and signed in to just one.
    async fn only_fj(&self, cwd: &str) -> Result<Option<Target>, ForgejoError> {
        let keys = match forgejo_fj::read_keys(&self.env).await {
            Ok(keys) => keys,
            // What an uninstalled `fj` left must not shut out `gt`.
            Err(error) => match self.has_fj(cwd).await? {
                true => return Err(error),
                false => Keys::default(),
            },
        };
        let servers: Vec<&str> = keys.servers().collect();
        let server = match servers.as_slice() {
            [] => return Ok(None),
            [only] => (*only).to_owned(),
            _ => {
                if self.has_fj(cwd).await? {
                    return Err(ForgejoError::Unauthenticated(
                        "Multiple fj logins match this repository. Specify its full server URL."
                            .to_owned(),
                    ));
                }
                return Ok(None);
            }
        };
        let base_url = format!("https://{server}");
        match self.fj_token(cwd, &base_url, &server).await {
            Ok(_) => Ok(Some(Target {
                base_url,
                account: Account::Fj { host: server },
                repository: String::new(),
            })),
            Err(ForgejoError::Missing) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `gt`'s account on its one server, else on its default one.
    async fn default_gt(&self, cwd: &str) -> Result<Target, ForgejoError> {
        let logins = self.logins(cwd).await?;
        if logins.is_empty() {
            return Err(ForgejoError::NoLogin);
        }
        let mut default = String::new();
        if !one_server(&logins) {
            let args = ["config", "get", "default_host"];
            let ran = self.run("gt", cwd, &args, None).await?;
            if ran.status == Some(0) {
                default = String::from_utf8_lossy(&ran.stdout).trim().to_owned();
            }
        }
        let url = |login: &Login| login.url.clone();
        let login = default_login(&logins, &default, url, |login| login.active)
            .ok_or_else(|| ForgejoError::Unauthenticated(NO_DEFAULT.to_owned()))?;
        Ok(Target {
            base_url: login.url.clone(),
            account: Account::Gt {
                user: login.user.clone(),
            },
            repository: String::new(),
        })
    }

    /// Who the server says the account of `target` is (`getAccount`).
    pub(crate) async fn signed_in_user(
        &self,
        cwd: &str,
        target: &Target,
    ) -> Result<String, ForgejoError> {
        let reply = self.api(cwd, target, "GET", "user", None).await?;
        let user = reply.json()?;
        let login = user["login"].as_str().map(str::trim);
        login
            .filter(|login| !login.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| ForgejoError::failed("Forgejo returned an invalid account response."))
    }
}

fn one_server(logins: &[Login]) -> bool {
    let first = logins.first().map(|login| server_of(&login.url));
    logins
        .iter()
        .all(|login| Some(server_of(&login.url)) == first)
}

impl Target {
    /// `fj`'s account on `host`, with no repository named yet.
    pub(crate) fn of_fj(base_url: &str, host: &str) -> Self {
        Self {
            base_url: base_url.to_owned(),
            account: Account::Fj {
                host: host.to_owned(),
            },
            repository: String::new(),
        }
    }
}
