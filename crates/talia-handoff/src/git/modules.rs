//! Submodules as a move may carry them: what `.gitmodules` declares, which
//! names, paths and addresses are taken, and what the sender's checkouts must
//! hold before they are left behind (`HandoffGit.ts`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::lfs;
use super::run::Repo;
use crate::refusal::Refusal;

pub(super) const MAX_DEPTH: usize = 16;

/// The path of a submodule, and the commit a tree or index names for it.
pub(super) type Gitlinks = BTreeMap<String, String>;

pub(super) struct Declaration {
    pub name: String,
    url: Option<String>,
    invalid: Option<String>,
    /// `update = none`.
    pub update_none: bool,
}

pub(super) type Declarations = BTreeMap<String, Declaration>;

impl Declaration {
    /// The address, of a declaration that may be used.
    pub fn url(&self, display: &str) -> Result<&str, Refusal> {
        match (&self.invalid, &self.url) {
            (None, Some(url)) => Ok(url),
            (invalid, _) => Err(Refusal::refused(invalid.clone().unwrap_or_else(|| {
                format!("Submodule {display} in .gitmodules is missing a valid URL.")
            }))),
        }
    }

    /// The address as written, without a word on whether it may be used.
    pub fn written_url(&self) -> Option<&str> {
        self.url.as_deref().filter(|_| self.invalid.is_none())
    }
}

/// A segment that any system could read as `.git`.
fn is_metadata(segment: &str) -> bool {
    segment
        .trim_end_matches(['.', ' '])
        .eq_ignore_ascii_case(".git")
}

fn normalize_path(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.contains('\\')
        || raw.chars().any(|it| it.is_ascii_control())
    {
        return None;
    }
    let mut segments = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || is_metadata(segment) {
            return None;
        }
        segments.push(segment);
    }
    (!segments.is_empty()).then(|| segments.join("/"))
}

fn is_safe_name(name: &str) -> bool {
    !name.chars().any(|it| it.is_ascii_control())
        && !name.contains('\\')
        && !name
            .split('/')
            .any(|segment| matches!(segment, "" | "." | "..") || is_metadata(segment))
}

/// An address that git cannot take for an option.
pub(super) fn is_safe_url(url: &str) -> bool {
    !url.is_empty() && !url.starts_with('-') && !url.chars().any(|it| it.is_ascii_control())
}

fn is_relative(url: &str) -> bool {
    url.starts_with("./") || url.starts_with("../")
}

/// `path.resolve`, of two paths as text.
fn resolve_path(base: &Path, raw: &str) -> String {
    let mut whole = PathBuf::from("/");
    for part in base.join(raw).components() {
        match part {
            Component::Normal(name) => whole.push(name),
            Component::ParentDir => {
                whole.pop();
            }
            _ => {}
        }
    }
    whole.to_string_lossy().into_owned()
}

/// `host:path`, git's short form of an SSH address.
fn scp_like(base: &str) -> Option<(&str, &str)> {
    let colon = base.find(':')?;
    let host = &base[..colon];
    let drive = host.len() == 1
        && host.chars().all(|it| it.is_ascii_alphabetic())
        && base[colon + 1..].starts_with(['/', '\\']);
    (!host.is_empty() && !host.contains(['/', '\\']) && !drive)
        .then(|| (&base[..=colon], &base[colon + 1..]))
}

fn has_scheme(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.starts_with(|it: char| it.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|it| it.is_ascii_alphanumeric() || matches!(it, '+' | '.' | '-'))
    })
}

/// A `./` or `../` address against the repository's own remote.
pub(super) fn resolve_url(base: Option<&str>, raw: &str, repo_root: &Path) -> Option<String> {
    if !is_relative(raw) {
        return Some(raw.to_owned());
    }
    let base = base?;
    if has_scheme(base) {
        let slash = if base.ends_with('/') { "" } else { "/" };
        let base = url::Url::parse(&format!("{base}{slash}")).ok()?;
        return base.join(raw).ok().map(Into::into);
    }
    if let Some((host, path)) = scp_like(base) {
        let absolute = path.starts_with('/');
        let mut segments: Vec<&str> = path
            .split('/')
            .filter(|it| !it.is_empty() && *it != ".")
            .collect();
        for segment in raw.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    if segments.pop().is_none() && !absolute {
                        return None;
                    }
                }
                other => segments.push(other),
            }
        }
        let joined = segments.join("/");
        if absolute {
            return Some(format!("{host}/{joined}"));
        }
        return (!segments.is_empty()).then(|| format!("{host}{joined}"));
    }
    let base = resolve_path(repo_root, base);
    Some(resolve_path(Path::new(&base), raw))
}

