//! Moving every open layer of a stack onto the one below it
//! (`githubStackRebase.ts`). GitHub has no request for it, and updating the
//! pull requests one at a time replays the old commits of the lower layers. It
//! is done in a repository made for it and removed after it, never in a
//! person's checkout.
//!
//! No hook runs there, where upstream runs the ones of the person's
//! configuration: a relative `core.hooksPath` would take them from the branch
//! that is checked out, which is someone's code, with the token beside it.

use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use talia_git::{Done, GitDriver, Invoke};

/// How long one git command may take.
const STEP: Duration = Duration::from_secs(120);

/// One open pull request of the stack, at the head that was read.
pub(crate) struct Layer {
    pub number: u64,
    pub branch: String,
    pub head: String,
}

pub(crate) struct Cascade<'a> {
    pub git: &'a GitDriver,
    /// `https://{host}/{owner}/{name}.git`.
    pub remote: String,
    pub token: &'a str,
    /// The branch under the whole stack.
    pub base: &'a str,
    /// The open layers, the lowest first.
    pub layers: &'a [Layer],
    /// The head of the merged layer directly below the lowest open one.
    pub merged_head: Option<&'a str>,
}

/// Where a cascade stopped. The layers in `done` are on GitHub as rebased, the
/// one named and those above it are as they were.
pub(crate) struct Stopped {
    number: u64,
    done: Vec<u64>,
    why: Why,
}

enum Why {
    Conflict,
    /// What was being done, and what git said, which only the log gets.
    Git(&'static str, String),
}

impl Stopped {
    pub fn cause(&self) -> Option<&str> {
        match &self.why {
            Why::Conflict => None,
            Why::Git(_, cause) => Some(cause),
        }
    }

    /// Upstream's words, and which layers were done, which it only counts.
    pub fn detail(&self) -> String {
        let number = self.number;
        let count = self.done.len();
        let mut detail = match self.why {
            Why::Conflict => format!(
                "PR #{number} conflicts with the layer below it. {count} layers were rebased; resolve #{number} with `gh stack rebase` and push."
            ),
            Why::Git(step, _) => format!(
                "Stack rebase stopped at PR #{number} while {step}. {count} layers were rebased."
            ),
        };
        if !self.done.is_empty() {
            let done: Vec<String> = self.done.iter().map(|done| format!("#{done}")).collect();
            detail = format!("{detail} Rebased: {}.", done.join(", "));
        }
        detail
    }
}

/// The repository of one cascade, and what every git command in it is given.
struct Scratch<'a> {
    git: GitDriver,
    dir: &'a Path,
    env: Vec<(&'static str, String)>,
}

impl Scratch<'_> {
    fn invoke<'i>(&'i self, args: &[&str]) -> Invoke<'i> {
        let invoke = Invoke::new("cascadeRebaseStack", self.dir, args).timeout(STEP);
        self.env
            .iter()
            .fold(invoke, |invoke, (key, value)| invoke.var(key, value))
    }

    /// A command that has to succeed.
    async fn run(&self, args: &[&str]) -> Result<Done, String> {
        let done = self.git.run(self.invoke(args)).await;
        done.map_err(|error| error.to_string())
    }

    /// One whose exit code is an answer.
    async fn ask(&self, args: &[&str]) -> Result<Done, String> {
        let done = self.git.run(self.invoke(args).allow_failure()).await;
        done.map_err(|error| error.to_string())
    }
}

