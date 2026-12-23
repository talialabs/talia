//! What discovery says of Forgejo and Gitea
//! (`ForgejoSourceControlProvider`'s `makeDiscovery`): `fj`'s default login
//! when there is one, else `gt`'s. Publishing asks the server shown here.

use std::path::{Path, PathBuf};

use super::probe::{Auth, Cli, Ran, Runner, TIMEOUT, describe};
use super::{AUTH, FORGEJO_HINT, Item, cli, parse, probed};
use crate::forgejo::{ForgejoCli, ForgejoError, Target, parsed};
use crate::forgejo_fj::{self, Keys};

const KIND: &str = "forgejo";
const LABEL: &str = "Forgejo / Gitea";
const NO_LOGIN: &str = "Authenticate this server with `fj --host <server-url> auth add-token`. For a server under a URL subpath, such as `https://example.com/forgejo`, use `gt auth login` instead.";

const GT_STATUS: &[&str] = &[
    "auth",
    "status",
    "--verify",
    "--json",
    "host,user,active,verified,error",
];

/// The `fj` login upstream takes as the default: the server of the folder's
/// `origin`, else the first one.
struct FjLogin {
    server: String,
    url: String,
}

fn default_fj(keys: &Keys, remote: &str) -> Option<FjLogin> {
    let origin = parsed(remote);
    let plain = remote.to_ascii_lowercase().starts_with("http://");
    let matched = origin.as_ref().and_then(|origin| {
        let found = match origin.ssh {
            true => keys.serving(&origin.host),
            false => keys.named(&origin.host, plain),
        };
        match found.as_slice() {
            [only] => Some((*only).to_owned()),
            _ => None,
        }
    });
    let server = matched.or_else(|| keys.servers().next().map(str::to_owned))?;
    // Plain HTTP only where the folder's own remote says so.
    let plain = plain
        && origin.is_some_and(|origin| {
            !origin.ssh && keys.named(&origin.host, true).contains(&&*server)
        });
    let scheme = if plain { "http" } else { "https" };
    let url = format!("{scheme}://{server}");
    Some(FjLogin { server, url })
}

/// Who `fj` is signed in as at `login`, as the server itself names them.
async fn fj_auth(
    runner: &Runner,
    forgejo: &ForgejoCli,
    fj: &Cli,
    home: &Path,
    login: Option<&FjLogin>,
) -> Auth {
    let args = match login {
        Some(login) => vec!["--host", &login.url, "whoami"],
        None => vec!["auth", "list"],
    };
    let ran = runner
        .run(fj.executable, &args, home, &[], fj.timeout)
        .await;
    let ran = match ran {
        Ok(ran) => ran,
        Err(failure) => {
            return Auth::new("unknown").detail(describe(&failure, AUTH, fj.executable, home));
        }
    };
    let signed_out = || Auth::new("unauthenticated").detail(NO_LOGIN);
    let Some(login) = login else {
        return signed_out();
    };
    if ran.code != 0 {
        return match ran.stderr.contains("error sending request for url") {
            true => Auth::new("unknown").host(&login.server).detail(format!(
                "Could not reach {} to verify the fj login.",
                login.url
            )),
            false => signed_out(),
        };
    }
    match fj_user(forgejo, home, login).await {
        Ok(user) => Auth::new("authenticated")
            .account(&user)
            .host(&login.server),
        Err(error) => Auth::new("unknown")
            .host(&login.server)
            .detail(error.to_string()),
    }
}

async fn fj_user(
    forgejo: &ForgejoCli,
    home: &Path,
    login: &FjLogin,
) -> Result<String, ForgejoError> {
    let target = Target::of_fj(&login.url, &login.server);
    let home = home.to_string_lossy();
    forgejo.signed_in_user(&home, &target).await
}

/// `gt`'s account: with several servers, the one of its default.
async fn gt_auth(runner: &Runner, gt: &Cli, cwd: &Path) -> Auth {
    let run = |args: &'static [&'static str]| runner.run(gt.executable, args, cwd, &[], TIMEOUT);
    let ran: Ran = match run(GT_STATUS).await {
        Ok(ran) => ran,
        Err(failure) => {
            return Auth::new("unknown").detail(describe(&failure, AUTH, gt.executable, cwd));
        }
    };
    if parse::gitea_servers(&ran) < 2 {
        return parse::gitea(&ran, None);
    }
    let default = match run(&["config", "get", "default_host"]).await {
        Ok(ran) if ran.code == 0 => ran.stdout.trim().to_owned(),
        _ => String::new(),
    };
    parse::gitea(&ran, Some(&default))
}

