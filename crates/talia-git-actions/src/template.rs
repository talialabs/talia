//! The repository's template for a pull request's description, by forge
//! (`gitHubChangeRequestTemplate.ts`, `gitLabChangeRequestTemplate.ts`,
//! `azureDevOpsChangeRequestTemplate.ts`, `forgejoChangeRequestTemplate.ts`).
//! It is read from a commit, not from the working tree, where a path may be a
//! link that leads anywhere.

use std::path::Path;

use talia_git::{GitDriver, Invoke};
use talia_prims::js;

const TEMPLATE_BYTES: usize = 8_000;
const LISTING_BYTES: usize = 100_000;
const MARKER: &str = "[truncated]";

/// In the order in which they are taken.
const PATHS: [&str; 12] = [
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    ".github/pull_request_template.txt",
    ".github/PULL_REQUEST_TEMPLATE.txt",
    "pull_request_template.md",
    "PULL_REQUEST_TEMPLATE.md",
    "pull_request_template.txt",
    "PULL_REQUEST_TEMPLATE.txt",
    "docs/pull_request_template.md",
    "docs/PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.txt",
    "docs/PULL_REQUEST_TEMPLATE.txt",
];
const LOCATIONS: [&str; 3] = [".github/", "", "docs/"];
const FOLDERS: [&str; 3] = [
    ".github/pull_request_template",
    "pull_request_template",
    "docs/pull_request_template",
];

const GITLAB_FOLDER: &str = ".gitlab/merge_request_templates";

/// In the order in which they are taken: Forgejo's, which keeps Gitea's.
const FORGEJO_PLACES: [&str; 5] = ["", ".forgejo/", ".gitea/", ".github/", "docs/"];
const FORGEJO_NAMES: [&str; 2] = ["PULL_REQUEST_TEMPLATE.md", "pull_request_template.md"];

/// In the order in which they are looked in; the last is the root.
const AZURE_FOLDERS: [&str; 4] = [".azuredevops", ".vsts", "docs", ""];

struct Blob {
    id: String,
    path: String,
}

/// The template that `provider` has in `treeish`.
pub(crate) async fn detect(
    git: &GitDriver,
    cwd: &Path,
    treeish: &str,
    provider: &str,
) -> Option<String> {
    match provider {
        "github" => github(git, cwd, treeish).await,
        "gitlab" => gitlab(git, cwd, treeish).await,
        "azure-devops" => azure(git, cwd, treeish).await,
        "forgejo" => forgejo(git, cwd, treeish).await,
        _ => None,
    }
}

/// The first of Forgejo's paths that says something.
async fn forgejo(git: &GitDriver, cwd: &Path, treeish: &str) -> Option<String> {
    let paths: Vec<String> = FORGEJO_PLACES
        .iter()
        .flat_map(|place| FORGEJO_NAMES.map(|name| format!("{place}{name}")))
        .collect();
    let mut args = vec!["ls-tree", "-z", "--full-tree", treeish, "--"];
    args.extend(paths.iter().map(String::as_str));
    let invoke = Invoke::new("forgejoChangeRequestTemplate.listTemplates", cwd, args)
        .max_output(LISTING_BYTES);
    let done = git.run(invoke).await.ok()?;
    if done.stdout_truncated {
        return None;
    }
    let blobs: Vec<Blob> = blobs_of(&done.stdout).collect();
    for path in &paths {
        let Some(blob) = blobs.iter().find(|blob| blob.path == *path) else {
            continue;
        };
        if let Some(template) = read(git, cwd, blob).await? {
            return Some(template);
        }
    }
    None
}

/// The first `pull_request_template` that says something, of Azure DevOps'
/// folders in any case of letters.
async fn azure(git: &GitDriver, cwd: &Path, treeish: &str) -> Option<String> {
    let root = tree(git, cwd, treeish).await?;
    for folder in AZURE_FOLDERS {
        let listing = if folder.is_empty() {
            root.clone()
        } else {
            let mut found = String::new();
            let folders = root.split('\0').filter_map(|record| {
                let (header, path) = record.split_once('\t')?;
                let id = header.strip_prefix("040000 tree ")?;
                (path.to_lowercase() == folder).then_some(id)
            });
            for id in folders {
                found.push_str(&tree(git, cwd, id).await?);
            }
            found
        };
        let named = blobs_of(&listing).filter(|blob| {
            let name = blob.path.to_ascii_lowercase();
            matches!(
                name.as_str(),
                "pull_request_template.md" | "pull_request_template.txt"
            )
        });
        for blob in named {
            if let Some(template) = read(git, cwd, &blob).await? {
                return Some(template);
            }
        }
    }
    None
}