impl Cascade<'_> {
    /// Stops at the first layer that fails. A branch is only overwritten while
    /// it still is at the head that was read.
    pub async fn run(&self) -> Result<(), Stopped> {
        let Some(first) = self.layers.first() else {
            return Ok(());
        };
        let preparing = |number, step, cause| Stopped {
            number,
            done: Vec::new(),
            why: Why::Git(step, cause),
        };
        let held = tempfile::Builder::new()
            .prefix("talia-stack-rebase-")
            .tempdir()
            .map_err(|error| preparing(first.number, "preparing", error.to_string()))?;
        let done = self.in_folder(held.path()).await;
        // A clone can be large.
        let _ = tokio::task::spawn_blocking(move || drop(held)).await;
        done
    }

    async fn in_folder(&self, dir: &Path) -> Result<(), Stopped> {
        let Some(first) = self.layers.first() else {
            return Ok(());
        };
        // The token stays in this process's header, outside URLs, arguments
        // and the repository's configuration.
        let authorization = format!(
            "AUTHORIZATION: basic {}",
            STANDARD.encode(format!("x-access-token:{}", self.token))
        );
        let config = [
            (format!("http.{}.extraheader", self.remote), authorization),
            ("user.name".to_owned(), "T3 Code".to_owned()),
            ("user.email".to_owned(), "noreply@t3.codes".to_owned()),
            // The commits are made under that name, which no key of the
            // person's signs for.
            ("commit.gpgsign".to_owned(), "false".to_owned()),
        ];
        let mut env = vec![("GIT_TERMINAL_PROMPT", "0".to_owned())];
        env.push(("GIT_CONFIG_COUNT", config.len().to_string()));
        const KEYS: [(&str, &str); 4] = [
            ("GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0"),
            ("GIT_CONFIG_KEY_1", "GIT_CONFIG_VALUE_1"),
            ("GIT_CONFIG_KEY_2", "GIT_CONFIG_VALUE_2"),
            ("GIT_CONFIG_KEY_3", "GIT_CONFIG_VALUE_3"),
        ];
        for ((key, value), (name, set)) in KEYS.into_iter().zip(config) {
            env.push((key, name));
            env.push((value, set));
        }
        let mut scratch = Scratch {
            git: self.git.without_hooks(),
            dir,
            env,
        };
        let before = |step| {
            move |cause| Stopped {
                number: first.number,
                done: Vec::new(),
                why: Why::Git(step, cause),
            }
        };

        scratch
            .run(&["init", "--quiet"])
            .await
            .map_err(before("preparing"))?;
        // Those Git's configuration defines are turned off by name.
        scratch.git = self
            .git
            .without_hooks_of(dir)
            .await
            .map_err(|error| before("preparing")(error.to_string()))?;
        scratch
            .run(&["remote", "add", "origin", &self.remote])
            .await
            .map_err(before("preparing"))?;
        let refspec = |branch: &str| format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
        let mut fetched = vec![refspec(self.base)];
        fetched.extend(self.layers.iter().map(|layer| refspec(&layer.branch)));
        let mut fetch = vec!["fetch", "--quiet", "--no-tags", "origin"];
        fetch.extend(fetched.iter().map(String::as_str));
        scratch.run(&fetch).await.map_err(before("fetching"))?;

        let base = format!("origin/{}", self.base);
        // A squash or rebase merge leaves the merged layer's commits outside
        // the base's history.
        let mut merged_parent = None;
        if let Some(merged) = self.merged_head {
            let ancestor = ["merge-base", "--is-ancestor", merged, &first.head];
            let found = scratch.ask(&ancestor).await;
            if found.map_err(before("reading the fork point"))?.exit_code == 0 {
                merged_parent = Some(merged.to_owned());
            }
        }
        let mut parent_old = base.clone();
        let mut parent_new = base;
        let mut done = Vec::new();
        for (index, layer) in self.layers.iter().enumerate() {
            let at = |step| {
                let done = done.clone();
                move |cause| Stopped {
                    number: layer.number,
                    done,
                    why: Why::Git(step, cause),
                }
            };
            // What is not the layer's own: below the lowest the merged layer
            // or the fork point, above it the head that was read.
            let upstream = match (index, &merged_parent) {
                (0, Some(merged)) => merged.clone(),
                (0, None) => {
                    let found = scratch.run(&["merge-base", &parent_old, &layer.head]).await;
                    found
                        .map_err(at("reading the fork point"))?
                        .stdout
                        .trim()
                        .to_owned()
                }
                _ => parent_old.clone(),
            };
            scratch
                .run(&["checkout", "--quiet", "--detach", &layer.head])
                .await
                .map_err(at("checking out"))?;
            let onto = ["rebase", "--quiet", "--onto", &parent_new, &upstream];
            let rebase = scratch.ask(&onto).await.map_err(at("rebasing"))?;
            if rebase.exit_code != 0 {
                let unmerged = scratch.ask(&["ls-files", "--unmerged"]).await;
                let unmerged = unmerged.is_ok_and(|listed| !listed.stdout.trim().is_empty());
                let _ = scratch.ask(&["rebase", "--abort"]).await;
                return Err(match unmerged {
                    true => Stopped {
                        number: layer.number,
                        done,
                        why: Why::Conflict,
                    },
                    false => at("rebasing")(rebase.stderr),
                });
            }
            let head = scratch.run(&["rev-parse", "HEAD"]).await;
            let rebased = head.map_err(at("rebasing"))?.stdout.trim().to_owned();
            if rebased != layer.head {
                let lease = format!(
                    "--force-with-lease=refs/heads/{}:{}",
                    layer.branch, layer.head
                );
                let update = format!("{rebased}:refs/heads/{}", layer.branch);
                scratch
                    .run(&["push", "--quiet", &lease, "origin", &update])
                    .await
                    .map_err(at("pushing"))?;
            }
            done.push(layer.number);
            parent_old.clone_from(&layer.head);
            parent_new = rebased;
        }
        Ok(())
    }
}
