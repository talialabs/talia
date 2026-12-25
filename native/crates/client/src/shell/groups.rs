//! The projects of every paired server, those of one repository as one, as the web app groups them
//! (`buildProjectGroups`, `packages/client-runtime/src/state/projectGrouping.ts`), by the
//! grouping rule of each checkout.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::thread_pulls::identity::Identity;
use crate::wire::Project;

/// The keys of this device's choices, as the web app's client settings have them.
pub const MODE: &str = "sidebarProjectGroupingMode";
pub const OVERRIDES: &str = "sidebarProjectGroupingOverrides";
/// The mode switching grouping on goes back to (`t3code:last-enabled-project-grouping-mode`).
pub const LAST_MODE: &str = "lastEnabledProjectGroupingMode";

/// What a checkout joins by (`SidebarProjectGroupingMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Every checkout of the repository.
    #[default]
    Repository,
    /// Those at the same folder of the repository.
    RepositoryPath,
    /// None: it is a project of its own.
    Separate,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Repository, Mode::RepositoryPath, Mode::Separate];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Mode::Repository => "repository",
            Mode::RepositoryPath => "repository_path",
            Mode::Separate => "separate",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Mode::Repository => "Group by repository",
            Mode::RepositoryPath => "Group by repository path",
            Mode::Separate => "Keep separate",
        }
    }

    #[must_use]
    pub fn of_id(id: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.id() == id)
    }
}

/// This device's choice: the rule of every checkout, and of some by their [`checkout_key`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    pub mode: Mode,
    pub overrides: BTreeMap<String, Mode>,
}

impl Rules {
    /// From what is kept under [`MODE`] and [`OVERRIDES`].
    #[must_use]
    pub fn read(mode: &Value, overrides: &Value) -> Rules {
        let own = overrides.as_object().into_iter().flatten();
        Rules {
            mode: mode.as_str().and_then(Mode::of_id).unwrap_or_default(),
            overrides: own
                .filter_map(|(key, one)| Some((key.clone(), Mode::of_id(one.as_str()?)?)))
                .collect(),
        }
    }

    fn of(&self, checkout: &str) -> Mode {
        self.overrides.get(checkout).copied().unwrap_or(self.mode)
    }
}

/// What a checkout's rule is kept under: its server and folder (`derivePhysicalProjectKey`).
#[must_use]
pub fn checkout_key(server: &str, workspace_root: &str) -> String {
    format!("{server}:{}", normalized(workspace_root))
}

/// A project and the server it is of. Two servers may both have a project of one id.
#[derive(Clone, Copy, Debug)]
pub struct Member<'a> {
    pub server: &'a str,
    pub project: &'a Arc<Project>,
}

/// The projects that are copies of one repository, or one project that is no other's.
#[derive(Debug)]
pub struct Group<'a> {
    pub(crate) key: String,
    /// What the list of projects calls it.
    pub label: String,
    /// The one that stands for it, where one has to.
    pub representative: Member<'a>,
    /// In the order of the servers and of each server's projects.
    pub members: Vec<Member<'a>>,
    /// Of each folder the project that speaks for it, in the order of the folders.
    pub(crate) places: Vec<Member<'a>>,
}

impl Group<'_> {
    /// What the group is remembered by on this device.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Copies on other servers may disagree: then it is pinned.
    #[must_use]
    pub fn pinned(&self) -> bool {
        self.places.iter().any(|one| one.project.pinned)
    }

    /// Every copy of it was put away.
    #[must_use]
    pub fn archived(&self) -> bool {
        self.places.iter().all(|one| one.project.archived)
    }

    /// What a row of a thread of this member calls its project: the group's name, but its own
    /// where it is only a folder of the repository (`projectDisplayNameByKey`, `Sidebar.tsx`).
    #[must_use]
    pub fn title_of<'a>(&'a self, member: Member<'a>) -> &'a str {
        match is_subfolder(&self.key, member.project) {
            true => &member.project.title,
            false => &self.label,
        }
    }
}

/// `lists` is each server's id (its environment's) with its projects. `preferred` is the server
/// whose checkout stands for a group, the one on the screen.
pub fn groups<'a>(
    lists: impl IntoIterator<Item = (&'a str, &'a [Arc<Project>])>,
    preferred: &str,
    rules: &Rules,
) -> Vec<Group<'a>> {
    let all = lists.into_iter().flat_map(|(server, projects)| {
        let projects = projects.iter();
        projects.map(move |project| Member { server, project })
    });
    grouped(all, preferred, rules, |_| false)
}

/// The group of the projects without a repository or folder of their own. No key of a repository
/// has a NUL.
const SCRATCH: &str = "\0no-project";

