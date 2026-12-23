//! The ticks of the hosts that keep none, in upstream's table
//! `pull_request_files_viewed`: one row a file, under the account that reads,
//! with what the head held of the file then. A file that has changed since is
//! `dismissed`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_prims::DateTimeUtc;
use talia_store::Store;

use crate::act::Refused;
use crate::diff::unquoted;
use crate::forgejo::{ForgejoCli, ForgejoError};
use crate::gitlab::Glab;
use crate::gitlab_act::{Call, failed};
use crate::list::{Listing, Repository, lock};

/// The most ticks of one pull request that are answered.
const ROWS: usize = 500;
/// How many paths one GraphQL request asks of a GitLab.
const BLOB_PATHS: usize = 100;
const BLOBS_QUERY: &str = "query($fullPath: ID!, $ref: String!, $paths: [String!]!) {
  project(fullPath: $fullPath) {
    repository {
      blobs(ref: $ref, paths: $paths) {
        nodes { path oid }
      }
    }
  }
}";
const UNREACHABLE: &str =
    "This environment could not reach its record of which files you have seen.";

/// The forge that says who reads and what the head holds.
pub(crate) enum Forge<'a> {
    GitLab(&'a Glab),
    Forgejo(&'a ForgejoCli),
}

impl Forge<'_> {
    fn provider(&self) -> &'static str {
        match self {
            Forge::GitLab(_) => "gitlab",
            Forge::Forgejo(_) => "forgejo",
        }
    }
}

/// Which rows are one pull request's, to one reader.
struct Scope {
    provider: &'static str,
    host: String,
    repository: String,
    number: i64,
    viewer: String,
}

/// A repository as the table names it (`repositoryKeyFromRemote`): its host
/// without a port, and its path, in small letters.
fn repository_key(repository: &Repository) -> String {
    let host = &repository.host;
    let bare = match host.rsplit_once(':') {
        Some((bare, port)) if port.bytes().all(|b| b.is_ascii_digit()) => bare,
        _ => host,
    };
    let name = repository.name.to_lowercase();
    let name = name.strip_suffix(".git").unwrap_or(&name);
    format!("{}/{name}", bare.to_lowercase())
}

impl Listing {
    async fn scope(
        &self,
        forge: &Forge<'_>,
        repository: &Repository,
        input: &Value,
        operation: &str,
    ) -> Result<Scope, Refused> {
        let viewer = match forge {
            Forge::GitLab(glab) => self
                .gitlab_viewer(glab, repository)
                .await
                .map_err(|error| failed(error, operation))?,
            Forge::Forgejo(gt) => self
                .forgejo_viewer(gt, repository)
                .await
                .map_err(|error| Refused(crate::forgejo_page::unavailable(&error, operation)))?,
        };
        Ok(Scope {
            provider: forge.provider(),
            host: repository.host.clone(),
            repository: repository_key(repository),
            number: input["number"].as_i64().unwrap_or_default(),
            viewer,
        })
    }

    fn record(&self, operation: &str) -> Result<&Store, Refused> {
        self.ticks
            .as_ref()
            .ok_or_else(|| Refused::say(operation, UNREACHABLE))
    }