/// What is directly in a tree, as `ls-tree -z` writes it.
async fn tree(git: &GitDriver, cwd: &Path, treeish: &str) -> Option<String> {
    let args = ["ls-tree", "-z", "--full-tree", treeish];
    let invoke = Invoke::new("azureDevOpsChangeRequestTemplate.listTemplates", cwd, args)
        .max_output(LISTING_BYTES);
    let done = git.run(invoke).await.ok()?;
    (!done.stdout_truncated).then_some(done.stdout)
}

/// `default.md` of GitLab's folder, in any case of letters.
async fn gitlab(git: &GitDriver, cwd: &Path, treeish: &str) -> Option<String> {
    let folder = format!("{GITLAB_FOLDER}/");
    let args = ["ls-tree", "-z", "--full-tree", treeish, "--", &folder];
    let invoke = Invoke::new("gitLabChangeRequestTemplate.listTemplates", cwd, args)
        .max_output(LISTING_BYTES);
    let done = git.run(invoke).await.ok()?;
    if done.stdout_truncated {
        return None;
    }
    let wanted = format!("{GITLAB_FOLDER}/default.md");
    let blob = blobs_of(&done.stdout).find(|blob| blob.path.to_lowercase() == wanted)?;
    read(git, cwd, &blob).await?
}

/// GitHub's template, if there is exactly one way to read it.
async fn github(git: &GitDriver, cwd: &Path, treeish: &str) -> Option<String> {
    let found = named(git, cwd, treeish).await;
    let blobs = listed(git, cwd, treeish, &found).await?;
    for blob in candidates(&blobs) {
        if let Some(template) = read(git, cwd, blob).await? {
            return Some(template);
        }
    }
    for folder in FOLDERS {
        let mut only = None;
        for blob in inside(&blobs, folder) {
            if let Some(template) = read(git, cwd, blob).await? {
                // Which of several is meant is the author's to choose.
                if only.replace(template).is_some() {
                    return None;
                }
            }
        }
        if only.is_some() {
            return only;
        }
    }
    None
}

/// The single template files, in the order in which they are taken: by place,
/// and there by name, then by name in other cases of letters.
fn candidates(blobs: &[Blob]) -> Vec<&Blob> {
    let mut found = Vec::new();
    for location in LOCATIONS {
        let here: Vec<&str> = PATHS
            .into_iter()
            .filter(|path| path.rfind('/').map_or("", |at| &path[..=at]) == location)
            .collect();
        for path in &here {
            found.extend(blobs.iter().filter(|blob| blob.path == *path));
        }
        for blob in blobs {
            let lower = blob.path.to_lowercase();
            if !here.contains(&blob.path.as_str())
                && here.iter().any(|path| path.to_lowercase() == lower)
            {
                found.push(blob);
            }
        }
    }
    found
}

/// The template files directly in `folder`.
fn inside<'a>(blobs: &'a [Blob], folder: &str) -> Vec<&'a Blob> {
    let prefix = format!("{folder}/");
    let is_one = |blob: &&Blob| {
        let lower = blob.path.to_lowercase();
        lower.starts_with(&prefix)
            && blob.path.get(prefix.len()..).is_some_and(|name| {
                !name.contains('/') && (lower.ends_with(".md") || lower.ends_with(".txt"))
            })
    };
    blobs.iter().filter(is_one).collect()
}

/// The paths that have a template's name in any case of letters, which
/// `ls-tree` cannot look for.
async fn named(git: &GitDriver, cwd: &Path, treeish: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "grep",
        "-G",
        "--no-color",
        "-l",
        "-z",
        "--full-name",
        "--no-recurse-submodules",
        "-e",
        "^",
        treeish,
        "--",
    ]
    .map(str::to_owned)
    .into();
    args.extend(PATHS.map(|path| format!(":(top,icase,literal){path}")));
    for folder in FOLDERS {
        args.push(format!(":(top,icase,glob){folder}/*.md"));
        args.push(format!(":(top,icase,glob){folder}/*.txt"));
    }
    let invoke = Invoke::new("gitHubChangeRequestTemplate.findTemplatePaths", cwd, args)
        .max_output(LISTING_BYTES);
    // It fails when nothing matches.
    let Ok(done) = git.run(invoke).await else {
        return Vec::new();
    };
    if done.stdout_truncated {
        return Vec::new();
    }
    let prefix = format!("{treeish}:");
    done.stdout
        .split('\0')
        .filter_map(|path| path.strip_prefix(&prefix))
        .map(str::to_owned)
        .collect()
}