/// The same of projects in any order, which is that of the groups. Those that are `scratch`, the
/// folder of threads without a project, are one on all servers (`groupScratchProjects`).
pub fn grouped<'a>(
    projects: impl IntoIterator<Item = Member<'a>>,
    preferred: &str,
    rules: &Rules,
    scratch: impl Fn(Member<'a>) -> bool,
) -> Vec<Group<'a>> {
    // The projects of one server at one folder are one place (`resolvePhysicalProjects`).
    let mut places: Vec<(String, Vec<Member<'a>>)> = Vec::new();
    for member in projects {
        let key = checkout_key(member.server, &member.project.workspace_root);
        match places.iter_mut().find(|(known, _)| *known == key) {
            Some((_, members)) => members.push(member),
            None => places.push((key, vec![member])),
        }
    }
    let mut grouped: Vec<(String, Vec<Place<'a>>)> = Vec::new();
    for (physical, members) in places {
        let Some(winner) = members.iter().copied().max_by_key(|one| freshness(*one)) else {
            continue;
        };
        let identity = winner.project.repository_identity.as_ref().or_else(|| {
            let identified = members.iter().copied();
            let identified = identified.filter(|one| one.project.repository_identity.is_some());
            identified
                .max_by_key(|one| freshness(*one))
                .and_then(|one| one.project.repository_identity.as_ref())
        });
        let mode = rules.of(&physical);
        let key = if scratch(winner) {
            SCRATCH.to_owned()
        } else {
            // A folder with a repository has its identity and its place in it (`selectProjectIdentitySource`).
            identity
                .filter(|_| mode != Mode::Separate)
                .and_then(|identity| {
                    let key = grouping_key(identity);
                    if key.is_empty() || key.contains('\0') {
                        return None;
                    }
                    let folder = &winner.project.workspace_root;
                    Some(match relative(Some(identity), folder) {
                        Some(path) if mode == Mode::RepositoryPath && !path.is_empty() => {
                            format!("{key}::{path}")
                        }
                        _ => key.to_owned(),
                    })
                })
                .unwrap_or(physical)
        };
        let place = Place {
            winner,
            identity,
            all: members,
        };
        match grouped.iter_mut().find(|(known, _)| *known == key) {
            Some((_, places)) => places.push(place),
            None => grouped.push((key, vec![place])),
        }
    }
    grouped
        .into_iter()
        .filter_map(|(key, places)| group(key, places, preferred))
        .collect()
}

/// The [`checkout_key`] of a member's folder.
pub(crate) fn place(member: Member<'_>) -> String {
    checkout_key(member.server, &member.project.workspace_root)
}

struct Place<'a> {
    /// The newest of the projects at this folder: it speaks for the folder.
    winner: Member<'a>,
    identity: Option<&'a Identity>,
    all: Vec<Member<'a>>,
}

fn group<'a>(key: String, places: Vec<Place<'a>>, preferred: &str) -> Option<Group<'a>> {
    // One that was put away stands for none while another is there.
    let open = places.iter().any(|place| !place.winner.project.archived);
    let winners = || {
        let winners = places.iter().map(|place| place.winner);
        winners.filter(move |one| !(open && one.project.archived))
    };
    let representative = default_of(winners().filter(|one| one.server == preferred))
        .or_else(|| default_of(winners()))?;
    let label = match places.len() {
        _ if key == SCRATCH => "No project".to_owned(),
        1 => representative.project.title.clone(),
        _ => label(&key, representative.project, &places),
    };
    Some(Group {
        key,
        label,
        representative,
        places: places.iter().map(|place| place.winner).collect(),
        members: places.into_iter().flat_map(|place| place.all).collect(),
    })
}

/// The checkout at the top of the repository, else the first (`selectGroupDefaultProject`).
fn default_of<'a>(members: impl Iterator<Item = Member<'a>>) -> Option<Member<'a>> {
    let members: Vec<Member> = members.collect();
    let root = members.iter().find(|one| {
        let identity = one.project.repository_identity.as_ref();
        relative(identity, &one.project.workspace_root).as_deref() == Some("")
    });
    root.or_else(|| members.first()).copied()
}

fn freshness(member: Member<'_>) -> (&str, &str) {
    (&member.project.updated_at, &member.project.id)
}

/// `repositoryGroupingKeyOf`.
fn grouping_key(identity: &Identity) -> &str {
    let origin = identity.origin.as_ref();
    origin.map_or(&identity.canonical_key, |origin| &origin.canonical_key)
}

/// `repositoryGroupingDisplayNameOf`.
fn display_name(identity: &Identity) -> Option<&str> {
    match &identity.origin {
        Some(origin) => Some(
            origin
                .display_name
                .as_deref()
                .unwrap_or(&origin.canonical_key),
        ),
        None => identity.display_name.as_deref(),
    }
}

/// The one name the values agree on, if they do (`uniqueNonEmptyValues`).
fn only<'a>(values: impl Iterator<Item = &'a str>) -> Result<Option<&'a str>, Vec<&'a str>> {
    let mut unique: Vec<&str> = Vec::new();
    for value in values.map(str::trim) {
        if !value.is_empty() && !unique.contains(&value) {
            unique.push(value);
        }
    }
    match unique[..] {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        _ => Err(unique),
    }
}

