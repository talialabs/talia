//! `server.discoverSourceControl`: the version control tools and the hosting
//! providers of this machine, and whether they are signed in. Upstream
//! `SourceControlDiscovery.ts` and each provider's discovery.

mod claim;
mod forgejo;
mod parse;
mod probe;

pub use claim::Claims;
pub(crate) use forgejo::forgejo_account_host;
pub(crate) use parse::gitlab_hosts;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::Clock;

use self::probe::{Auth, Cli, Probed, Ran, Runner, TIMEOUT, describe, option};
use crate::forgejo::ForgejoCli;
use crate::github::{APP_NAME, Context, GitHub, GitHubError, HostSettings, RestRequest, Transport};
use crate::hosted::{Asked, Configured, OriginCli, bitbucket_user};
use talia_kernel::{SecretReader, read_secret, secret_reference};

/// How long a provider with no program may take to say who it is.
const API_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// The account the Bitbucket token is for, asked of the API: an API token's
/// email address is not the name of a workspace.
async fn bitbucket_auth(
    settings: &Value,
    env: &HashMap<String, String>,
    secrets: Option<&dyn SecretReader>,
    http: &Transport,
) -> Auth {
    let asked = bitbucket_user(settings, env, secrets, http).await;
    let auth = match asked {
        Asked::User(name) => Auth::new("authenticated").account(name.as_deref().unwrap_or_default()),
        Asked::Not(Configured::Unreadable(provider)) => Auth::new("unauthenticated").detail(format!(
            "Could not read the credential from the secret provider \"{provider}\". Unlock or fix it in Settings, then try again."
        )),
        Asked::Not(Configured::Access) => {
            Auth::new("unknown").detail("An access token is configured.")
        }
        Asked::Not(Configured::Api(email)) => Auth::new("unknown")
            .account(email.as_str())
            .detail("An API token is configured."),
        Asked::Not(Configured::Nothing) => Auth::new("unauthenticated").detail(
            "Add a Bitbucket token in Settings → Source control & issues, or set the T3CODE_BITBUCKET_* environment variables on the server.",
        ),
    };
    auth.host("bitbucket.org")
}

/// The hosting providers, in upstream's order.
pub struct Discovery {
    github: GitHub,
    settings: Arc<dyn HostSettings>,
    runner: Runner,
    cwd: PathBuf,
    /// Stands in for Cursor Origin's API.
    origin_api: Option<String>,
}

const AUTH: &str = "source-control.discovery.auth";

/// One provider as the list shows it.
struct Item {
    kind: &'static str,
    label: &'static str,
    executable: Option<&'static str>,
    probed: Probed,
    auth: Auth,
    /// This server can sign in to the host with a code.
    app_sign_in: bool,
}

impl Item {
    fn wire(&self) -> Value {
        let mut item = json!({
            "kind": self.kind,
            "label": self.label,
            "status": if self.probed.available { "available" } else { "missing" },
            "version": option(self.probed.version.as_deref()),
            "installHint": self.probed.install_hint,
            "detail": option(self.probed.detail.as_deref()),
            "auth": self.auth.wire(),
        });
        if let Some(executable) = self.executable {
            item["executable"] = json!(executable);
        }
        if self.app_sign_in {
            item["appSignIn"] = json!(true);
        }
        item
    }

    /// A tool that cannot be used: what is left to say is how to get it.
    fn missing(kind: &'static str, label: &'static str, cli: &Cli, probed: Probed) -> Self {
        let auth = Auth::new("unknown").detail(&probed.install_hint);
        Self {
            kind,
            label,
            executable: Some(cli.executable),
            probed,
            auth,
            app_sign_in: false,
        }
    }
}

/// A provider asked through its command-line tool.
struct Provider {
    kind: &'static str,
    label: &'static str,
    cli: Cli,
    auth_args: &'static [&'static str],
    parse: fn(&Ran) -> Auth,
}

const fn cli(
    executable: &'static str,
    version_args: &'static [&'static str],
    install_hint: &'static str,
) -> Cli {
    Cli {
        executable,
        version_args,
        install_hint,
        rejected_version_means_missing: false,
        timeout: TIMEOUT,
    }
}