    /// `pullRequests.filesViewed` of a host that keeps no ticks.
    pub(crate) async fn kept_viewed(
        &self,
        forge: Forge<'_>,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Refused> {
        let operation = "filesViewed";
        let store = self.record(operation)?;
        let scope = self.scope(&forge, repository, input, operation).await?;
        let marks = store.read(move |conn| {
            let mut rows = conn.prepare(
                "SELECT path, revision FROM pull_request_files_viewed
                 WHERE provider = ?1 AND host = ?2 AND repository = ?3
                   AND number = ?4 AND viewer = ?5
                 ORDER BY path LIMIT ?6",
            )?;
            let limit = i64::try_from(ROWS + 1).unwrap_or(i64::MAX);
            let found = rows.query_map(
                (
                    scope.provider,
                    &scope.host,
                    &scope.repository,
                    scope.number,
                    &scope.viewer,
                    limit,
                ),
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )?;
            found
                .collect::<Result<Vec<_>, _>>()
                .map_err(talia_store::Error::from)
        });
        let marks: Result<Vec<(String, Option<String>)>, talia_store::Error> = marks.await;
        let mut marks = marks.map_err(|_| Refused::say(operation, UNREACHABLE))?;
        let truncated = marks.len() > ROWS;
        marks.truncate(ROWS);
        let paths: Vec<&str> = marks.iter().map(|(path, _)| path.as_str()).collect();
        // What the head holds could not be read: every tick stands.
        let head = self.head_blobs(&forge, repository, input, &paths).await;
        let files: Vec<Value> = marks
            .iter()
            .map(|(path, revision)| {
                let now = head.as_ref().and_then(|head| head.get(path));
                let changed = revision
                    .as_ref()
                    .is_some_and(|then| now.is_some_and(|now| now != then));
                let state = if changed { "dismissed" } else { "viewed" };
                json!({ "path": path, "state": state })
            })
            .collect();
        Ok(json!({ "files": files, "truncated": truncated }))
    }

