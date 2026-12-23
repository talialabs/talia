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

/// The layers below the one a cascade is at.
#[derive(Clone, Default)]
struct Below {
    /// How many there are, which is upstream's count of the rebased ones.
    count: usize,
    /// Those of them whose branch this cascade moved. One that already sat on
    /// the layer below it was not pushed.
    moved: Vec<u64>,
}

/// Where a cascade stopped. The layers below are on GitHub as rebased, the one
/// named and those above it are as they were, unless `note` says otherwise.
pub(crate) struct Stopped {
    number: u64,
    below: Below,
    why: Why,
    /// What is known of the branch whose push failed.
    note: Option<&'static str>,
}

const CHANGED_MEANWHILE: &str =
    "Its branch was changed by someone else meanwhile and was not overwritten.";
const MAYBE_MOVED: &str = "Whether that push arrived is not known; look at its branch on GitHub.";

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

    /// Upstream's words, and after them which branches moved: upstream only
    /// counts the layers.
    pub fn detail(&self) -> String {
        let number = self.number;
        let count = self.below.count;
        let mut detail = match self.why {
            Why::Conflict => format!(
                "PR #{number} conflicts with the layer below it. {count} layers were rebased; resolve #{number} with `gh stack rebase` and push."
            ),
            Why::Git(step, _) => format!(
                "Stack rebase stopped at PR #{number} while {step}. {count} layers were rebased."
            ),
        };
        if let Some(note) = self.note {
            detail = format!("{detail} {note}");
        }
        if count > 0 {
            let moved: Vec<String> = self.below.moved.iter().map(|at| format!("#{at}")).collect();
            detail = match moved.is_empty() {
                true => format!("{detail} No branch was moved."),
                false => format!("{detail} Pushed: {}.", moved.join(", ")),
            };
        }
        detail
    }
}

/// The repository of one cascade, and what every git command in it is given.
struct Scratch<'a> {
    git: GitDriver,
    dir: &'a Path,
    env: Vec<(String, String)>,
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

    /// The commit a branch is at on the remote now, `None` when it is gone.
    async fn branch_at(&self, branch: &str) -> Result<Option<String>, String> {
        let name = format!("refs/heads/{branch}");
        let listed = self.run(&["ls-remote", "origin", &name]).await?;
        Ok(listed.stdout.lines().find_map(|line| {
            let (commit, found) = line.split_once('\t')?;
            (found == name).then(|| commit.to_owned())
        }))
    }
}

/// What every command of a cascade is given, `config` as entries Git reads
/// after its files.
fn environment(config: &[(String, String)]) -> Vec<(String, String)> {
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        ("GIT_CONFIG_COUNT".to_owned(), config.len().to_string()),
    ];
    for (index, (name, value)) in config.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{index}"), name.clone()));
        env.push((format!("GIT_CONFIG_VALUE_{index}"), value.clone()));
    }
    env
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
            below: Below::default(),
            why: Why::Git(step, cause),
            note: None,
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
        // In the command's environment, where the token is not an argument.
        let config = vec![
            (format!("http.{}.extraheader", self.remote), authorization),
            ("user.name".to_owned(), "T3 Code".to_owned()),
            ("user.email".to_owned(), "noreply@t3.codes".to_owned()),
            // The commits are made under that name, which no key of the
            // person's signs for.
            ("commit.gpgsign".to_owned(), "false".to_owned()),
        ];
        let mut scratch = Scratch {
            git: self.git.without_hooks(),
            dir,
            env: environment(&config),
        };
        let before = |step| {
            move |cause| Stopped {
                number: first.number,
                below: Below::default(),
                why: Why::Git(step, cause),
                note: None,
            }
        };

        scratch
            .run(&["init", "--quiet"])
            .await
            .map_err(before("preparing"))?;
        // Those Git's configuration defines are turned off by name, here with
        // the rest: a command's entries take the place of the driver's.
        let configured = self.git.configured_hooks(dir).await;
        let configured = configured.map_err(|error| before("preparing")(error.to_string()))?;
        let mut config = config;
        config.extend(
            configured
                .iter()
                .map(|hook| (format!("hook.{}.enabled", hook.name), "false".to_owned())),
        );
        scratch.env = environment(&config);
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
        let mut below = Below::default();
        for (index, layer) in self.layers.iter().enumerate() {
            let at = |step| {
                let below = below.clone();
                move |cause| Stopped {
                    number: layer.number,
                    below,
                    why: Why::Git(step, cause),
                    note: None,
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
                        below,
                        why: Why::Conflict,
                        note: None,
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
                let push = ["push", "--quiet", &lease, "origin", &update];
                if let Err(cause) = scratch.run(&push).await {
                    // A push whose answer was lost, or that ran out of time,
                    // may have arrived.
                    let note = match scratch.branch_at(&layer.branch).await {
                        Ok(Some(now)) if now == rebased => None,
                        Ok(Some(now)) if now == layer.head => Some(None),
                        Ok(_) => Some(Some(CHANGED_MEANWHILE)),
                        Err(_) => Some(Some(MAYBE_MOVED)),
                    };
                    if let Some(note) = note {
                        return Err(Stopped {
                            note,
                            ..at("pushing")(cause)
                        });
                    }
                }
                below.moved.push(layer.number);
            }
            below.count += 1;
            parent_old.clone_from(&layer.head);
            parent_new = rebased;
        }
        Ok(())
    }
}