/// `deriveProjectGroupLabel`.
fn label(key: &str, representative: &Project, places: &[Place<'_>]) -> String {
    let renamed = places.iter().filter(|place| {
        let project = place.winner.project;
        let folder = place.identity.is_some_and(|identity| {
            grouping_key(identity) == key
                && relative(Some(identity), &project.workspace_root)
                    .is_some_and(|path| !path.is_empty())
        });
        project.has_custom_title && !folder
    });
    if let Ok(Some(title)) = only(renamed.map(|place| place.winner.project.title.as_str())) {
        return title.to_owned();
    }
    let identities = || places.iter().filter_map(|place| place.identity);
    let shown = only(identities().filter_map(display_name));
    let named = only(identities().filter_map(|identity| identity.name.as_deref()));
    let titles = only(
        places
            .iter()
            .map(|place| place.winner.project.title.as_str()),
    );
    if let Ok(Some(title)) = titles {
        let has = |values: &Result<Option<&str>, Vec<&str>>| match values {
            Ok(one) => *one == Some(title),
            Err(several) => several.contains(&title),
        };
        let custom = places
            .iter()
            .any(|place| place.winner.project.has_custom_title);
        if custom || (!has(&shown) && !has(&named)) {
            return title.to_owned();
        }
    }
    if let Ok(Some(name)) = shown {
        return name.to_owned();
    }
    if let Ok(Some(name)) = named {
        return name.to_owned();
    }
    let identity = representative.repository_identity.as_ref();
    identity
        .filter(|identity| grouping_key(identity) == key)
        .and_then(|identity| display_name(identity).or(identity.name.as_deref()))
        .unwrap_or(&representative.title)
        .to_owned()
}

fn is_subfolder(key: &str, project: &Project) -> bool {
    project
        .repository_identity
        .as_ref()
        .is_some_and(|identity| {
            grouping_key(identity) == key
                && relative(Some(identity), &project.workspace_root)
                    .is_some_and(|path| !path.is_empty())
        })
}

/// Whether two members of a group are the same folder of the repository. Those that are not are
/// projects of their own, each with its name.
#[must_use]
pub fn same_folder(one: &Project, other: &Project) -> bool {
    let place = |project: &Project| {
        let identity = project.repository_identity.as_ref();
        relative(identity, &project.workspace_root).unwrap_or_default()
    };
    place(one) == place(other)
}

/// Where in its repository a folder is: `""` at its top (`deriveRepositoryRelativeProjectPath`).
fn relative(identity: Option<&Identity>, folder: &str) -> Option<String> {
    let root = identity?.root_path.as_deref()?.trim();
    if root.is_empty() {
        return None;
    }
    let folder = normalized(folder);
    // Git for Windows reports a UNC root as `//server/share`.
    let unc = root.strip_prefix("//").filter(|rest| {
        let mut parts = rest.split(['/', '\\']);
        let host = parts.next().is_some_and(|host| !host.is_empty());
        host && parts.next().is_some_and(|share| !share.is_empty())
    });
    let root = match unc {
        Some(rest) if folder.starts_with(r"\\") => normalized(&format!(r"\\{rest}")),
        _ => normalized(root),
    };
    if folder.is_empty() || root.is_empty() {
        return None;
    }
    if folder == root {
        return Some(String::new());
    }
    let windows = is_windows(&root) || (!root.starts_with('/') && root.contains('\\'));
    let separator = if windows { '\\' } else { '/' };
    let prefix = match root.ends_with(separator) {
        true => root,
        false => format!("{root}{separator}"),
    };
    let path = folder.strip_prefix(&prefix)?;
    Some(match windows {
        true => path.replace('\\', "/"),
        false => path.to_owned(),
    })
}

/// A drive or UNC path (`isWindowsAbsolutePath`).
fn is_windows(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), None | Some(b'/' | b'\\'));
    drive || path.starts_with(r"\\")
}

/// `normalizeProjectPathForComparison` (`packages/shared/src/path.ts`).
pub(crate) fn normalized(path: &str) -> String {
    let path = path.trim();
    let bytes = path.as_bytes();
    let root = matches!(path, "/" | "\\")
        || (bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            && matches!(bytes[2], b'/' | b'\\');
    let bare = bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let mut path = path.to_owned();
    if !path.is_empty() && !root && !bare {
        let trimmed = match path.starts_with('/') {
            true => path.trim_end_matches('/'),
            false => path.trim_end_matches(['/', '\\']),
        };
        if !trimmed.is_empty() {
            let drive = trimmed.len() == 2 && trimmed.ends_with(':');
            path = match drive && trimmed.starts_with(|c: char| c.is_ascii_alphabetic()) {
                true => format!(r"{trimmed}\"),
                false => trimmed.to_owned(),
            };
        }
    }
    match is_windows(&path) {
        true => path.replace('/', "\\").to_lowercase(),
        false => path,
    }
}