const ORIGIN: Provider = Provider {
    kind: "cursor-origin",
    label: "Cursor Origin",
    cli: cli(
        "origin",
        &["--version"],
        "Install the Origin CLI with `curl -fsSL https://downloads.cursor.com/origin/install.sh | sh`, then run `origin auth login`.",
    ),
    auth_args: &["auth", "status", "--json"],
    parse: parse::origin,
};

const GITLAB: Provider = Provider {
    kind: "gitlab",
    label: "GitLab",
    cli: cli(
        "glab",
        &["--version"],
        "Install the GitLab command-line tool (`glab`) from https://gitlab.com/gitlab-org/cli or your package manager (for example `brew install glab`).",
    ),
    auth_args: &["auth", "status"],
    parse: parse::gitlab,
};

const GITCAFE: Provider = Provider {
    kind: "gitcafe",
    label: "GitCafe",
    cli: cli(
        "cafe",
        &["--version"],
        "Install the GitCafe CLI with `bun install -g @gitcafe/cli`, then run `cafe auth login --host https://git.cafe/api`, save a token in Settings, or set CAFE_TOKEN on the server.",
    ),
    auth_args: &[
        "--host",
        "https://git.cafe/api",
        "--no-input",
        "--no-update-check",
        "auth",
        "status",
        "--json",
    ],
    parse: parse::gitcafe,
};

const AZURE: Provider = Provider {
    kind: "azure-devops",
    label: "Azure DevOps",
    cli: Cli {
        executable: "az",
        // `az --version` asks the network for a newer one.
        version_args: &["version", "--output", "yaml"],
        install_hint: "Install the Azure command-line tools (`az`), then enable Azure DevOps support with `az extension add --name azure-devops`.",
        rejected_version_means_missing: false,
        timeout: Duration::from_secs(120),
    },
    auth_args: &["account", "show", "--query", "user.name", "-o", "tsv"],
    parse: parse::azure,
};

const GITHUB_HINT: &str = "Install the GitHub command-line tool (`gh`) via https://cli.github.com/ or your package manager (for example `brew install gh`).";

const FORGEJO_HINT: &str = "Install `fj` 0.6 or later from https://codeberg.org/forgejo-contrib/forgejo-cli and run `fj --host <server-url> auth add-token`, or install `gt` 2.0 or later from https://gitea.com/gitea/cli and run `gt auth login --host <server-url>` for each Forgejo or Gitea server.";

const TANSTACK_HINT: &str = "Install the TanStack Source CLI with `curl -fsSL https://source.tanstack.com/install | sh`, then run `src auth login --web --hostname source.tanstack.com`, save a token in Settings, or set SRC_TOKEN on the server.";

const BITBUCKET_HINT: &str = "Add a Bitbucket token in Settings → Source control & issues.";

const GITLAB_TOKENS: [&str; 3] = ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"];

/// What one `auth status` run means; a run that did not happen says why.
async fn asked(
    runner: &Runner,
    cli: &Cli,
    args: &[&str],
    cwd: &Path,
    env: &[(&str, &str)],
    parse: impl Fn(&Ran) -> Auth,
) -> Auth {
    let ran = runner.run(cli.executable, args, cwd, env, cli.timeout);
    match ran.await {
        Ok(ran) => parse(&ran),
        Err(failure) => Auth::new("unknown").detail(describe(&failure, AUTH, cli.executable, cwd)),
    }
}

/// Who `glab` is signed in as. It reads tokens from the environment for its
/// default host alone, so they are cleared, and a sign-in that is refused is
/// asked about again in other forms.
async fn gitlab_auth(runner: &Runner, cwd: &Path) -> Auth {
    let cleared = GITLAB_TOKENS.map(|name| (name, ""));
    let provider = &GITLAB;
    let ask = |args, env| asked(runner, &provider.cli, args, cwd, env, provider.parse);
    let first = ask(provider.auth_args, &cleared[..]).await;
    if first.status != "unauthenticated" {
        return first;
    }
    let retry = ask(&["auth", "status", "--all"], &cleared[..]).await;
    if retry.status == "authenticated" {
        return retry;
    }
    let with_token = GITLAB_TOKENS
        .iter()
        .any(|name| runner.variable(name).is_some_and(|v| !v.trim().is_empty()));
    if with_token {
        let host = runner.variable("GITLAB_HOST").map(str::trim);
        let host = host.filter(|host| !host.is_empty()).unwrap_or("gitlab.com");
        let host = host.to_lowercase();
        let host = host.split_once("://").map_or(host.as_str(), |(_, h)| h);
        let host = host.split('/').next().unwrap_or(host);
        let retry = ask(&["auth", "status", "--hostname", host], &[]).await;
        if retry.status == "authenticated" {
            return retry;
        }
    }
    first
}