    /// `pullRequests.setFilesViewed` of a host that keeps no ticks.
    pub(crate) async fn keep_viewed(
        &self,
        forge: Forge<'_>,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Refused> {
        let operation = "setFilesViewed";
        let store = self.record(operation)?.clone();
        // One press after another: a slower one must not undo a later one.
        let gate = {
            let key = format!("{} {}", repository.key(), input["number"]);
            let mut gates = lock(&self.tick_gates);
            gates.retain(|_, gate| Arc::strong_count(gate) > 1);
            Arc::clone(gates.entry(key).or_default())
        };
        let _turn = gate.lock().await;
        let scope = self.scope(&forge, repository, input, operation).await?;
        let files = input["files"].as_array().map_or(&[][..], Vec::as_slice);
        let unread: Vec<&str> = files
            .iter()
            .filter(|file| file["viewed"] == true && file["revision"].as_str().is_none())
            .filter_map(|file| file["path"].as_str())
            .collect();
        let head = self.head_blobs(&forge, repository, input, &unread).await;
        // What the reader was shown wins over the head of now.
        let ticks: Vec<(String, Option<String>, bool)> = files
            .iter()
            .filter_map(|file| {
                let path = file["path"].as_str()?;
                let revision = file["revision"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| head.as_ref()?.get(path).cloned());
                Some((path.to_owned(), revision, file["viewed"] == true))
            })
            .collect();
        let at = DateTimeUtc::from_millis(self.clock.now_millis())
            .map(|at| at.to_string())
            .unwrap_or_default();
        let written = store.write(move |tx| {
            for (path, revision, viewed) in &ticks {
                let key = (
                    scope.provider,
                    &scope.host,
                    &scope.repository,
                    scope.number,
                    &scope.viewer,
                    path,
                );
                if *viewed {
                    tx.execute(
                        "INSERT INTO pull_request_files_viewed
                           (provider, host, repository, number, viewer, path, revision, viewed_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                         ON CONFLICT (provider, host, repository, number, viewer, path)
                         DO UPDATE SET revision = excluded.revision, viewed_at = excluded.viewed_at",
                        (key.0, key.1, key.2, key.3, key.4, key.5, revision, &at),
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM pull_request_files_viewed
                         WHERE provider = ?1 AND host = ?2 AND repository = ?3
                           AND number = ?4 AND viewer = ?5 AND path = ?6",
                        key,
                    )?;
                }
            }
            Ok::<_, talia_store::Error>(())
        });
        let written: Result<(), talia_store::Error> = written.await;
        written.map_err(|_| Refused::say(operation, UNREACHABLE))
    }

    /// What the head holds of each of `paths` (`getFileRevisions`): empty for
    /// a file it no longer has, and left out where the host did not say.
    /// `None` when it could not be read.
    async fn head_blobs(
        &self,
        forge: &Forge<'_>,
        repository: &Repository,
        input: &Value,
        paths: &[&str],
    ) -> Option<HashMap<String, String>> {
        if paths.is_empty() {
            return Some(HashMap::new());
        }
        let number = input["number"].as_u64().unwrap_or_default();
        match forge {
            Forge::GitLab(glab) => gitlab_revisions(glab, repository, number, paths).await,
            Forge::Forgejo(gt) => forgejo_revisions(gt, repository, number, paths).await.ok(),
        }
    }
}

async fn gitlab_revisions(
    glab: &Glab,
    repository: &Repository,
    number: u64,
    paths: &[&str],
) -> Option<HashMap<String, String>> {
    let call = Call {
        glab,
        repository,
        number,
        operation: "filesViewed",
    };
    let [_, head, _] = call.diff_refs().await.ok()?;
    let mut revisions = HashMap::new();
    for some in paths.chunks(BLOB_PATHS) {
        let variables = json!({ "fullPath": repository.name, "ref": head, "paths": some });
        let (root, host) = (repository.root.as_str(), repository.host.as_str());
        let answer = glab
            .graphql(root, host, BLOBS_QUERY, variables)
            .await
            .ok()?;
        let project = answer.get("data")?.get("project")?;
        let Some(nodes) = project["repository"]["blobs"]["nodes"].as_array() else {
            continue;
        };
        let found: HashSet<&str> = nodes
            .iter()
            .filter_map(|node| node["path"].as_str())
            .collect();
        for node in nodes {
            if let (Some(path), Some(oid)) = (node["path"].as_str(), node["oid"].as_str()) {
                revisions.insert(path.to_owned(), oid.to_owned());
            }
        }
        for path in some.iter().filter(|path| !found.contains(*path)) {
            revisions.insert((*path).to_owned(), String::new());
        }
    }
    Some(revisions)
}

async fn forgejo_revisions(
    gt: &ForgejoCli,
    repository: &Repository,
    number: u64,
    paths: &[&str],
) -> Result<HashMap<String, String>, ForgejoError> {
    let (root, host) = (repository.root.as_str(), repository.host.as_str());
    let target = gt.target(root, host, &repository.name).await?;
    let path = format!("{}/pulls/{number}.diff", target.repository);
    let reply = gt.api(root, &target, "GET", &path, None).await?;
    let mut revisions = diff_revisions(&reply.body);
    for path in paths {
        revisions.entry((*path).to_owned()).or_default();
    }
    Ok(revisions)
}

/// One file's section of a patch, as far as its first hunk.
#[derive(Default)]
struct Entry {
    old: Option<String>,
    new: Option<String>,
    revision: Option<String>,
    deleted: bool,
}

impl Entry {
    fn into_revision(self) -> Option<(String, String)> {
        let path = if self.deleted {
            self.old
        } else {
            self.new.or(self.old)
        };
        Some((path.filter(|path| !path.is_empty())?, self.revision?))
    }
}

fn side(token: &str, prefix: &str) -> Option<String> {
    let path = unquoted(token);
    path.strip_prefix(prefix).map(str::to_owned)
}

/// The two names of a `diff --git` line. Unquoted names with spaces are
/// ambiguous, so equal sides are preferred; a rename says both again.
fn header_paths(rest: &str) -> (Option<String>, Option<String>) {
    let both = |old: &str, new: &str| (side(old, "a/"), side(new, "b/"));
    if rest.starts_with('"') {
        let mut escaped = false;
        let end = rest.char_indices().skip(1).find(|&(_, c)| {
            let closes = c == '"' && !escaped;
            escaped = c == '\\' && !escaped;
            closes
        });
        return match end {
            Some((end, _)) if rest[end + 1..].starts_with(' ') => {
                both(&rest[..=end], &rest[end + 2..])
            }
            _ => (None, None),
        };
    }
    if rest.ends_with('"') {
        return match rest.find('"') {
            Some(opens) if rest[..opens].ends_with(' ') => both(&rest[..opens - 1], &rest[opens..]),
            _ => (None, None),
        };
    }
    if !rest.starts_with("a/") {
        return (None, None);
    }
    let splits: Vec<usize> = rest.match_indices(" b/").map(|(at, _)| at).collect();
    let chosen = splits
        .iter()
        .find(|&&at| rest.get(2..at) == Some(&rest[at + 3..]))
        .or_else(|| splits.first().filter(|_| splits.len() == 1));
    match chosen {
        Some(&at) => (
            rest.get(2..at).map(str::to_owned),
            Some(rest[at + 3..].to_owned()),
        ),
        None => (None, None),
    }
}

/// The blob the head has of each file of a patch, by its path at the head (at
/// the base for a deletion). Files without an `index` line are left out
/// (`parseDiffFileRevisions`).
fn diff_revisions(patch: &str) -> HashMap<String, String> {
    let named = |rest: &str, prefix: &str| {
        let token = rest.split('\t').next().unwrap_or(rest);
        (token != "/dev/null").then(|| {
            let path = unquoted(token);
            path.strip_prefix(prefix).unwrap_or(&path).to_owned()
        })
    };
    let mut revisions = HashMap::new();
    let mut entry: Option<Entry> = None;
    let mut in_body = false;
    for line in patch.split('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            revisions.extend(entry.take().and_then(Entry::into_revision));
            let (old, new) = header_paths(rest);
            entry = Some(Entry {
                old,
                new,
                ..Entry::default()
            });
            in_body = false;
            continue;
        }
        let Some(entry) = entry.as_mut().filter(|_| !in_body) else {
            continue;
        };
        if line.starts_with("@@") {
            in_body = true;
        } else if let Some(rest) = line.strip_prefix("index ") {
            entry.revision = rest
                .split_once("..")
                .and_then(|(_, after)| after.split(' ').next())
                .filter(|head| !head.is_empty())
                .map(str::to_owned);
        } else if line.starts_with("deleted file mode") {
            entry.deleted = true;
        } else if let Some(rest) = line
            .strip_prefix("copy from ")
            .or_else(|| line.strip_prefix("rename from "))
        {
            entry.old = Some(unquoted(rest));
        } else if let Some(rest) = line
            .strip_prefix("copy to ")
            .or_else(|| line.strip_prefix("rename to "))
        {
            entry.new = Some(unquoted(rest));
        } else if let Some(rest) = line.strip_prefix("--- ") {
            entry.old = named(rest, "a/");
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            entry.new = named(rest, "b/");
            entry.deleted |= entry.new.is_none();
        }
    }
    revisions.extend(entry.and_then(Entry::into_revision));
    revisions
}

#[cfg(test)]
mod tests {
    use super::diff_revisions;

    #[test]
    fn the_head_blob_of_each_file_is_read_from_a_patch() {
        let patch = "diff --git a/a b b/a b\nindex 111..222 100644\n--- a/a b\t\n+++ b/a b\t\n\
                     @@ -1 +1 @@\n-index 9..9\n+x\n\
                     diff --git a/gone b/gone\ndeleted file mode 100644\nindex 333..000\n\
                     --- a/gone\n+++ /dev/null\n\
                     diff --git a/old b/new\nsimilarity index 90%\nrename from old\nrename to new\n\
                     index 444..555 100644\n\
                     diff --git \"a/q\\ttab\" \"b/q\\ttab\"\nindex 1..2\n\
                     diff --git a/mode b/mode\nold mode 100644\nnew mode 100755\n";
        let mut found: Vec<(String, String)> = diff_revisions(patch).into_iter().collect();
        found.sort();
        let expected = [
            ("a b", "222"),
            ("gone", "000"),
            ("new", "555"),
            ("q\ttab", "2"),
        ];
        assert_eq!(found, expected.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }
}
