//! Pull requests on Azure DevOps: the pages and what they change, the badge of a
//! branch and a thread from a pull request, against what upstream asked and answered for the same
//! scripted replies (`upstream/azure.mjs`). A script is `az`, on a `PATH` that
//! has no other: a machine's own Azure CLI is never run.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    BranchHead, BranchPullRequests as _, PublishedHead, PullRequestCheckout as _,
    PullRequestCreation as _,
};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{BranchLookup, Listing};
use talia_shell::ProjectShells;

use crate::fake::Fake;
use crate::list::Projects;
use crate::ticks::Ticks;

const REMOTE: &str = "https://dev.azure.com/acme/platform/_git/web";
const SSH_REMOTE: &str = "git@ssh.dev.azure.com:v3/acme/platform/web";

fn recorded() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/azure.json");
    Ok(serde_json::from_str(text)?)
}

/// What the script of `az` does: its arguments, one a line, are looked for
/// among the recorded ones.
const AZ: &str = r#"#!/bin/sh
here=$(dirname "$0")/..
asked=$(mktemp "$here/asked.XXXXXX")
for a in "$@"; do
  printf '%s\n' "$a" | sed -e 's|^\(@\{0,1\}\)/.*/t3-azure-[a-z]*-[^/]*/|\1<tmp>/|' \
    -e 's|=@/.*/t3-azure-[a-z]*-[^/]*/|=@<tmp>/|'
  case $a in --description=@/*) cp "${a#--description=@}" "$here/body" ;; esac
done > "$asked"
out=
previous=
for a in "$@"; do
  [ "$previous" = --out-file ] && out=$a
  previous=$a
done
for reply in "$here"/replies/*; do
  if cmp -s "$reply/args" "$asked"; then
    [ -f "$reply/zip" ] && cp "$reply/zip" "$out"
    cat "$reply/stdout"
    cat "$reply/stderr" >&2
    exit $(cat "$reply/code")
  fi
done
echo "no recorded reply" >&2
exit 3
"#;

/// A home with a `PATH` of its own, a checkout, and `az` where it has one.
struct Home {
    fake: Fake,
    env: HashMap<String, String>,
    folder: PathBuf,
    cwd: String,
}

fn git(folder: &Path, args: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.test")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.test")
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

fn found(program: &str) -> anyhow::Result<PathBuf> {
    let folders = ["/usr/bin", "/bin", "/usr/local/bin"];
    let found = folders.iter().map(|folder| Path::new(folder).join(program));
    found
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(|| anyhow::anyhow!("no {program}"))
}

async fn home(remote: &str, az: bool) -> anyhow::Result<Home> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let bin = home.join("bin");
    std::fs::create_dir(&bin)?;
    for program in ["git", "sh", "sed", "cmp", "cat", "cp", "mktemp", "dirname"] {
        std::os::unix::fs::symlink(found(program)?, bin.join(program))?;
    }
    std::fs::create_dir(home.join("replies"))?;
    if az {
        std::fs::write(bin.join("az"), AZ)?;
        std::fs::set_permissions(bin.join("az"), std::fs::Permissions::from_mode(0o755))?;
    }
    let folder = home.join("app");
    std::fs::create_dir(&folder)?;
    git(&folder, &["init", "-q", "-b", "main"]);
    git(&folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&folder, &["remote", "add", "origin", remote]);
    let env = HashMap::from([
        ("PATH".to_owned(), bin.to_string_lossy().into_owned()),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
    ]);
    Ok(Home {
        cwd: folder.to_string_lossy().into_owned(),
        folder,
        env,
        fake,
    })
}

fn lines(asked: &Value) -> String {
    let args = asked["args"].as_array().into_iter().flatten();
    args.filter_map(Value::as_str)
        .map(|arg| format!("{arg}\n"))
        .collect()
}

impl Home {
    /// Answers each call with what upstream was answered for it in `cases`, and
    /// no other.
    fn replay(&self, cases: &[Value]) -> anyhow::Result<()> {
        let replies = self.fake.dir.path().join("replies");
        std::fs::remove_dir_all(&replies)?;
        std::fs::create_dir(&replies)?;
        let mut written = HashMap::new();
        for asked in cases.iter().flat_map(|case| case["asked"].as_array()) {
            for one in asked {
                let args = lines(one);
                let next = written.len();
                let at = *written.entry(args.clone()).or_insert(next);
                let folder = replies.join(at.to_string());
                std::fs::create_dir_all(&folder)?;
                let reply = &one["reply"];
                std::fs::write(folder.join("args"), args)?;
                let text = |name: &str| reply[name].as_str().unwrap_or_default();
                std::fs::write(folder.join("stdout"), text("stdout"))?;
                std::fs::write(folder.join("stderr"), text("stderr"))?;
                let code = reply["exitCode"].as_i64().unwrap_or(0);
                std::fs::write(folder.join("code"), code.to_string())?;
                if let Some(zip) = reply["zip"].as_str() {
                    let zip = base64::engine::general_purpose::STANDARD.decode(zip)?;
                    std::fs::write(folder.join("zip"), zip)?;
                }
            }
        }
        Ok(())
    }

    /// The calls of `az` since the last time, in no order.
    fn asked(&self) -> anyhow::Result<Vec<String>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(self.fake.dir.path())? {
            let path = entry?.path();
            let name = path.file_name().and_then(|name| name.to_str());
            if name.is_some_and(|name| name.starts_with("asked.")) {
                found.push(std::fs::read_to_string(&path)?);
                std::fs::remove_file(&path)?;
            }
        }
        found.sort();
        Ok(found)
    }

    fn driver(&self) -> GitDriver {
        let env = self.env.iter();
        let env = env.map(|(name, value)| (name.into(), value.into()));
        let settings = GitSettings::new(env.collect());
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
        GitDriver::new(settings, Arc::new(uuids))
    }

    fn listing(&self) -> anyhow::Result<Arc<Listing>> {
        Ok(Arc::new(self.listing_of()?))
    }

    /// The same, before it is shared.
    fn listing_of(&self) -> anyhow::Result<Listing> {
        let project = serde_json::from_value(json!({
            "id": "app",
            "title": "app",
            "workspaceRoot": self.cwd,
            "repositoryIdentity": {
                "canonicalKey": "dev.azure.com/acme/platform/_git/web",
                "locator": {
                    "source": "git-remote",
                    "remoteName": "origin",
                    "remoteUrl": REMOTE,
                },
                "provider": "azure-devops",
                "owner": "acme",
                "name": "web",
                "displayName": "acme/platform/_git/web",
            },
            "defaultModelSelection": null,
            "scripts": [],
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
        }))?;
        let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
        let listing = Listing::new(
            self.fake.github(),
            self.driver(),
            Want::ready(shells),
            Arc::new(SystemClock::new()),
        )
        .with_azure(self.env.clone());
        Ok(listing)
    }

    fn lookup(&self) -> BranchLookup {
        BranchLookup::new(self.driver(), self.fake.github(), self.env.clone())
            .with_azure(self.env.clone())
    }
}

/// Upstream's answer as these pages give it: they keep why something failed in
/// the log.
fn expected(method: &str, mut answer: Value, cwd: &str) -> Value {
    // The recording may hold both, one of them empty.
    let empty = match answer["error"].is_null() {
        true => "error",
        false => "ok",
    };
    if let Some(answer) = answer.as_object_mut() {
        answer.shift_remove(empty);
    }
    if let Some(error) = answer.pointer_mut("/error").and_then(Value::as_object_mut) {
        error.shift_remove("cause");
    }
    let Some(ok) = answer.pointer_mut("/ok").filter(|found| found.is_object()) else {
        return answer;
    };
    if method == "detail" {
        ok["workspaceRoot"] = json!(cwd);
    }
    // Upstream's schema of the wire drops what the provider says beside them.
    if method == "diffFileContents"
        && let Some(ok) = ok.as_object_mut()
    {
        ok.shift_remove("binary");
    }
    answer
}

#[tokio::test]
async fn files_ticked_as_viewed_on_azure_are_kept_as_upstream_keeps_them() -> anyhow::Result<()> {
    for case in recorded()?["viewed"].as_array().unwrap() {
        let ticks = Ticks::seeded(case).await?;
        let home = home(REMOTE, true).await?;
        home.replay(std::slice::from_ref(case))?;
        let listing = home.listing_of()?.with_store(ticks.store.clone());
        ticks.take(&listing, case).await?;
        ticks.store.close().await;
    }
    Ok(())
}

/// The times of reading differ from run to run.
fn untimed(mut answer: Value) -> Value {
    fn drop_time(value: &mut Value) {
        match value {
            Value::Object(object) => {
                if object.contains_key("observedAt") {
                    object.insert("observedAt".to_owned(), json!(0));
                }
                object.values_mut().for_each(drop_time);
            }
            Value::Array(values) => values.iter_mut().for_each(drop_time),
            _ => {}
        }
    }
    drop_time(&mut answer);
    answer
}

#[tokio::test]
async fn the_pages_of_an_azure_project_answer_as_upstream_does() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = recorded["pages"].as_array().unwrap();
    // The first ran against one memory; each failure after them had its own.
    let shared = cases
        .iter()
        .position(|case| case["name"] == "no az, the list")
        .unwrap();
    let groups =
        std::iter::once(&cases[..shared]).chain(cases[shared..].iter().map(std::slice::from_ref));
    let mut wrong = Vec::new();

    for group in groups {
        let home = home(REMOTE, group[0]["missing"] != true).await?;
        home.replay(group)?;
        let listing = home.listing()?;
        for case in group {
            let name = case["name"].as_str().unwrap();
            let method = case["method"].as_str().unwrap();
            let input = &case["input"];
            let said = match method {
                "list" => listing.list(input).await,
                "detail" => listing.detail(input).await,
                "activity" => listing.activity(input).await,
                "checks" => listing.checks(input).await,
                "preview" => listing.preview(input).await,
                "diffFileContents" => listing.diff_file_contents(input).await,
                "summary" => {
                    let read = listing.linked_summary(input).await.unwrap();
                    read.map_err(|error| error.wire())
                }
                _ => listing.diff(input).await,
            };
            let said = match said {
                Ok(found) => json!({ "ok": found }),
                Err(error) => json!({ "error": error }),
            };
            // A linked summary's failure is worded for every forge alike.
            let theirs = expected(method, case["answer"].clone(), &home.cwd);
            let (said, theirs) = (untimed(said), untimed(theirs));
            if said != theirs {
                wrong.push(format!("{name}:\n ours {said}\n theirs {theirs}"));
            }
            let mut ours = home.asked()?;
            // Upstream gives up a file's other side when one is not there; here
            // both are asked for, as they are when `az` takes its time.
            ours.retain(|call| !call.contains("path=%2Flost.ts") || !call.contains("version=bbbb"));
            let asked = case["asked"].as_array().unwrap();
            let mut theirs: Vec<String> = asked.iter().map(lines).collect();
            theirs.sort();
            if ours != theirs {
                wrong.push(format!(
                    "{name}, asked:\n ours {ours:?}\n theirs {theirs:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A checkout of `acme/platform/web`, whose `ssh` runs what is asked for in a
/// folder of bare repositories.
async fn checkout() -> anyhow::Result<(Home, HashMap<&'static str, String>)> {
    let mut home = home(SSH_REMOTE, true).await?;
    let base = home.fake.dir.path().to_owned();
    let served = base.join("served");
    let folder = home.folder.clone();
    let bare = served.join("v3/acme/platform/web");
    std::fs::create_dir_all(&bare)?;
    git(&bare, &["init", "-q", "--bare"]);
    let mut heads = HashMap::new();
    for branch in ["feature/4", "feature/5"] {
        let tree = git(&folder, &["rev-parse", "HEAD^{tree}"]);
        let commit = git(&folder, &["commit-tree", &tree, "-p", "HEAD", "-m", branch]);
        let pushed = format!("{commit}:refs/heads/{branch}");
        git(&folder, &["push", "-q", &bare.to_string_lossy(), &pushed]);
        heads.insert(branch, commit);
    }
    let ssh = base.join("ssh");
    let script = format!(
        "#!/bin/sh\ncd '{}' && exec sh -c \"$2\"\n",
        served.display()
    );
    std::fs::write(&ssh, script)?;
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))?;
    // Both, so that no `ssh` of the machine's is ever run.
    let ssh = ssh.to_string_lossy().into_owned();
    git(&folder, &["config", "core.sshCommand", &ssh]);
    git(&folder, &["config", "ssh.variant", "simple"]);
    home.env.insert("GIT_SSH_COMMAND".to_owned(), ssh);
    home.env
        .insert("GIT_SSH_VARIANT".to_owned(), "simple".to_owned());
    // `git upload-pack` is found beside `git` itself.
    Ok((home, heads))
}

fn branch_cases(recorded: &Value) -> &[Value] {
    recorded["branches"].as_array().unwrap()
}

#[tokio::test]
async fn an_azure_pull_request_is_read_by_number_or_address() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = branch_cases(&recorded);
    let (home, _) = checkout().await?;
    home.replay(cases)?;
    let lookup = home.lookup();
    // A thread's branch is fetched only where the two name one repository.
    assert_eq!(
        lookup.repository_key(SSH_REMOTE),
        lookup.repository_key(REMOTE)
    );
    let named = cases
        .iter()
        .filter(|case| case["method"] == "getChangeRequest");
    for case in named {
        let name = case["name"].as_str().unwrap();
        let reference = case["input"]["reference"].as_str().unwrap();
        let said = lookup.pull_request(&home.cwd, reference).await;
        let asked = case["asked"].as_array().unwrap();
        assert_eq!(
            home.asked()?,
            asked.iter().map(lines).collect::<Vec<_>>(),
            "{name}"
        );
        let Some(theirs) = case["answer"].get("ok") else {
            let failed = said.expect_err(name);
            assert_eq!(
                json!(failed.detail),
                case["answer"]["error"]["detail"],
                "{name}"
            );
            continue;
        };
        let said = said.expect(name);
        assert_eq!(json!(said.number), theirs["number"], "{name}");
        assert_eq!(json!(said.title), theirs["title"], "{name}");
        assert_eq!(json!(said.url), theirs["url"], "{name}");
        assert_eq!(json!(said.base), theirs["baseRefName"], "{name}");
        assert_eq!(json!(said.head), theirs["headRefName"], "{name}");
        assert_eq!(json!(said.state), theirs["state"], "{name}");
        assert_eq!(json!(said.head_sha), theirs["headSha"], "{name}");
        assert_eq!(
            json!(said.cross_repository),
            theirs["isCrossRepository"],
            "{name}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_branch_shows_its_azure_pull_request() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = branch_cases(&recorded);
    let case = cases.iter().find(|case| case["name"] == "any of a branch");
    let case = case.unwrap();
    let (home, _) = checkout().await?;
    home.replay(cases)?;
    git(&home.folder, &["switch", "-q", "-c", "feature/5"]);
    let head = BranchHead {
        cwd: &home.cwd,
        branch: "feature/5",
        upstream_ref: None,
        default_branch: Some("main"),
        is_default_branch: false,
    };
    let found = home.lookup().branch_pull_request(head, false).await;
    let asked = home.asked()?;
    assert!(!found.failed, "{asked:?}");
    let theirs = &case["answer"]["ok"][0];
    let pr = found.pr.expect("the pull request");
    assert_eq!(pr["number"], theirs["number"]);
    assert_eq!(pr["url"], theirs["url"]);
    assert_eq!(pr["state"], theirs["state"]);
    assert_eq!(pr["updatedAt"], theirs["updatedAt"]["value"]);
    assert_eq!(found.head_sha.as_deref(), theirs["headSha"].as_str());
    assert!(asked.contains(&lines(&case["asked"][0])), "{asked:?}");
    Ok(())
}

#[tokio::test]
async fn an_azure_pull_requests_branch_is_checked_out() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = branch_cases(&recorded);
    for case in cases
        .iter()
        .filter(|case| case["method"] == "checkoutChangeRequest")
    {
        let name = case["name"].as_str().unwrap();
        let (home, heads) = checkout().await?;
        home.replay(cases)?;
        let folder = &home.folder;
        let held = case["held"].as_array().unwrap();
        for branch in held.iter().filter_map(Value::as_str) {
            if branch != "main" {
                git(folder, &["branch", branch]);
            }
        }
        let main = git(folder, &["rev-parse", "main"]);
        let reference = case["input"]["reference"].as_str().unwrap();
        let done = home.lookup().check_out(&home.cwd, reference).await;
        if let Some(refused) = case["answer"].get("error") {
            let failed = done.expect_err(name);
            assert_eq!(json!(failed.detail), refused["detail"], "{name}");
            assert_eq!(git(folder, &["branch", "--show-current"]), "main");
            continue;
        }
        done.expect(name);
        // What upstream's git was told, as it stands in the checkout.
        let told = case["git"].as_array().unwrap();
        let told = |wanted: &str| {
            let found = told.iter().find(|one| one[0] == wanted);
            found.map(|one| one[1].clone())
        };
        let branch = told("switchRef").unwrap()["refName"].clone();
        let branch = branch.as_str().unwrap();
        assert_eq!(git(folder, &["branch", "--show-current"]), branch, "{name}");
        let tracking = format!("refs/remotes/origin/{branch}");
        assert_eq!(
            git(folder, &["rev-parse", &tracking]),
            heads[branch],
            "{name}"
        );
        // A branch that was there is left where it was.
        let at = match told("fetchRemoteBranch") {
            Some(_) => heads[branch].clone(),
            None => main,
        };
        assert_eq!(git(folder, &["rev-parse", "HEAD"]), at, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn an_azure_pull_request_is_changed_as_upstream_changes_it() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = recorded["writes"].as_array().unwrap();
    let mut wrong = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        let home = home(REMOTE, case["missing"] != true).await?;
        home.replay(std::slice::from_ref(case))?;
        let listing = home.listing()?;
        let said = listing.act(method, &case["input"]).await;
        let said = match said {
            Ok(_) => json!({ "ok": null }),
            Err(error) => json!({ "error": error }),
        };
        let theirs = expected(method, case["answer"].clone(), &home.cwd);
        if said != theirs {
            wrong.push(format!("{name}:\n ours {said}\n theirs {theirs}"));
        }
        // What upstream reads again after a write is the settling of threads,
        // which is not this; a head is checked with fewer reads here.
        let asked = case["asked"].as_array().unwrap();
        let written = asked.iter().map(lines).filter(|call| {
            ["repos\npr\nupdate\n", "repos\npr\nreviewer\n"]
                .iter()
                .any(|write| call.starts_with(write))
        });
        let mut theirs: Vec<String> = written.collect();
        theirs.sort();
        let ours = home.asked()?;
        let mut all: Vec<String> = asked.iter().map(lines).collect();
        all.sort();
        for call in &ours {
            if !all.contains(call) {
                wrong.push(format!("{name}, asked what upstream does not: {call:?}"));
            }
        }
        let ours: Vec<String> = ours
            .into_iter()
            .filter(|call| {
                call.starts_with("repos\npr\nupdate\n") || call.starts_with("repos\npr\nreviewer\n")
            })
            .collect();
        if ours != theirs {
            wrong.push(format!(
                "{name}, wrote:\n ours {ours:?}\n theirs {theirs:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[tokio::test]
async fn the_git_menu_opens_an_azure_pull_request() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = branch_cases(&recorded);
    let case = |name: &str| cases.iter().find(|case| case["name"] == name).unwrap();
    let theirs = |name: &str| -> Vec<String> {
        let asked = case(name)["asked"].as_array().unwrap();
        asked.iter().map(lines).collect()
    };
    let head = |branch: &str| PublishedHead {
        local_branch: branch.to_owned(),
        head_branch: branch.to_owned(),
        selectors: vec![branch.to_owned()],
        remote_name: Some("origin".to_owned()),
        repository: None,
        owner: None,
        cross_repository: false,
    };
    let (home, _) = checkout().await?;
    home.replay(cases)?;
    let lookup = home.lookup();

    let default = lookup.default_branch(&home.cwd).await.unwrap();
    assert_eq!(json!(default), case("the default branch")["answer"]["ok"]);
    assert_eq!(home.asked()?, theirs("the default branch"));

    let four = head("feature/4");
    let found = lookup.open_pull_request(&home.cwd, &four, None).await;
    let found = found.unwrap().expect("the open one");
    let listed = &case("the open one of a branch")["answer"]["ok"][0];
    assert_eq!(json!(found.number), listed["number"]);
    assert_eq!(json!(found.url), listed["url"]);
    assert_eq!(json!(found.base), listed["baseRefName"]);
    assert_eq!(home.asked()?, theirs("the open one of a branch"));

    for (name, branch, base) in [
        ("open one", "feature/9", "main"),
        ("open a draft of an owner's branch", "feature/9", "main"),
        ("open with names that read as files", "@head", "@base"),
        ("opening refused", "feature/9", "main"),
    ] {
        let case = case(name);
        let title = case["input"]["title"].as_str().unwrap();
        // The same arguments are answered as this case was.
        home.replay(std::slice::from_ref(case))?;
        let (head, body) = (head(branch), format!("About {name}."));
        let done = if case["input"]["draft"] == true {
            lookup
                .create_draft_pull_request(&home.cwd, &head, base, title, &body)
                .await
        } else {
            lookup
                .create_pull_request(&home.cwd, &head, base, title, &body)
                .await
        };
        match case["answer"].pointer("/error/detail") {
            Some(refused) => assert_eq!(json!(done.expect_err(name).detail), *refused, "{name}"),
            None => done.expect(name),
        }
        assert_eq!(home.asked()?, theirs(name), "{name}");
        let written = std::fs::read_to_string(home.fake.dir.path().join("body"))?;
        assert_eq!(written, body, "{name}");
    }
    Ok(())
}
