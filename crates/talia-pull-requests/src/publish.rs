//! `sourceControl.publishRepository`: a local project becomes a repository on
//! GitHub, GitLab, GitCafe, Forgejo, Bitbucket, Azure DevOps, Cursor Origin or
//! TanStack Source, added as a remote and pushed (upstream
//! `SourceControlRepositoryService.publishRepository` and those providers'
//! `createRepository`).

use std::path::Path;

use hyper::Method;
use serde_json::{Value, json};
use talia_git::{Error as GitError, GitFailureReason, Invoke, LocalStatusOptions};

use crate::clone::{Failure, Repositories, refused};
use crate::forgejo::Unpublished;
use crate::gitcafe_repository;
use crate::github::{Context, RestRequest};
use crate::gitlab::Unmade;
use crate::hosted::bitbucket_slug;
use crate::remote;
use crate::repository;
use crate::tanstack_repository;

/// Upstream's words where no provider explains itself, which none does here.
const UNFINISHED: &str = "The source control operation could not be completed.";
const UNCONFIRMED: &str =
    "The GitLab destination could not be confirmed. Reopen the publish dialog and try again.";
const UNNAMED: &str = "Which GitLab this would be published to could not be told, so nothing was \
     created. Create the project on the one you mean, then add it as a remote.";
const UNSHOWN: &str = "Which GitLab you meant could not be told, so nothing was created. Use \
     Publish repository in the Git menu, which names the host.";
const ELSEWHERE: &str = "Which Forgejo or Gitea server you meant could not be told, so nothing \
     was created. Enter the repository's full server URL.";
const UNLOCATED: &str = "Bitbucket repositories must be specified as workspace/repository.";

/// The repository the provider made.
struct Created {
    name_with_owner: String,
    url: String,
    ssh_url: String,
}

impl Repositories {
    /// `publishRepository`. `input` is the request's payload, strings trimmed.
    pub async fn publish(&self, input: &Value) -> Result<Value, Failure> {
        let text = |key: &str| input[key].as_str().unwrap_or_default();
        let provider = input["provider"].as_str().unwrap_or("unknown");
        let failed = |detail: &str| refused("publishRepository", provider, detail);
        if provider == "unknown" {
            return Err(failed(
                "Choose a source control provider before continuing.",
            ));
        }
        let cwd = Path::new(text("cwd"));
        let private = text("visibility") == "private";
        let created = match provider {
            "github" => {
                let made = self.create_repository(text("repository"), private).await;
                made.ok_or_else(|| UNFINISHED.to_owned())
            }
            "gitlab" => {
                let host = self.confirmed_host(cwd, text("expectedHost")).await;
                let host = host.map_err(failed)?;
                self.create_project(cwd, &host, text("repository"), text("visibility"))
                    .await
            }
            "forgejo" => self.create_on_forge(cwd, text("repository"), private).await,
            "bitbucket" => self.create_on_bitbucket(text("repository"), private).await,
            "gitcafe" => {
                self.create_on_gitcafe(cwd, text("repository"), private)
                    .await
            }
            "tanstack-source" => self.create_on_tanstack(text("repository"), private).await,
            "azure-devops" | "cursor-origin" => {
                self.create_told(provider, cwd, text("repository"), private)
                    .await
            }
            _ => return Err(failed(UNFINISHED)),
        };
        let created = created.map_err(|detail| failed(&detail))?;
        let protocol = input["protocol"].as_str().unwrap_or("auto");
        let mut remote_url = match protocol {
            "https" => created.url.clone(),
            _ => created.ssh_url.clone(),
        };
        let preferred = Some(text("remoteName").trim()).filter(|name| !name.is_empty());
        let remote_name = self
            .git
            .ensure_remote(
                cwd,
                preferred.unwrap_or("origin"),
                &remote_url,
                &remote::normalize_url,
            )
            .await
            // Upstream says only that it could not finish, and publishing
            // again would find the name taken.
            .map_err(|_| {
                failed(&format!(
                    "The repository was made at {}, but it could not be added as a remote here. \
                     Add it with `git remote add`; publishing again would find the name taken.",
                    created.url
                ))
            })?;
        let repository = json!({
            "provider": provider,
            "nameWithOwner": created.name_with_owner,
            "url": created.url,
            "sshUrl": created.ssh_url,
        });
        let done = |remote_url: &str, branch: &str, status: &str| {
            json!({
                "repository": repository,
                "remoteName": remote_name,
                "remoteUrl": remote_url,
                "branch": branch,
                "status": status,
            })
        };

        // A repository with nothing committed cannot be pushed, and the remote
        // is there by now: a partial success.
        let head = ["rev-parse", "--verify", "HEAD"];
        let head = Invoke::new(
            "SourceControlRepositoryService.publishRepository.headCheck",
            cwd,
            head,
        );
        if self.git.run(head).await.is_err() {
            let details = self
                .git
                .status_details(cwd, LocalStatusOptions::default())
                .await;
            let branch = details.ok().and_then(|details| details.branch);
            let branch = branch.as_deref().unwrap_or("main");
            return Ok(done(&remote_url, branch, "remote_added"));
        }

        let mut pushed = self.git.push_current_branch_to(cwd, &remote_name).await;
        // As a clone does: a remote over SSH that SSH turns away would fail
        // every later fetch and push too.
        if let Err(error) = &pushed
            && protocol != "ssh"
            && remote_url == created.ssh_url
            && created.ssh_url != created.url
            && matches!(
                reason(error),
                Some(GitFailureReason::AuthenticationFailed | GitFailureReason::HostKeyUnverified)
            )
        {
            let set = ["remote", "set-url", &remote_name, &created.url];
            let set = Invoke::new(
                "SourceControlRepositoryService.publishRepository.switchToHttps",
                cwd,
                set,
            );
            if self.git.run(set).await.is_ok() {
                remote_url.clone_from(&created.url);
                pushed = self.git.push_current_branch_to(cwd, &remote_name).await;
            }
        }
        match pushed {
            Ok(pushed) => Ok(done(&remote_url, &pushed.branch, "pushed")),
            Err(error) => Err(failed(&push_failure(
                &created,
                &remote_name,
                &remote_url,
                reason(&error),
            ))),
        }
    }