pub(super) async fn item(runner: &Runner, forgejo: &ForgejoCli, cwd: &Path) -> Item {
    let fj = cli("fj", &["version"], FORGEJO_HINT);
    let gt = Cli {
        rejected_version_means_missing: true,
        ..cli("gt", &["version"], FORGEJO_HINT)
    };
    // `fj` is asked from the home folder, where no repository picks a host.
    let home = runner
        .variable("HOME")
        .map_or_else(|| cwd.to_owned(), PathBuf::from);
    let origin = ["remote", "get-url", "origin"];
    let remote = match runner.run("git", &origin, cwd, &[], TIMEOUT).await {
        Ok(ran) if ran.code == 0 => ran.stdout.trim().to_owned(),
        _ => String::new(),
    };
    let keys = forgejo_fj::read_keys(forgejo.env()).await;
    // What an uninstalled `fj` left must not shut out `gt`.
    let unread = keys.is_err() && runner.found(fj.executable);
    let login = keys.ok().and_then(|keys| default_fj(&keys, &remote));
    let auth = async {
        match unread {
            true => Auth::new("unknown")
                .detail("Could not read fj authentication storage. Authenticate again with fj."),
            false => fj_auth(runner, forgejo, &fj, &home, login.as_ref()).await,
        }
    };
    let first = probed(runner, KIND, LABEL, &fj, &home, auth).await;
    if first.probed.available && (login.is_some() || unread) {
        return first;
    }
    let second = probed(runner, KIND, LABEL, &gt, cwd, gt_auth(runner, &gt, cwd)).await;
    let absent = !first.probed.available && first.probed.install_hint == FORGEJO_HINT;
    if second.probed.available || absent {
        second
    } else {
        first
    }
}

