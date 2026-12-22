//! The repository's template for a pull request's description
//! (`gitHubChangeRequestTemplate.ts`). It is read from a commit, not from the
//! working tree, where a path may be a link that leads anywhere.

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

struct Blob {
    id: String,
    path: String,
}

/// The template of `treeish`, if there is exactly one way to read it.
pub(crate) async fn detect(git: &GitDriver, cwd: &Path, treeish: &str) -> Option<String> {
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
    let blobs = done.stdout.split('\0').filter_map(|record| {
        let (header, path) = record.split_once('\t')?;
        let mut header = header.split(' ');
        let (mode, kind, id) = (header.next()?, header.next()?, header.next()?);
        let file = kind == "blob" && (mode == "100644" || mode == "100755");
        file.then(|| Blob {
            id: id.to_owned(),
            path: path.to_owned(),
        })
    });
    Some(blobs.collect())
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