/// The address a declared one stands for here, or a refusal.
pub(super) fn declared_url(
    base: Option<&str>,
    raw: &str,
    display: &str,
    repo_root: &Path,
) -> Result<String, Refusal> {
    if is_relative(raw) && base.is_none() {
        return Err(Refusal::refused(format!(
            "Submodule {display} uses a relative URL, but this repository has no remote configured."
        )));
    }
    resolve_url(base, raw, repo_root)
        .filter(|url| is_safe_url(url))
        .ok_or_else(|| Refusal::refused(format!("Submodule {display} has an invalid URL.")))
}

/// `.gitmodules` of `rev`, by submodule path.
pub(super) async fn declarations(
    repo: &Repo,
    dir: &Path,
    rev: &str,
) -> Result<Declarations, Refusal> {
    let unread = || Refusal::refused("Could not read .gitmodules.");
    let args = ["ls-tree", "-z", "--full-tree", rev, "--", ".gitmodules"];
    let entry = repo.run(dir, &args).await?;
    if entry.stdout.is_empty() {
        return Ok(Declarations::new());
    }
    if !entry.stdout.starts_with("100644 blob ") && !entry.stdout.starts_with("100755 blob ") {
        return Err(Refusal::refused(".gitmodules must be a regular file."));
    }
    let blob = format!("{rev}:.gitmodules");
    let args = [
        "config",
        "--null",
        "--blob",
        &blob,
        "--get-regexp",
        "^submodule\\..*\\.(path|url|update)$",
    ];
    let listed = repo.answer(dir, &args).await?;
    if listed.exit_code == 1 && listed.stdout.is_empty() {
        return Ok(Declarations::new());
    }
    if listed.exit_code != 0 || listed.stdout_truncated {
        return Err(unread());
    }
    parse_declarations(&listed.stdout)
}

fn parse_declarations(listed: &str) -> Result<Declarations, Refusal> {
    #[derive(Default)]
    struct Read<'a> {
        name: &'a str,
        path: Option<&'a str>,
        url: Option<&'a str>,
        update: Option<&'a str>,
    }
    // By name, in the order of the file.
    let mut named: Vec<Read<'_>> = Vec::new();
    for record in listed.split('\0') {
        let Some((key, value)) = record.split_once('\n') else {
            continue;
        };
        let Some((name, field)) = key
            .strip_prefix("submodule.")
            .and_then(|rest| rest.rsplit_once('.'))
            .filter(|(name, _)| !name.is_empty())
        else {
            continue;
        };
        let at = named.iter().position(|it| it.name == name);
        let at = at.unwrap_or_else(|| {
            named.push(Read {
                name,
                ..Read::default()
            });
            named.len() - 1
        });
        match field {
            "path" => named[at].path = Some(value),
            "url" => named[at].url = Some(value),
            "update" => named[at].update = Some(value),
            _ => {}
        }
    }
    let mut by_path = Declarations::new();
    for read in named {
        let Some(path) = read.path else {
            continue;
        };
        let name = read.name;
        let path = normalize_path(path).ok_or_else(|| {
            Refusal::refused(format!(
                "Submodule {name} has an invalid path in .gitmodules."
            ))
        })?;
        let url = read.url.filter(|url| is_safe_url(url));
        let invalid = if by_path.contains_key(&path) {
            Some(format!(
                "Submodule {path} is declared more than once in .gitmodules."
            ))
        } else if !is_safe_name(name) {
            Some(format!(
                "Submodule {path} has an invalid name in .gitmodules."
            ))
        } else if url.is_none() {
            Some(format!(
                "Submodule {path} in .gitmodules is missing a valid URL."
            ))
        } else {
            None
        };
        let declaration = Declaration {
            name: name.to_owned(),
            url: url.map(str::to_owned),
            update_none: invalid.is_none() && read.update == Some("none"),
            invalid,
        };
        by_path.insert(path, declaration);
    }
    Ok(by_path)
}

/// The submodule commits a tree names.
pub(super) async fn tree_gitlinks(
    repo: &Repo,
    dir: &Path,
    tree: &str,
) -> Result<Gitlinks, Refusal> {
    let args = ["ls-tree", "-r", "-z", "--full-tree", tree];
    let entries = repo.records(dir, &args, 0).await?;
    let links = entries.iter().filter_map(|entry| {
        let (about, path) = entry.strip_prefix("160000 ")?.split_once('\t')?;
        let commit = about.split(' ').nth(1)?;
        Some((path.to_owned(), commit.to_owned()))
    });
    Ok(links.collect())
}

