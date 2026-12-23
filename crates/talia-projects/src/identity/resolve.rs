//! Which repository a folder belongs to, asked of git
//! (`project/RepositoryIdentityResolver.ts`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::RepositoryIdentity;
use tokio::process::Command;
use tokio::sync::Semaphore;

use super::remote;

/// How many git processes run at once.
const PROCESSES: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(60);
/// `ssh -G` reads files only, and a turn waits for it.
const SSH_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIG_PATTERN: &str = r"^(remote\..*\.(url|gh-resolved)|include(if\..*)?\.path)$";

/// Variables that would point git somewhere other than the folder asked about.
const REPOSITORY_SELECTORS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// Git did not answer, so the repository is unknown, not missing.
#[derive(Debug, thiserror::Error)]
#[error("Git did not answer while reading the repository identity.")]
pub(crate) struct Unavailable;

struct Output {
    ok: bool,
    stdout: String,
}

pub(crate) struct Resolver {
    env: BTreeMap<OsString, OsString>,
    processes: Semaphore,
}

/// The repository's folder, and whether it has no working tree.
struct Root {
    path: String,
    bare: bool,
}

impl Resolver {
    /// `env` is what git and ssh run with.
    pub(crate) fn new(mut env: BTreeMap<OsString, OsString>) -> Self {
        for name in REPOSITORY_SELECTORS {
            env.remove(&OsString::from(name));
        }
        Self {
            env,
            processes: Semaphore::new(PROCESSES),
        }
    }

    async fn run(&self, program: &str, args: &[&str]) -> Result<Output, Unavailable> {
        let _permit = self.processes.acquire().await.map_err(|_| Unavailable)?;
        let child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(&self.env)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let limit = if program == "ssh" {
            SSH_TIMEOUT
        } else {
            TIMEOUT
        };
        let output = tokio::time::timeout(limit, child)
            .await
            .map_err(|_| Unavailable)?
            .map_err(|_| Unavailable)?;
        Ok(Output {
            ok: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        })
    }

    async fn git(&self, folder: &str, args: &[&str]) -> Result<Output, Unavailable> {
        let mut all = vec!["-c", "safe.bareRepository=explicit", "-C", folder];
        all.extend_from_slice(args);
        self.run("git", &all).await
    }

    async fn root(&self, cwd: &str) -> Result<Option<Root>, Unavailable> {
        match tokio::fs::metadata(cwd).await {
            Ok(found) if !found.is_dir() => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(_) | Err(_) => {}
        }
        let top = self.git(cwd, &["rev-parse", "--show-toplevel"]).await?;
        if top.ok {
            let path = top.stdout.strip_suffix('\n').unwrap_or(&top.stdout);
            return Ok((!path.is_empty()).then(|| Root {
                path: path.to_owned(),
                bare: false,
            }));
        }
        // A bare repository has to be named to be read.
        for (git_dir, entry) in [(".", "HEAD"), (".git", ".git")] {
            // A symlink counts even when its target is missing.
            let path: PathBuf = Path::new(cwd).join(entry);
            if tokio::fs::symlink_metadata(&path).await.is_err() {
                continue;
            }
            let git_dir = format!("--git-dir={git_dir}");
            let asked = [
                git_dir.as_str(),
                "rev-parse",
                "--is-bare-repository",
                "--absolute-git-dir",
            ];
            let found = self.git(cwd, &asked).await?;
            if !found.ok {
                continue;
            }
            let (bare, path) = found.stdout.split_once('\n').unwrap_or_default();
            let path = path.strip_suffix('\n').unwrap_or(path);
            // A checkout's `.git` holds remotes but is no project root.
            return Ok((bare == "true" && !path.is_empty()).then(|| Root {
                path: path.to_owned(),
                bare: true,
            }));
        }
        Ok(None)
    }