/// The ordinary files among the template paths.
async fn listed(git: &GitDriver, cwd: &Path, treeish: &str, found: &[String]) -> Option<Vec<Blob>> {
    let mut args: Vec<&str> = ["ls-tree", "-r", "-z", "--full-tree", treeish, "--"].into();
    args.extend(PATHS);
    args.extend(
        found
            .iter()
            .map(String::as_str)
            .filter(|path| !PATHS.contains(path)),
    );
    let invoke = Invoke::new("gitHubChangeRequestTemplate.listTemplates", cwd, args)
        .max_output(LISTING_BYTES);
    let done = git.run(invoke).await.ok()?;
    if done.stdout_truncated {
        return None;
    }
    Some(blobs_of(&done.stdout).collect())
}

/// The ordinary files of a `ls-tree -z` listing: no links, no folders.
fn blobs_of(listing: &str) -> impl Iterator<Item = Blob> {
    listing.split('\0').filter_map(|record| {
        let (header, path) = record.split_once('\t')?;
        let mut header = header.split(' ');
        let (mode, kind, id) = (header.next()?, header.next()?, header.next()?);
        let file = kind == "blob" && (mode == "100644" || mode == "100755");
        file.then(|| Blob {
            id: id.to_owned(),
            path: path.to_owned(),
        })
    })
}

/// `Some(None)` for an empty file; `None` when git could not read it, which
/// ends the search.
async fn read(git: &GitDriver, cwd: &Path, blob: &Blob) -> Option<Option<String>> {
    let args = ["cat-file", "blob", &blob.id];
    let invoke = Invoke::new("gitHubChangeRequestTemplate.readTemplateBlob", cwd, args)
        .max_output(TEMPLATE_BYTES)
        .mark_truncation();
    let done = git.run(invoke).await.ok()?;
    let text = js::trim(&done.stdout);
    if text.is_empty() {
        return Some(None);
    }
    Some(Some(if done.stdout_truncated && !text.ends_with(MARKER) {
        format!("{text}\n\n{MARKER}")
    } else {
        text.to_owned()
    }))
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::Arc;

    use serde_json::Value;
    use talia_git::GitSettings;
    use talia_kernel::testing::CountingUuids;

    use super::*;

    /// `tests/upstream/templates.mjs` recorded them.
    #[tokio::test]
    async fn templates_are_taken_as_upstream_takes_them() {
        let cases: Value = serde_json::from_str(include_str!("../tests/templates.json")).unwrap();
        let cases = cases.as_array().unwrap();
        assert!(cases.len() > 8);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let folder = tempfile::tempdir().unwrap();
            let repo = folder.path();
            let environment = [
                ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
                ("HOME".into(), repo.into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ];
            let sh = |args: &[&str]| {
                let done = Command::new("git")
                    .args(["-c", "user.name=A", "-c", "user.email=a@localhost"])
                    .args(args)
                    .current_dir(repo)
                    .env_clear()
                    .envs(environment.clone())
                    .output()
                    .unwrap();
                assert!(done.status.success(), "{name}: {done:?}");
            };
            sh(&["init", "-q"]);
            let made = |path: &str| {
                let at = repo.join(path);
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                at
            };
            for (path, content) in case["files"].as_object().unwrap() {
                let content = match content["long"].as_u64() {
                    Some(long) => "x".repeat(long as usize),
                    None => content.as_str().unwrap().to_owned(),
                };
                std::fs::write(made(path), content).unwrap();
            }
            for (path, target) in case["links"].as_object().into_iter().flatten() {
                std::os::unix::fs::symlink(target.as_str().unwrap(), made(path)).unwrap();
            }
            sh(&["add", "-A"]);
            sh(&["commit", "-qm", "Start"]);
            let git = GitDriver::new(
                GitSettings::new(environment.clone().into_iter().collect()),
                Arc::new(CountingUuids::default()),
            );
            for (provider, takes) in case["takes"].as_object().unwrap() {
                let found = detect(&git, repo, "HEAD", provider).await;
                assert_eq!(found.as_deref(), takes.as_str(), "{name}, {provider}");
            }
        }
    }
}