    /// `publishHost`: the host the publish dialog names. Only GitLab's depends
    /// on the checkout; the others have a fixed one.
    pub async fn publish_host(&self, input: &Value) -> Value {
        let cwd = Path::new(input["cwd"].as_str().unwrap_or_default());
        let host = match input["provider"].as_str() {
            Some("gitlab") => self.gitlab_host(cwd).await,
            _ => None,
        };
        json!({ "host": host })
    }

    /// The one GitLab a publish may go to. A client that names none (New
    /// project) has shown only the account, so it is that account's host or
    /// nothing; `glab` never picks. Upstream lets it pick.
    async fn confirmed_host(&self, cwd: &Path, expected: &str) -> Result<String, &'static str> {
        let host = self.gitlab_host(cwd).await;
        if !expected.is_empty() {
            let host = host.filter(|host| host.eq_ignore_ascii_case(expected));
            return host.map(|_| expected.to_owned()).ok_or(UNCONFIRMED);
        }
        let host = host.ok_or(UNNAMED)?;
        let glab = self.glab.as_ref().ok_or(UNNAMED)?;
        let account = glab.account_host(&self.cwd).await;
        let same = account.is_some_and(|account| account.eq_ignore_ascii_case(&host));
        same.then_some(host).ok_or(UNSHOWN)
    }

    async fn gitlab_host(&self, cwd: &Path) -> Option<String> {
        let glab = self.glab.as_ref()?;
        glab.publish_host(&cwd.to_string_lossy()).await
    }

    /// GitLab's `createRepository`. An error is what the reader is told.
    async fn create_project(
        &self,
        cwd: &Path,
        host: &str,
        asked: &str,
        visibility: &str,
    ) -> Result<Created, String> {
        let unfinished = || UNFINISHED.to_owned();
        let glab = self.glab.as_ref().ok_or_else(unfinished)?;
        let cwd = cwd.to_string_lossy();
        let made = glab.create_repository(&cwd, host, asked, visibility).await;
        let (name_with_owner, urls) = made.map_err(|why| match why {
            Unmade::Refused => unfinished(),
            Unmade::Unsure => format!(
                "GitLab gave no clear answer. The project may already have been made on {host}; \
                 look there before trying again."
            ),
        })?;
        Ok(Created {
            name_with_owner,
            url: urls.https,
            ssh_url: urls.ssh,
        })
    }

    /// Forgejo's `createRepository`. An error is what the reader is told.
    async fn create_on_forge(
        &self,
        cwd: &Path,
        asked: &str,
        private: bool,
    ) -> Result<Created, String> {
        let hosted = self.hosted.as_ref().ok_or_else(|| UNFINISHED.to_owned())?;
        let cwd = cwd.to_string_lossy();
        let made = hosted.create_on_forgejo(&self.cwd, &cwd, asked, private);
        let urls = made.await.map_err(|why| match why {
            Unpublished::Refused => UNFINISHED.to_owned(),
            Unpublished::Elsewhere => ELSEWHERE.to_owned(),
            Unpublished::Unsure(host) => format!(
                "Forgejo gave no clear answer. The repository may already have been made on \
                 {host}; look there before trying again."
            ),
        })?;
        Ok(Created {
            name_with_owner: urls.name_with_owner,
            url: urls.url,
            ssh_url: urls.ssh_url,
        })
    }

    /// Bitbucket's `createRepository`. An error is what the reader is told.
    async fn create_on_bitbucket(&self, asked: &str, private: bool) -> Result<Created, String> {
        let hosted = self.hosted.as_ref().ok_or_else(|| UNFINISHED.to_owned())?;
        let (workspace, name) = bitbucket_slug(asked).ok_or_else(|| UNLOCATED.to_owned())?;
        let made = hosted.create_on_bitbucket(workspace, name, private);
        let urls = made.await.map_err(|why| match why {
            Unmade::Refused => UNFINISHED.to_owned(),
            Unmade::Unsure => "Bitbucket gave no clear answer. The repository may already have \
                 been made; look there before trying again."
                .to_owned(),
        })?;
        Ok(Created {
            name_with_owner: urls.name_with_owner,
            url: urls.url,
            ssh_url: urls.ssh_url,
        })
    }

    /// GitCafe's `createRepository`. A name alone says no host, which is then
    /// that of the checkout's GitCafe remote. An error is what the reader is
    /// told.
    async fn create_on_gitcafe(
        &self,
        cwd: &Path,
        asked: &str,
        private: bool,
    ) -> Result<Created, String> {
        let api = self.api.as_ref().ok_or_else(|| UNFINISHED.to_owned())?;
        let remote = self.primary_remote_url(cwd).await;
        let at = gitcafe_repository::asked(asked, remote.as_deref())
            .ok_or_else(|| UNFINISHED.to_owned())?;
        let key = talia_prims::uuid::v4(self.random.as_ref());
        let made = gitcafe_repository::create(api, &at, private, &key, self.clock.as_ref());
        let made = made.await.map_err(|why| match why {
            gitcafe_repository::Unmade::Refused => UNFINISHED.to_owned(),
            gitcafe_repository::Unmade::Unsure => "GitCafe gave no clear answer. The repository \
                 may already have been made; look there before trying again."
                .to_owned(),
            gitcafe_repository::Unmade::Unfinished(told) => told,
        })?;
        Ok(Created {
            url: made.url(),
            ssh_url: made.ssh_url(),
            name_with_owner: made.repository,
        })
    }

    async fn primary_remote_url(&self, cwd: &Path) -> Option<String> {
        let name = self.git.primary_remote_name(cwd).await.ok()?;
        let key = format!("remote.{name}.url");
        let read = Invoke::new(
            "GitCafeSourceControlProvider.resolveTarget",
            cwd,
            ["config", "--get", &key],
        );
        let done = self.git.run(read.allow_failure()).await.ok()?;
        let url = talia_prims::js::trim(&done.stdout);
        (!url.is_empty()).then(|| url.to_owned())
    }

    /// TanStack Source's `createRepository`. An error is what the reader is
    /// told.
    async fn create_on_tanstack(&self, asked: &str, private: bool) -> Result<Created, String> {
        let api = self.api.as_deref().ok_or_else(|| UNFINISHED.to_owned())?;
        let made = tanstack_repository::publish(api, asked, private).await;
        let found = made.map_err(|why| match why {
            Unmade::Refused => UNFINISHED.to_owned(),
            Unmade::Unsure => "TanStack Source gave no clear answer. The repository may already \
                 have been made; look there before trying again."
                .to_owned(),
        })?;
        Ok(Created {
            name_with_owner: found.name,
            url: found.url.clone(),
            ssh_url: found.url,
        })
    }

    /// The `createRepository` of a forge that says itself what the reader is
    /// told.
    async fn create_told(
        &self,
        provider: &str,
        cwd: &Path,
        asked: &str,
        private: bool,
    ) -> Result<Created, String> {
        let hosted = self.hosted.as_ref().ok_or_else(|| UNFINISHED.to_owned())?;
        let cwd = cwd.to_string_lossy();
        // As JavaScript trims, which also takes a byte order mark away.
        let asked = talia_prims::js::trim(asked);
        let made = match provider {
            "azure-devops" => hosted.create_on_azure(&cwd, asked, private).await,
            _ => hosted.origin.create(&cwd, asked, private).await,
        };
        let urls = made.map_err(|why| why.told.unwrap_or_else(|| UNFINISHED.to_owned()))?;
        Ok(Created {
            name_with_owner: urls.name_with_owner,
            url: urls.url,
            ssh_url: urls.ssh_url,
        })
    }

    /// GitHub's `createRepository`. `None` for any failure: upstream tells none
    /// of them apart to the reader.
    async fn create_repository(&self, asked: &str, private: bool) -> Option<Created> {
        let default = self.default_host.as_deref().unwrap_or("github.com");
        let locator = repository::parse_selector(asked, &default.to_lowercase());
        let (owner, name, host) = match &locator {
            Some(found) => (
                Some(found.owner.as_str()),
                found.name.as_str(),
                found.host.clone(),
            ),
            None => {
                let host = default.trim().to_lowercase();
                (None, asked, host)
            }
        };
        // An organization's repository is made by the account Settings choose
        // for its owner.
        let context = |operation| {
            let context = Context::new(&host, operation).interactive(true);
            match owner {
                Some(owner) => context.repository(owner),
                None => context,
            }
        };
        let path = match owner {
            Some(owner) => {
                let user = RestRequest::get("user");
                let user = self.github.rest(&context("getViewer"), user).await.ok()?;
                let login = user.json()?["login"].as_str()?.trim().to_owned();
                if owner.eq_ignore_ascii_case(&login) {
                    "user/repos".to_owned()
                } else {
                    format!("orgs/{}/repos", remote::encode_component(owner))
                }
            }
            None => "user/repos".to_owned(),
        };
        let body = json!({ "name": name, "private": private });
        let request = RestRequest::new(Method::POST, path).body(body);
        let context = context("createRepository");
        let made = self.github.rest(&context, request).await;
        let made = made.ok()?.json()?;
        let text = |key: &str| {
            let text = made[key].as_str().map(str::trim);
            text.filter(|text| !text.is_empty()).map(str::to_owned)
        };
        Some(Created {
            name_with_owner: text("full_name")?,
            url: text("html_url")?,
            ssh_url: text("ssh_url")?,
        })
    }
}