/// The host of the account discovery reports, signed in or not.
pub(crate) async fn forgejo_account_host(
    forgejo: &ForgejoCli,
    clock: std::sync::Arc<dyn talia_prims::Clock>,
    cwd: &Path,
) -> Option<String> {
    let env = forgejo.env().iter();
    let env = env.map(|(name, value)| (name.into(), value.into()));
    let runner = Runner {
        env: env.collect(),
        clock,
    };
    item(&runner, forgejo, cwd).await.auth.host
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;

    use serde_json::{Value, json};
    use talia_prims::SystemClock;

    use super::{Runner, item};
    use crate::forgejo::ForgejoCli;

    fn program(home: &Path, name: &str, script: &str) {
        let path = home.join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The programs, keys and checkout of one set-up, answering as they did
    /// when upstream was recorded.
    fn set_up(home: &Path, case: &Value) {
        let git = |args: &[&str]| {
            let done = Command::new("git").arg("-C").arg(home).args(args).output();
            assert!(done.unwrap().status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        if let Some(remote) = case["remote"].as_str() {
            git(&["remote", "add", "origin", remote]);
        }
        if let Some(keys) = case.get("fj") {
            // `fj` keeps its accounts elsewhere on a Mac.
            let folder = home.join(if cfg!(target_os = "macos") {
                "Library/Application Support/forgejo-cli.forgejo-cli"
            } else {
                ".local/share/forgejo-cli"
            });
            std::fs::create_dir_all(&folder).unwrap();
            let text = keys
                .as_str()
                .map_or_else(|| keys.to_string(), str::to_owned);
            std::fs::write(folder.join("keys.json"), text).unwrap();
            let whoami = if case["unreachable"] == true {
                "echo 'Error: error sending request for url (x)' >&2; exit 1"
            } else if case["refused"] == true {
                "echo 'Error: 401' >&2; exit 1"
            } else {
                "echo 'signed in'"
            };
            program(
                home,
                "fj",
                &format!(
                    "#!/bin/sh\ncase \"$*\" in\nversion) echo 'fj 2.0.0';;\n'auth list') echo 'No logins.';;\n*) {whoami};;\nesac\n"
                ),
            );
        }
        if let Some(accounts) = case.get("gt") {
            std::fs::write(home.join("accounts"), accounts.to_string()).unwrap();
            let default = case["defaultHost"].as_str().unwrap_or_default();
            let slow = match case["slow"] == true {
                true => {
                    "case \"$*\" in *--verify*) echo 'context deadline exceeded' >&2; exit 1;; esac"
                }
                false => "",
            };
            program(
                home,
                "gt",
                &format!(
                    "#!/bin/sh\n{slow}\ncase \"$1\" in\nversion) echo 'gt 2.0.0';;\nconfig) echo '{default}';;\nauth) cat \"$(dirname \"$0\")/accounts\";;\nesac\n"
                ),
            );
        }
    }

    /// Answers `/api/v1/user` for `fj`'s account on a plain HTTP server.
    async fn server() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let answer =
            axum::Router::new().fallback(|| async { axum::Json(json!({ "login": "octo" })) });
        tokio::spawn(async move { axum::serve(listener, answer).await });
        address
    }

    /// What discovery shows, and which server publishing then asks, for each
    /// set-up of `fj` and `gt` (`record.sh choose_forgejo`).
    #[tokio::test]
    async fn the_server_shown_and_asked_are_upstreams() {
        let recorded = include_str!("../../tests/upstream/expected/choose_forgejo.json");
        let address = server().await;
        let count = serde_json::from_str::<Vec<Value>>(recorded).unwrap().len();
        for at in 0..count {
            let mut cases: Vec<Value> = serde_json::from_str(recorded).unwrap();
            let mut case = cases.swap_remove(at);
            // Where `fj`'s server is asked over plain HTTP, one that answers
            // stands for it.
            let served = case.get("fj").is_some() && case.get("remote").is_some();
            if served {
                let text = case.to_string().replace("a.example.test", &address);
                case = serde_json::from_str(&text).unwrap();
            }
            let name = case["name"].as_str().unwrap().to_owned();
            let folder = tempfile::tempdir().unwrap();
            let home = folder.path();
            set_up(home, &case);
            let path = format!("{}:/usr/bin:/bin", home.display());
            let env = HashMap::from([
                ("PATH".to_owned(), path),
                ("HOME".to_owned(), home.to_string_lossy().into_owned()),
            ]);
            let clock = Arc::new(SystemClock::new());
            let runner = Runner {
                env: env.iter().map(|(k, v)| (k.into(), v.into())).collect(),
                clock: clock.clone(),
            };
            let forgejo = ForgejoCli::new(env, clock);
            let shown = item(&runner, &forgejo, home).await;

            let theirs = &case["discovery"];
            assert_eq!(
                shown.probed.available,
                theirs["status"] == "available",
                "{name}"
            );
            let host = shown.auth.host.as_deref();
            assert_eq!(host, theirs["host"].as_str(), "{name}");
            // Without a remote, `fj`'s server is asked over HTTPS, which the
            // stand-in does not speak.
            if case.get("fj").is_none() || served {
                assert_eq!(
                    shown.auth.status,
                    theirs["auth"].as_str().unwrap(),
                    "{name}"
                );
                let account = shown.auth.account.as_deref();
                assert_eq!(account, theirs["account"].as_str(), "{name}");
                let detail = shown.auth.detail.as_deref();
                assert_eq!(detail, theirs["detail"].as_str(), "{name}");
            }

            let cwd = home.to_string_lossy().into_owned();
            for one in case["asked"].as_array().unwrap() {
                let asked = one["repository"].as_str().unwrap();
                // A name alone needs the account's, which `fj`'s server says
                // over HTTPS; the server chosen is the same with an owner.
                let asked = match case.get("fj").is_some() && !asked.contains('/') {
                    true => format!("octo/{asked}"),
                    false => asked.to_owned(),
                };
                let ours = forgejo.named_target(&cwd, &asked).await;
                let ours = ours.ok().map(|target| target.base_url);
                let theirs = one["target"]["baseUrl"].as_str();
                // Plain HTTP or not, a repository is made over HTTPS by both.
                let theirs = theirs.map(|url| url.trim_end_matches('/'));
                assert_eq!(ours.as_deref(), theirs, "{name}: {asked}");
            }
        }
    }
}