    /// A host that `~/.ssh/config` calls by another name is keyed by the
    /// forge it points at. `ssh -G` opens no connection.
    async fn ssh_resolved(&self, url: &str) -> String {
        let Some((scheme, user, host, rest)) = ssh_parts(url) else {
            return url.to_owned();
        };
        if remote::is_public_host(host) {
            return url.to_owned();
        }
        let target = format!("{user}{host}");
        let Ok(found) = self.run("ssh", &["-G", &target]).await else {
            return url.to_owned();
        };
        let name = found
            .stdout
            .split('\n')
            .find_map(|line| line.strip_prefix("hostname "))
            .map(|name| name.trim().to_lowercase());
        match name {
            Some(name)
                if found.ok
                    && is_host_name(&name)
                    && name != host.to_lowercase()
                    && (!host.contains('.') || remote::is_public_host(&name)) =>
            {
                format!("{scheme}{user}{name}{rest}")
            }
            _ => url.to_owned(),
        }
    }

    /// `git config --get-regexp` of the remotes; empty where no key matches.
    async fn config(&self, root: &Root, bare: &[&str]) -> String {
        let mut args = bare.to_vec();
        args.extend(["config", "--get-regexp", CONFIG_PATTERN]);
        match self.git(&root.path, &args).await {
            Ok(found) if found.ok => found.stdout,
            _ => String::new(),
        }
    }

    /// From 2.46 an empty URL clears the ones configured before it.
    async fn empty_clears(&self, root: &Root, config: &str) -> bool {
        let empty = config.split('\n').any(|line| {
            line.strip_suffix(' ')
                .unwrap_or(line)
                .strip_prefix("remote.")
                .is_some_and(|name| name.ends_with(".url") && !name.contains(' '))
        });
        if !empty {
            return false;
        }
        let Ok(found) = self.git(&root.path, &["version"]).await else {
            return false;
        };
        let mut numbers = found
            .stdout
            .split_whitespace()
            .nth(2)
            .unwrap_or_default()
            .split('.')
            .map(|number| number.parse::<u32>().unwrap_or(0));
        (numbers.next(), numbers.next()) >= (Some(2), Some(46))
    }

    /// The repository of `cwd`; `None` when it has none with a remote.
    pub(crate) async fn resolve(
        &self,
        cwd: &str,
    ) -> Result<Option<RepositoryIdentity>, Unavailable> {
        let Some(root) = self.root(cwd).await? else {
            return Ok(None);
        };
        let bare: &[&str] = if root.bare { &["--git-dir=."] } else { &[] };
        let mut listing = bare.to_vec();
        listing.extend(["remote", "-v"]);
        let (listed, config) =
            tokio::join!(self.git(&root.path, &listing), self.config(&root, bare));
        let listed = listed?;
        if !listed.ok {
            return Ok(None);
        }
        let clears = self.empty_clears(&root, &config).await;
        let configured = remote::configured_urls(&config, clears);
        let remotes = remote::fetch_urls(&listed.stdout, &configured);
        let Some((name, url)) = remote::primary(&remotes, &config) else {
            return Ok(None);
        };
        let origin = remotes.get("origin").map(String::as_str);
        let key_url = self.ssh_resolved(url).await;
        let origin_key_url = match origin {
            Some(origin) if origin != url => Some(self.ssh_resolved(origin).await),
            _ => None,
        };
        let origin_key_url = origin_key_url.as_deref().unwrap_or(&key_url);
        Ok(identity(Parts {
            name,
            url,
            key: remote::key(&key_url),
            origin: origin.map(|url| (url, remote::key(origin_key_url))),
            root: &root.path,
        }))
    }
}

/// `SSH_REMOTE`: the scheme, `user@`, host and the rest.
fn ssh_parts(url: &str) -> Option<(&str, &str, &str, &str)> {
    if !remote::is_ssh(url) {
        return None;
    }
    let url = url.trim();
    let scheme = if url.starts_with("ssh://") { 6 } else { 0 };
    let (scheme, rest) = url.split_at(scheme);
    // A leading `-` on the user or host would be read by ssh as an option.
    let at = rest
        .find(['@', '/', ':'])
        .filter(|at| rest[*at..].starts_with('@'));
    let user = at.map_or(0, |at| at + 1);
    let (user, rest) = rest.split_at(user);
    if user.starts_with('-') {
        return None;
    }
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "._-".contains(c)))?;
    let (host, rest) = rest.split_at(end);
    let good =
        host.starts_with(|c: char| c.is_ascii_alphanumeric()) && rest.starts_with([':', '/']);
    good.then_some((scheme, user, host, rest))
}