fn reason(error: &GitError) -> Option<GitFailureReason> {
    match error {
        GitError::Git(error) => error.reason,
        _ => None,
    }
}

/// `publishPushFailureDetail`: the repository exists by now, so the reader is
/// told how to push it. Git's own words can carry credentials and are not
/// repeated.
fn push_failure(
    created: &Created,
    remote: &str,
    remote_url: &str,
    reason: Option<GitFailureReason>,
) -> String {
    let made = format!(
        "Created {} and added it as remote \"{remote}\", but the push failed",
        created.name_with_owner
    );
    let https = format!("git remote set-url {remote} {}", created.url);
    match reason {
        // Cursor Origin has no SSH address: both of its are the same.
        Some(GitFailureReason::AuthenticationFailed)
            if remote_url == created.ssh_url && created.ssh_url != created.url =>
        {
            format!(
                "{made} because SSH authentication was rejected. Add an SSH key to your account, or \
                 switch the remote to HTTPS with \"{https}\", then push again."
            )
        }
        Some(GitFailureReason::AuthenticationFailed) => format!(
            "{made} because Git could not authenticate. Check your Git credentials, then push again."
        ),
        Some(GitFailureReason::HostKeyUnverified) => format!(
            "{made} because the host's SSH key is not trusted yet. Verify it by connecting once \
             with ssh, or switch the remote to HTTPS with \"{https}\", then push again."
        ),
        _ => format!("{made}. Fix the problem, then push again."),
    }
}