/// The host of the account discovery reports for GitLab, asked as it asks.
pub(crate) async fn gitlab_account_host(
    env: &HashMap<String, String>,
    clock: Arc<dyn Clock>,
    cwd: &Path,
) -> Option<String> {
    let env = env.iter().map(|(name, value)| (name.into(), value.into()));
    let runner = Runner {
        env: env.collect(),
        clock,
    };
    let auth = gitlab_auth(&runner, cwd).await;
    auth.host.filter(|_| auth.status == "authenticated")
}

async fn probed(
    runner: &Runner,
    kind: &'static str,
    label: &'static str,
    cli: &Cli,
    cwd: &Path,
    auth: impl Future<Output = Auth>,
) -> Item {
    if !runner.found(cli.executable) {
        return Item::missing(kind, label, cli, Probed::absent(cli));
    }
    let (probed, auth) = if cli.rejected_version_means_missing {
        let probed = runner.version(cli, cwd).await;
        if !probed.available {
            return Item::missing(kind, label, cli, probed);
        }
        (probed, auth.await)
    } else {
        tokio::join!(runner.version(cli, cwd), auth)
    };
    if !probed.available {
        return Item::missing(kind, label, cli, probed);
    }
    Item {
        kind,
        label,
        executable: Some(cli.executable),
        probed,
        auth,
        app_sign_in: false,
    }
}