/// What the index holds that a snapshot must not hide.
#[derive(Default)]
pub(super) struct Indexed {
    pub staged: Gitlinks,
    pub unmerged: BTreeSet<String>,
    pub unmerged_files: BTreeSet<String>,
    /// Assume-unchanged or skip-worktree entries, which keep no true stat
    /// cache.
    pub flagged: bool,
}

pub(super) async fn indexed(repo: &Repo, top: &Path) -> Result<Indexed, Refusal> {
    let args = ["ls-files", "-v", "--stage", "-z", "--full-name"];
    let mut found = Indexed::default();
    for record in repo.records(top, &args, 0).await? {
        found.flagged |= !record.starts_with('H');
        let Some((header, path)) = record.get(2..).and_then(|it| it.split_once('\t')) else {
            continue;
        };
        let mut header = header.split(' ');
        let (Some(mode), Some(commit), Some(stage)) = (header.next(), header.next(), header.next())
        else {
            continue;
        };
        if mode != "160000" {
            if stage != "0" {
                found.unmerged_files.insert(path.to_owned());
            }
        } else if stage != "0" {
            found.unmerged.insert(path.to_owned());
        } else {
            found.staged.insert(path.to_owned(), commit.to_owned());
        }
    }
    Ok(found)
}

/// Refuses a staged submodule change the working tree does not show, which
/// the snapshot would lose.
pub(super) fn require_staged_in_tree(
    tip: &Gitlinks,
    staged: &Gitlinks,
    tree: &Gitlinks,
) -> Result<(), Refusal> {
    let paths: BTreeSet<&String> = tip.keys().chain(staged.keys()).chain(tree.keys()).collect();
    for path in paths {
        let now = staged.get(path);
        if now == tip.get(path) || now == tree.get(path) {
            continue;
        }
        return Err(Refusal::refused(match now {
            None => format!(
                "Submodule {path} is staged for removal while its directory remains. Remove the directory or commit the removal, then move again."
            ),
            Some(_) => format!(
                "Submodule {path} has a staged commit change that differs from its working tree. Commit it or update the submodule checkout, then move again."
            ),
        }));
    }
    Ok(())
}

pub(super) fn under(prefix: &str, path: &str) -> String {
    match prefix {
        "" => path.to_owned(),
        prefix => format!("{prefix}/{path}"),
    }
}

/// Whether a move would leave files of `dir` behind.
fn holds_files(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Where the sender's checkout is checked.
pub(super) struct Level<'a> {
    pub dir: &'a Path,
    /// The path of `dir` from the root checkout.
    pub prefix: &'a str,
    pub depth: usize,
}

/// Each submodule of a checkout is committed, pushed and declared, so that the
/// other machine can fetch it (`verifyTreeGitlinks`). `tip` is what the commit
/// already had, at the root only.
pub(super) async fn verify_gitlinks(
    repo: &Repo,
    level: Level<'_>,
    gitlinks: &Gitlinks,
    declared: &Declarations,
    tip: Option<&Gitlinks>,
) -> Result<(), Refusal> {
    for (path, commit) in gitlinks {
        let dir = level.dir.join(path);
        let display = under(level.prefix, path);
        let has_git = dir.join(".git").try_exists().unwrap_or(true);
        match declared.get(path) {
            None => {
                if has_git || tip.is_some_and(|tip| tip.get(path) != Some(commit)) {
                    return Err(Refusal::refused(format!(
                        "{display} is an embedded git repository without a .gitmodules entry. Remove it or add it as a submodule, then move again."
                    )));
                }
            }
            Some(declaration) => {
                declaration.url(&display)?;
                if has_git {
                    let expected = level.prefix.is_empty().then_some(commit.as_str());
                    let own = Level {
                        dir: &dir,
                        prefix: &display,
                        depth: level.depth,
                    };
                    Box::pin(verify_clean(repo, own, expected)).await?;
                    continue;
                }
            }
        }
        if holds_files(&dir) {
            return Err(Refusal::refused(format!(
                "Submodule {display} is not initialized but contains files that would be left behind. Remove or move them, then move again."
            )));
        }
    }
    Ok(())
}