/// A host name, not an address.
fn is_host_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-".contains(c);
    name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(plain)
        && !name.chars().all(|c| c.is_ascii_digit() || c == '.')
}

struct Parts<'a> {
    name: &'a str,
    url: &'a str,
    key: String,
    /// `origin`'s URL and key.
    origin: Option<(&'a str, String)>,
    root: &'a str,
}

/// `buildRepositoryIdentity`. `None` where the parts make no identity the
/// wire can carry.
fn identity(parts: Parts<'_>) -> Option<RepositoryIdentity> {
    let path = remote::display_path(&parts.key, parts.url);
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut found = Map::new();
    let mut set = |key: &str, value: Value| {
        found.insert(key.to_owned(), value);
    };
    set("canonicalKey", json!(parts.key));
    set(
        "locator",
        json!({ "source": "git-remote", "remoteName": parts.name, "remoteUrl": parts.url }),
    );
    set("rootPath", json!(parts.root));
    if !path.is_empty() {
        set("displayName", json!(path));
    }
    if let Some(info) = talia_vcs::recognize_remote(parts.url) {
        set("provider", serde_json::to_value(info.kind).ok()?);
    }
    if let Some(owner) = segments.first() {
        set("owner", json!(owner));
    }
    if let Some(name) = segments.last() {
        set("name", json!(name));
    }
    if let Some((url, key)) = parts.origin.filter(|(_, key)| *key != parts.key) {
        let path = remote::display_path(&key, url);
        let mut origin = json!({ "canonicalKey": key, "remoteUrl": url });
        if !path.is_empty() {
            origin["displayName"] = json!(path);
        }
        set("origin", origin);
    }
    serde_json::from_value(Value::Object(found))
        .inspect_err(|error| tracing::warn!(%error, "a repository identity could not be built"))
        .ok()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command as Process;

    use anyhow::{Result, ensure};

    use super::*;

    /// The repositories of `upstream/identity.mjs`, against what upstream's
    /// resolver said of them.
    #[tokio::test]
    async fn identities_are_upstreams() -> Result<()> {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/identity.json"))?;
        let scratch = tempfile::tempdir()?;
        let base = scratch.path().canonicalize()?;
        let (home, tools) = (base.join("home"), base.join("tools"));
        std::fs::create_dir(&home)?;
        std::fs::create_dir(&tools)?;
        // ssh would read the config of whoever runs the tests.
        let ssh = tools.join("ssh");
        std::fs::write(&ssh, recorded["ssh"].as_str().unwrap_or_default())?;
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))?;
        let mut path = tools.into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let env: BTreeMap<OsString, OsString> = [
            ("PATH", path),
            ("HOME", home.into_os_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect();
        let resolver = Resolver::new(env.clone());
        for (index, case) in recorded["cases"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let name = case["name"].as_str().unwrap_or_default();
            let root = base.join(format!("case-{index}"));
            let below = root.join(case["below"].as_str().unwrap_or_default());
            std::fs::create_dir_all(&below)?;
            for command in case["setup"].as_array().into_iter().flatten() {
                let args: Vec<&str> = command
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let mut git = Process::new("git");
                git.args(&args).current_dir(&root).env_clear().envs(&env);
                ensure!(git.output()?.status.success(), "{name}: git {args:?}");
            }
            let found = resolver.resolve(&below.to_string_lossy()).await?;
            let found = serde_json::to_string(&found)?.replace(&*root.to_string_lossy(), "{root}");
            let found: Value = serde_json::from_str(&found)?;
            assert_eq!(found, case["identity"], "{name}");
        }
        Ok(())
    }
}