impl Discovery {
    /// `environment` is what the tools run with, `cwd` where.
    pub fn new(
        github: GitHub,
        settings: Arc<dyn HostSettings>,
        environment: Vec<(OsString, OsString)>,
        cwd: PathBuf,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            github,
            settings,
            runner: Runner {
                env: environment,
                clock,
            },
            cwd,
            origin_api: None,
        }
    }

    /// Asks `api` in the place of Cursor Origin's own, for a test to answer.
    #[must_use]
    pub fn with_origin_api(mut self, api: String) -> Self {
        self.origin_api = Some(api);
        self
    }

    /// The answer of `server.discoverSourceControl`.
    pub async fn discover(&self) -> Value {
        // Boxed: side by side on the stack they would not fit.
        let (git, jj, github, origin, gitlab, gitcafe, tanstack, forgejo, azure) = tokio::join!(
            Box::pin(self.version_control(
                "git",
                "Git",
                true,
                cli(
                    "git",
                    &["--version"],
                    "Install Git from https://git-scm.com/downloads or with your package manager.",
                ),
            )),
            Box::pin(self.version_control(
                "jj",
                "Jujutsu",
                false,
                cli(
                    "jj",
                    &["--version"],
                    "Install Jujutsu with `brew install jj` or from https://github.com/jj-vcs/jj.",
                ),
            )),
            Box::pin(self.github_item()),
            Box::pin(self.origin()),
            Box::pin(self.gitlab()),
            Box::pin(self.tool(&GITCAFE)),
            Box::pin(self.tanstack()),
            Box::pin(self.forgejo()),
            Box::pin(self.tool(&AZURE)),
        );
        let providers = [
            github,
            origin,
            gitlab,
            gitcafe,
            tanstack,
            forgejo,
            self.bitbucket().await,
            azure,
        ];
        json!({
            "versionControlSystems": [git, jj],
            "sourceControlProviders": providers.iter().map(Item::wire).collect::<Vec<_>>(),
        })
    }

    async fn version_control(&self, kind: &str, label: &str, implemented: bool, cli: Cli) -> Value {
        let probed = if self.runner.found(cli.executable) {
            self.runner.version(&cli, &self.cwd).await
        } else {
            Probed::absent(&cli)
        };
        json!({
            "kind": kind,
            "implemented": implemented,
            "label": label,
            "executable": cli.executable,
            "status": if probed.available { "available" } else { "missing" },
            "version": option(probed.version.as_deref()),
            "installHint": probed.install_hint,
            "detail": option(probed.detail.as_deref()),
        })
    }

    /// What one `auth status` run means; a run that did not happen says why.
    async fn auth(
        &self,
        cli: &Cli,
        args: &[&str],
        cwd: &Path,
        env: &[(&str, &str)],
        parse: impl Fn(&Ran) -> Auth,
    ) -> Auth {
        asked(&self.runner, cli, args, cwd, env, parse).await
    }

    async fn probe(
        &self,
        kind: &'static str,
        label: &'static str,
        cli: &Cli,
        cwd: &Path,
        auth: impl Future<Output = Auth>,
    ) -> Item {
        probed(&self.runner, kind, label, cli, cwd, auth).await
    }

    async fn tool(&self, provider: &Provider) -> Item {
        let auth = self.auth(
            &provider.cli,
            provider.auth_args,
            &self.cwd,
            &[],
            provider.parse,
        );
        self.probe(
            provider.kind,
            provider.label,
            &provider.cli,
            &self.cwd,
            auth,
        )
        .await
    }

    async fn gitlab(&self) -> Item {
        let auth = gitlab_auth(&self.runner, &self.cwd);
        self.probe(GITLAB.kind, GITLAB.label, &GITLAB.cli, &self.cwd, auth)
            .await
    }

    async fn github_item(&self) -> Item {
        let mut item = self.github_auth().await;
        item.app_sign_in = self.github.app_enabled();
        item
    }

    /// The `gh` sign-in, unless a token saved in Settings, the app's sign-in or
    /// a token in the environment stands before it.
    async fn github_auth(&self) -> Item {
        const HOST: &str = "github.com";
        let tool = cli("gh", &["--version"], GITHUB_HINT);
        let (settings, providers) = self.settings.github();
        let auth = self.auth(
            &tool,
            &["auth", "status", "--json", "hosts"],
            &self.cwd,
            &[],
            |ran| parse::github(ran, &settings["hosts"]),
        );
        let mut item = self.probe("github", "GitHub", &tool, &self.cwd, auth).await;
        let enabled = settings["hosts"][HOST]["enabled"] != Value::Bool(false);
        let saved = &settings["tokens"][HOST];
        // A saved token may name a secret, which has to be readable.
        let named = saved.get("provider").and_then(Value::as_str);
        let named = named.filter(|_| enabled);
        let mut referenced = false;
        if let Some(reference) = named.and_then(|_| secret_reference(saved)) {
            let secrets = self.settings.secrets();
            referenced = read_secret(secrets.as_deref(), &reference).await.is_ok();
        }
        if let Some(provider) = named
            && !referenced
        {
            let label = providers[provider]["label"].as_str().map(str::trim);
            let label = label.filter(|label| !label.is_empty()).unwrap_or(provider);
            item.probed.available = true;
            item.auth = Auth::new("unauthenticated").host(HOST).detail(format!(
                "Could not read the credential from the secret provider \"{label}\". Unlock or fix it in Settings, then try again."
            ));
            return item;
        }
        let saved = referenced || saved.as_str().is_some_and(|token| !token.trim().is_empty());
        let variable = ["GH_TOKEN", "GITHUB_TOKEN"].into_iter().find(|name| {
            self.runner
                .variable(name)
                .is_some_and(|value| !value.trim().is_empty())
        });
        let signed_in = self.github.app_enabled()
            && !saved
            && settings["signIns"][HOST]
                .as_str()
                .is_some_and(|session| !session.trim().is_empty());
        let source = match (saved, signed_in, variable) {
            (true, ..) => "the token saved in Settings".to_owned(),
            (false, true, _) => format!("the {APP_NAME} sign-in"),
            (false, false, Some(variable)) => variable.to_owned(),
            (false, false, None) => return item,
        };
        if !enabled {
            return item;
        }
        let viewer = self
            .github
            .rest(&Context::new(HOST, "discovery"), RestRequest::get("user"))
            .await;
        let login = viewer
            .as_ref()
            .ok()
            .and_then(|response| response.json()?["login"].as_str().map(str::to_owned));
        let auth = match (login, viewer) {
            (Some(login), _) => Auth::new("authenticated").account(login).detail(if saved {
                "Using the token saved in Settings; it overrides GH_TOKEN and the gh login.".to_owned()
            } else if signed_in {
                format!("Signed in with {APP_NAME}.")
            } else {
                format!("Using {source} from the server environment; it overrides the account chosen in Settings.")
            }),
            (None, Err(error)) if !matches!(error, GitHubError::Authentication { .. }) => {
                let checked = if saved || signed_in {
                    source.clone()
                } else {
                    format!("the token in {source}")
                };
                Auth::new("unknown").detail(format!("Could not check {checked}: {error}"))
            }
            _ => Auth::new("unauthenticated").detail(if saved {
                "GitHub refused the token saved in Settings. Replace or remove it in Settings → Source control & issues.".to_owned()
            } else if signed_in {
                format!("GitHub refused the {APP_NAME} sign-in. Sign in again in Settings → Source control & issues.")
            } else {
                format!("GitHub refused the token in {source}. Replace it, or unset it to use `gh auth login`.")
            }),
        };
        let accounts = item.auth.accounts.take();
        item.probed.available = true;
        item.auth = auth.host(HOST);
        item.auth.accounts = accounts;
        item
    }

    /// The variables the programs run with, as text.
    fn variables(&self) -> HashMap<String, String> {
        let env = self.runner.env.iter().filter_map(|(name, value)| {
            Some((name.to_str()?.to_owned(), value.to_str()?.to_owned()))
        });
        env.collect()
    }

    /// The account of Cursor Origin is named by the namespace that owns its
    /// repositories, which the publish dialog fills in; `origin auth status`
    /// knows only the email address.
    async fn origin(&self) -> Item {
        let mut item = self.tool(&ORIGIN).await;
        if item.probed.available && item.auth.status == "authenticated" {
            let mut origin = OriginCli::new(self.variables(), Arc::clone(&self.runner.clock));
            if let Some(api) = &self.origin_api {
                origin.set_api(api.clone());
            }
            let name = origin.personal_namespace(&self.cwd.to_string_lossy()).await;
            item.auth = item.auth.account(name.as_deref().unwrap_or_default());
        }
        item
    }

    /// `fj` comes first; without a login in it, `gt` when that is there.
    async fn forgejo(&self) -> Item {
        let forgejo = ForgejoCli::new(self.variables(), Arc::clone(&self.runner.clock));
        forgejo::item(&self.runner, &forgejo, &self.cwd).await
    }

    /// `src` has no version command: its sign-in status is the only question.
    async fn tanstack(&self) -> Item {
        let tool = cli("src", &[], TANSTACK_HINT);
        let item = |available: bool, auth: Auth| Item {
            kind: "tanstack-source",
            label: "TanStack Source",
            executable: Some(tool.executable),
            probed: Probed {
                available,
                version: None,
                install_hint: TANSTACK_HINT.to_owned(),
                detail: None,
            },
            auth,
            app_sign_in: false,
        };
        if !self.runner.found(tool.executable) {
            return item(false, Auth::new("unknown").detail(TANSTACK_HINT));
        }
        let ran = self
            .runner
            .run(
                tool.executable,
                &["auth", "status"],
                &self.cwd,
                &[("SRC_NO_TELEMETRY", "1")],
                TIMEOUT,
            )
            .await;
        let status = if ran.is_ok() {
            "unauthenticated"
        } else {
            "unknown"
        };
        let auth = Auth::new(status).host("source.tanstack.com").detail(
            "Run `src auth login --web --hostname source.tanstack.com` to sign the src CLI in.",
        );
        item(true, auth)
    }

    /// Bitbucket has no tool: its API says who the token is for.
    async fn bitbucket(&self) -> Item {
        let env: HashMap<String, String> = [
            "T3CODE_BITBUCKET_ACCESS_TOKEN",
            "T3CODE_BITBUCKET_EMAIL",
            "T3CODE_BITBUCKET_API_TOKEN",
            "T3CODE_BITBUCKET_API_BASE_URL",
        ]
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), self.runner.variable(name)?.to_owned())))
        .collect();
        let (settings, _) = self.settings.bitbucket();
        let secrets = self.settings.secrets();
        let http = Transport::default();
        let asked = bitbucket_auth(&settings, &env, secrets.as_deref(), &http);
        let auth = talia_prims::timeout(self.runner.clock.as_ref(), API_PROBE_TIMEOUT, asked)
            .await
            .unwrap_or_else(|| {
                Auth::new("unknown")
                    .detail("The hosting service did not answer in time. Refresh to try again.")
            });
        Item {
            kind: "bitbucket",
            label: "Bitbucket",
            executable: None,
            probed: Probed {
                available: true,
                version: None,
                install_hint: BITBUCKET_HINT.to_owned(),
                detail: None,
            },
            auth,
            app_sign_in: false,
        }
    }
}