/// `level` is the submodule itself.
async fn verify_clean(
    repo: &Repo,
    level: Level<'_>,
    expected: Option<&str>,
) -> Result<(), Refusal> {
    let Level { dir, prefix, depth } = level;
    if depth > MAX_DEPTH {
        return Err(Refusal::refused(format!(
            "Submodule nesting at {prefix} is too deep to move."
        )));
    }
    let head = ["rev-parse", "--verify", "HEAD"];
    if let Some(expected) = expected {
        let found = repo.answer(dir, &head).await?;
        if found.exit_code != 0 || found.stdout.trim() != expected {
            return Err(Refusal::refused(format!(
                "Submodule {prefix} changed while preparing the move. Try moving again."
            )));
        }
    }
    lfs::require_none(repo, dir, "HEAD").await?;
    let nested = tree_gitlinks(repo, dir, "HEAD").await?;
    if !nested.is_empty() {
        let declared = declarations(repo, dir, "HEAD").await?;
        let own = Level {
            dir,
            prefix,
            depth: depth + 1,
        };
        verify_gitlinks(repo, own, &nested, &declared, None).await?;
    }
    let args = [
        "--no-optional-locks",
        "-c",
        // A stash header is not a change in the working tree.
        "status.showStash=false",
        "status",
        "--porcelain=v2",
        "-z",
        "--ignore-submodules=none",
        "--untracked-files=normal",
    ];
    let status = repo.var("GIT_OPTIONAL_LOCKS", "0").run(dir, &args).await?;
    if !status.stdout.is_empty() || status.stdout_truncated {
        if let Some(file) = repo.as_stored(dir, &[]).await?.first() {
            return Err(Refusal::refused(format!(
                "Submodule {prefix} has changes, or only seems to: {} is still as Git stores it since the last move. Set up its Git filter {}, delete the file and check it out again, commit and push what else changed there, then move again.",
                file.path.display(),
                file.filter
            )));
        }
        return Err(Refusal::refused(format!(
            "Submodule {prefix} has uncommitted changes. Commit and push them in the submodule, then move again."
        )));
    }
    // A remote-tracking branch has it, or the other machine cannot.
    let args = ["rev-list", "-n", "1", "HEAD", "--not", "--remotes"];
    let unpushed = repo.answer(dir, &args).await?;
    if unpushed.exit_code != 0 || !unpushed.stdout.trim().is_empty() {
        let commit = match expected {
            Some(commit) => commit.to_owned(),
            None => repo.out(dir, &head).await?,
        };
        let short = commit.get(..12).unwrap_or(&commit);
        return Err(Refusal::refused(format!(
            "Submodule {prefix} is at commit {short}, which is not on any remote tracking branch. Push the submodule commits (or fetch/unshallow its remote branches), then move again."
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_resolve_as_git_and_upstream_do() {
        let root = Path::new("/work/repo");
        let resolved = |base, raw| resolve_url(Some(base), raw, root);
        let is = |base, raw, want: &str| assert_eq!(resolved(base, raw).as_deref(), Some(want));
        is(
            "https://host/team/app.git",
            "../lib.git",
            "https://host/team/lib.git",
        );
        is(
            "ssh://git@host/team/app",
            "./lib",
            "ssh://git@host/team/app/lib",
        );
        is(
            "git@host:team/app.git",
            "../lib.git",
            "git@host:team/lib.git",
        );
        is("git@host:/srv/app.git", "../../lib", "git@host:/lib");
        is("/srv/git/app.git", "../lib.git", "/srv/git/lib.git");
        is("../other/app", "../lib", "/work/other/lib");
        is("anything", "https://elsewhere/x", "https://elsewhere/x");
        assert_eq!(resolved("git@host:app", "../../lib"), None);
        assert_eq!(resolve_url(None, "../lib", root), None);
    }

    #[test]
    fn a_declaration_that_leaves_the_checkout_is_not_taken() {
        for path in ["/etc", "../up", "a/.git/b", "a/.GIT. /b", "a\\b", ""] {
            assert_eq!(normalize_path(path), None, "{path:?}");
        }
        assert_eq!(normalize_path("./a//b").as_deref(), Some("a/b"));
        for name in ["", "/a", "a/", "../a", "a/.git", "a\\b", "a\n"] {
            assert!(!is_safe_name(name), "{name:?}");
        }
        assert!(!is_safe_url("-oProxyCommand=x"));
        let listed = "submodule.a.path\nlib\0submodule.a.url\n-x\0submodule.b.path\nb\0submodule.b.url\nu\0submodule.c.path\nb\0submodule.c.url\nu\0";
        let declared = parse_declarations(listed).unwrap();
        let why = |path| declared[path].url(path).unwrap_err().message;
        assert_eq!(
            why("lib"),
            "Submodule lib in .gitmodules is missing a valid URL."
        );
        assert_eq!(
            why("b"),
            "Submodule b is declared more than once in .gitmodules."
        );
    }
}
