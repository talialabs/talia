//! Adding a project: a folder of the server's machine, or a repository to clone
//! (`CommandPalette.tsx` and `projects.ts` of the web app). Paths are the server's and are written
//! with `/`.

use serde_json::{Value, json};

use super::clone_layout;
use super::search::{Bases, score};
use crate::client::Call;
use crate::time::Millis;

/// A folder in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    pub path: String,
}

/// What the path field holds at first (`getAddProjectInitialQuery`): the folder of the settings,
/// else home.
#[must_use]
pub fn initial(base: Option<&str>) -> String {
    let base = base.map_or("", str::trim);
    if base.is_empty() {
        return "~/".into();
    }
    let anchored = ["~/", "/", "./", "../", ".\\", "..\\"]
        .iter()
        .any(|start| base.starts_with(start));
    if anchored || ["~", ".", ".."].contains(&base) || windows(base) {
        ended(base)
    } else {
        ended(&format!("~/{base}"))
    }
}

/// `isWindowsAbsolutePath`: of a drive or of a share.
fn windows(path: &str) -> bool {
    path.starts_with("\\\\")
        || matches!(
            path.as_bytes(),
            [drive, b':'] | [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()
        )
}

/// With the separator that says it is a folder (`ensureBrowseDirectoryPath`).
#[must_use]
pub fn ended(path: &str) -> String {
    let path = path.trim();
    let unix = path.starts_with('/');
    if path.is_empty() || path.ends_with('/') || (!unix && path.ends_with('\\')) {
        return path.into();
    }
    let back = windows(path) || (!unix && path.contains('\\'));
    format!("{path}{}", if back { '\\' } else { '/' })
}

/// Whether the field holds a path that can be listed.
#[must_use]
pub fn is_path(query: &str) -> bool {
    ["~/", "/", "./", "../"]
        .iter()
        .any(|start| query.starts_with(start))
        || query == "~"
}

/// The folder to list for what is typed: everything up to the last `/`.
#[must_use]
pub fn folder_of(query: &str) -> &str {
    query.rfind('/').map_or(query, |last| &query[..=last])
}

/// What is typed after the last `/`, which the listing is narrowed by.
#[must_use]
pub fn leaf(query: &str) -> &str {
    query.rfind('/').map_or("", |last| &query[last + 1..])
}

/// The field after a press on a folder of the listing.
#[must_use]
pub fn into(query: &str, name: &str) -> String {
    format!("{}{name}/", folder_of(query))
}

/// The folder above, if the field can go up.
#[must_use]
pub fn up(query: &str) -> Option<String> {
    if !query.ends_with('/') {
        return None;
    }
    let trimmed = query.trim_end_matches('/');
    let last = trimmed.rfind('/')?;
    Some(trimmed[..=last].to_owned())
}

/// The folders of the listing that answer what is typed, best first.
#[must_use]
pub fn narrowed<'a>(folders: &'a [Folder], leaf: &str) -> Vec<&'a Folder> {
    let hidden = leaf.starts_with('.');
    let shown = folders
        .iter()
        .filter(|folder| hidden || !folder.name.starts_with('.'));
    if leaf.is_empty() {
        return shown.collect();
    }
    let wanted = leaf.to_lowercase();
    let mut found: Vec<(u64, &Folder)> = shown
        .filter_map(|folder| {
            let bases = Bases {
                exact: 0,
                prefix: 1000,
                boundary: Some(2000),
                includes: 3000,
                fuzzy: Some(4000),
                markers: " -_.",
            };
            Some((score(&folder.name.to_lowercase(), &wanted, bases)?, folder))
        })
        .collect();
    found.sort_by_key(|(score, _)| *score);
    found.into_iter().map(|(_, folder)| folder).collect()
}

/// `filesystem.browse` of one folder.
#[must_use]
pub fn browse(folder: &str) -> Call {
    Call::read("filesystem.browse", json!({ "partialPath": folder }))
}

/// The folders in the answer to [`browse`].
#[must_use]
pub fn folders(answer: &Value) -> Vec<Folder> {
    let entries = answer["entries"].as_array().map_or(&[][..], Vec::as_slice);
    let folders = entries.iter().filter_map(|entry| {
        Some(Folder {
            name: entry["name"].as_str()?.to_owned(),
            path: entry["fullPath"].as_str()?.to_owned(),
        })
    });
    folders.collect()
}

/// The path as it is stored: without the `/` at its end.
#[must_use]
pub fn normalized(path: &str) -> &str {
    let path = path.trim();
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { path } else { trimmed }
}

/// The folder's name (`inferProjectTitleFromPath`).
#[must_use]
pub fn title(path: &str) -> &str {
    let path = normalized(path);
    let name = path.rsplit('/').find(|part| !part.is_empty());
    name.unwrap_or(path)
}

/// The folder a clone of this address gets (`getCloneDirectoryName`). Empty if it names none.
#[must_use]
pub fn clone_name(url: &str) -> &str {
    let url = url.trim().split(['?', '#']).next().unwrap_or_default();
    let (has_host, path) = match url.split_once("://") {
        Some((scheme, path)) => (
            !(scheme.eq_ignore_ascii_case("file") && path.starts_with('/')),
            path,
        ),
        // `user@host:owner/repository`
        None => (
            url.split('/')
                .next()
                .is_some_and(|first| first.contains('@') && first.contains(':')),
            url,
        ),
    };
    let mut parts = path
        .split(['/', '\\', ':'])
        .filter(|part| !part.trim().is_empty());
    let count = parts.clone().count();
    let last = parts.next_back().unwrap_or_default().trim();
    let port = count == 2 && last.chars().all(|one| one.is_ascii_digit());
    if has_host && (count < 2 || port) {
        return "";
    }
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name == "." || name == ".." {
        ""
    } else {
        name
    }
}

/// Where a clone of `url` goes at first (`getCloneDirectoryPath`). `repository` names it where
/// there are no host folders: the address itself, or what the host calls the repository.
#[must_use]
pub fn destination(base: Option<&str>, url: &str, repository: &str, host_folders: bool) -> String {
    let base = initial(base);
    let folders = host_folders.then(|| clone_layout::repository_path(url));
    let mut name = folders
        .flatten()
        .unwrap_or_else(|| clone_name(repository).to_owned());
    if base.ends_with('\\') {
        name = name.replace('/', "\\");
    }
    format!("{base}{name}")
}

/// `project.create` for a folder, which is made if it is not there.
#[must_use]
pub fn create(command: &str, project: &str, path: &str) -> Call {
    let payload = json!({
        "type": "project.create",
        "commandId": command,
        "projectId": project,
        "title": title(path),
        "workspaceRoot": normalized(path),
        "createWorkspaceRootIfMissing": true,
        "defaultModelSelection": null,
    });
    Call::change("projects.mutate", payload)
}

/// `projectClone.start`: answers when the project exists and the clone has begun.
#[must_use]
pub fn clone(project: &str, now: Millis, url: &str, destination: &str) -> Call {
    let created = jiff::Timestamp::from_millisecond(now).unwrap_or_default();
    let payload = json!({
        "projectId": project,
        "title": title(destination),
        "createdAt": created.to_string(),
        "remoteUrl": url.trim(),
        "destinationPath": normalized(destination),
    });
    Call::change("projectClone.start", payload)
}

/// Pins or unpins a project, puts it away or brings it back; `what` is `pinned` or `archived`.
#[must_use]
pub fn organize(command: &str, project: &str, what: &str, on: bool) -> Call {
    let mut payload = json!({
        "type": "project.update", "commandId": command, "projectId": project,
    });
    payload[what] = Value::Bool(on);
    Call::change("projects.mutate", payload)
}

/// Gives a project another name.
#[must_use]
pub fn rename(command: &str, project: &str, title: &str) -> Call {
    let payload = json!({
        "type": "project.update", "commandId": command, "projectId": project, "title": title,
    });
    Call::change("projects.mutate", payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_walked() {
        assert_eq!(initial(None), "~/");
        assert_eq!(initial(Some("code")), "~/code/");
        assert_eq!(initial(Some("/srv/work")), "/srv/work/");
        assert_eq!(folder_of("~/code/lig"), "~/code/");
        assert_eq!(leaf("~/code/lig"), "lig");
        assert_eq!(into("~/code/lig", "lighthouse"), "~/code/lighthouse/");
        assert_eq!(up("~/code/").as_deref(), Some("~/"));
        assert_eq!(up("~/"), None);
        assert_eq!(up("/srv/").as_deref(), Some("/"));
        assert_eq!(up("/"), None);
        assert!(is_path("./x") && !is_path("lamp"));
        assert_eq!(title("~/code/lighthouse/"), "lighthouse");
    }

    #[test]
    fn the_listing_is_narrowed() {
        let folder = |name: &str| Folder {
            name: name.into(),
            path: format!("/w/{name}"),
        };
        let all = [
            folder(".cache"),
            folder("tide-map"),
            folder("map"),
            folder("Maps"),
        ];
        let names = |leaf: &str| {
            let found = narrowed(&all, leaf);
            found
                .iter()
                .map(|one| one.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(""), ["tide-map", "map", "Maps"]);
        assert_eq!(names("map"), ["map", "Maps", "tide-map"]);
        assert_eq!(names(".c"), [".cache"]);
    }

    #[test]
    fn a_clone_is_named_after_its_repository() {
        assert_eq!(
            clone_name("https://github.com/talialabs/talia.git"),
            "talia"
        );
        assert_eq!(clone_name("git@github.com:talialabs/talia"), "talia");
        assert_eq!(clone_name("ssh://git@host/x/y/"), "y");
        assert_eq!(clone_name("file:///srv/repo.git"), "repo");
        assert_eq!(clone_name("https://github.com"), "");
        let url = "https://h/o/r.git";
        assert_eq!(destination(Some("code"), url, url, false), "~/code/r");
    }

    #[test]
    fn the_contract_reads_what_is_asked() {
        let create = create("command:1", "project:1", "~/code/tide-map/");
        assert_eq!(create.payload["title"], "tide-map");
        assert_eq!(create.payload["workspaceRoot"], "~/code/tide-map");
        let clone = clone("project:1", 0, " https://h/o/r.git ", "~/r");
        assert_eq!(clone.payload["createdAt"], "1970-01-01T00:00:00Z");
        assert_eq!(clone.payload["remoteUrl"], "https://h/o/r.git");
    }
}
