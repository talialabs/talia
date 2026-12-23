//! Files ticked as viewed on a host that keeps no ticks of its own
//! (GitLab, Bitbucket, Forgejo and Gitea, Azure DevOps): this server keeps them, each
//! with the blob the head had when it was ticked
//! (`pullRequestViewedFiles.ts` and `PullRequestFilesViewed.ts`).

use std::collections::{HashMap, HashSet};

use rusqlite::params;
use serde_json::{Value, json};
use talia_prims::DateTimeUtc;
use talia_store::{Error, Store};

use crate::answers::About;
use crate::azure_page::{self, AzurePages};
use crate::bitbucket::{Bitbucket, waited_for};
use crate::bitbucket_page::{self, repository_path};
use crate::diff::file_revisions;
use crate::forgejo::ForgejoCli;
use crate::forgejo_page;
use crate::gitlab::Glab;
use crate::gitlab_act::{Call, failed};
use crate::list::{Listing, Repository};

/// The most ticks one read gives.
const MOST: usize = 500;
/// How long the blobs of a head are taken for what they were read as.
const REVISIONS_MS: i64 = 60_000;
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

/// A host that keeps no ticks, as far as they need it.
#[derive(Clone, Copy)]
pub(crate) enum Ticking<'a> {
    GitLab(&'a Glab),
    Bitbucket(&'a Bitbucket),
    Forgejo(&'a ForgejoCli),
    Azure(&'a AzurePages),
}

/// The blob of each file the head changes, and whether those are all of them.
type Blobs = (HashMap<String, String>, bool);

impl Ticking<'_> {
    /// Upstream's name for the host's provider.
    fn kind(self) -> &'static str {
        match self {
            Self::GitLab(_) => "gitlab",
            Self::Bitbucket(_) => "bitbucket",
            Self::Forgejo(_) => "forgejo",
            Self::Azure(_) => "azure-devops",
        }
    }

    /// The account signed in, or the error of `operation`. Somebody waits for
    /// it also where the read is not otherwise waited for.
    async fn viewer(
        self,
        listing: &Listing,
        repository: &Repository,
        operation: &str,
    ) -> Result<String, Value> {
        match self {
            Self::GitLab(glab) => {
                let read = listing.gitlab_viewer(glab, repository).await;
                read.map_err(|error| failed(error, operation).0)
            }
            Self::Bitbucket(api) => {
                let read = waited_for(listing.bitbucket_viewer(api, &repository.host)).await;
                read.map_err(|error| bitbucket_page::unavailable(&error, operation))
            }
            Self::Forgejo(gt) => {
                let read = listing.forgejo_viewer(gt, repository).await;
                read.map_err(|error| forgejo_page::unavailable(&error, operation))
            }
            Self::Azure(pages) => {
                let read = listing.azure_viewer(pages, &repository.host, &repository.root);
                read.await
                    .map_err(|error| azure_page::unavailable(error, operation))
            }
        }
    }

    /// The blobs of the head, or what went wrong, for the log. GitLab is asked
    /// about `paths` alone, so its answer is never the whole list.
    async fn blobs(
        self,
        repository: &Repository,
        number: u64,
        paths: &[&str],
    ) -> Result<Blobs, String> {
        match self {
            Self::GitLab(glab) => {
                let read = gitlab_revisions(glab, repository, number, paths).await;
                let read = read.ok_or("the blobs could not be read")?;
                Ok((read, false))
            }
            Self::Bitbucket(api) => {
                let path = repository_path(&repository.name).map_err(|error| error.tag())?;
                let diff = api.get(&format!("{path}/pullrequests/{number}/diff")).await;
                let diff = diff.map_err(|error| error.tag())?;
                let blobs = file_revisions(&String::from_utf8_lossy(&diff.bytes));
                Ok((blobs, !diff.truncated))
            }
            Self::Forgejo(gt) => {
                let patch = forgejo_page::patch(gt, repository, number).await;
                let patch = patch.map_err(|error| error.to_string())?;
                Ok((file_revisions(&patch), true))
            }
            Self::Azure(pages) => {
                let blobs = pages.head_blobs(&repository.root, number).await;
                blobs.map_err(|error| error.to_string())
            }
        }
    }
}

/// What the head has of each of `paths` (`getFileRevisions`): empty for a file
/// it no longer has, and left out where the host did not say.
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

/// A repository as the table names it (`repositoryKeyFromRemote`): its host
/// without a port, and its path without `.git`, in small letters.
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

/// Whose ticks, of which pull request, as the table names them.
#[derive(Clone)]
struct Scope {
    provider: &'static str,
    host: String,
    repository: String,
    number: i64,
    viewer: String,
}

/// A file and the blob it was ticked at; `None` where that is not known.
type Mark = (String, Option<String>);

fn unkept(operation: &str) -> Value {
    json!({
        "_tag": "PullRequestOperationError",
        "operation": operation,
        "detail": "This environment could not reach its record of which files you have seen.",
    })
}

async fn listed(store: &Store, scope: Scope) -> Result<(Vec<Mark>, bool), Error> {
    let read = store.read(move |conn| -> Result<Vec<Mark>, Error> {
        let mut statement = conn.prepare(
            "SELECT path, revision FROM pull_request_files_viewed
             WHERE provider = ?1 AND host = ?2 AND repository = ?3 AND number = ?4 AND viewer = ?5
             ORDER BY path LIMIT ?6",
        )?;
        let asked = params![
            scope.provider,
            scope.host,
            scope.repository,
            scope.number,
            scope.viewer,
            MOST as i64 + 1,
        ];
        let rows = statement.query_map(asked, |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    });
    let mut marks = read.await?;
    let truncated = marks.len() > MOST;
    marks.truncate(MOST);
    Ok((marks, truncated))
}

/// Ticks (with their blob) and unticks (`None`) the files, all or none.
async fn keep(
    store: &Store,
    scope: Scope,
    files: Vec<(String, Option<Option<String>>)>,
    at: String,
) -> Result<(), Error> {
    let written = store.write(move |tx| -> Result<(), Error> {
        for (path, ticked) in &files {
            match ticked {
                Some(revision) => tx.execute(
                    "INSERT INTO pull_request_files_viewed
                       (provider, host, repository, number, viewer, path, revision, viewed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT (provider, host, repository, number, viewer, path)
                     DO UPDATE SET revision = excluded.revision, viewed_at = excluded.viewed_at",
                    params![
                        scope.provider,
                        scope.host,
                        scope.repository,
                        scope.number,
                        scope.viewer,
                        path,
                        revision,
                        at
                    ],
                )?,
                None => tx.execute(
                    "DELETE FROM pull_request_files_viewed
                     WHERE provider = ?1 AND host = ?2 AND repository = ?3 AND number = ?4
                       AND viewer = ?5 AND path = ?6",
                    params![
                        scope.provider,
                        scope.host,
                        scope.repository,
                        scope.number,
                        scope.viewer,
                        path
                    ],
                )?,
            };
        }
        Ok(())
    });
    written.await
}

impl Listing {
    /// The host of `input`'s pull request, where this server keeps its ticks.
    pub(crate) async fn ticked_here(&self, input: &Value) -> Option<(Ticking<'_>, Repository)> {
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            return Some((Ticking::GitLab(glab), repository));
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            return Some((Ticking::Bitbucket(api), repository));
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            return Some((Ticking::Forgejo(gt), repository));
        }
        let (pages, repository) = self.on_azure(input).await?;
        Some((Ticking::Azure(pages), repository))
    }

    /// Whose ticks of which pull request: the reader's, by the account signed
    /// in.
    async fn ticks_of(
        &self,
        host: Ticking<'_>,
        repository: &Repository,
        number: u64,
        operation: &str,
    ) -> Result<Scope, Value> {
        // Without the account the ticks would be nobody's, and not found again.
        let viewer = host.viewer(self, repository, operation).await?;
        // Upstream's `project.remote`: only Azure DevOps has a key of its own.
        let remote = match (host, &repository.keyed) {
            (Ticking::Azure(_), Some(keyed)) => keyed.clone(),
            _ => repository_key(repository),
        };
        Ok(Scope {
            provider: host.kind(),
            host: repository.host.clone(),
            repository: remote,
            number: number.cast_signed(),
            viewer,
        })
    }

    /// The blob of each of `paths` at the head, as far as the host says; a
    /// path that a whole list does not have is empty, which says it is gone.
    async fn blobs_at_head(
        &self,
        host: Ticking<'_>,
        repository: &Repository,
        number: u64,
        paths: &[&str],
    ) -> Result<HashMap<String, String>, String> {
        let mut key = format!("{} revisions {} {number}", host.kind(), repository.key());
        // An answer about some paths is held for those alone.
        if matches!(host, Ticking::GitLab(_)) {
            key = format!("{key} {paths:?}");
        }
        let read = match self.held(&key, REVISIONS_MS, REVISIONS_MS) {
            Some(held) => held,
            None => {
                let (revisions, whole) = host.blobs(repository, number, paths).await?;
                let read = json!({ "revisions": revisions, "whole": whole });
                let about = About::of(repository, number);
                self.hold_about(key, about, read.clone());
                read
            }
        };
        let revision = |path: &str| match read["revisions"][path].as_str() {
            Some(revision) => Some(revision.to_owned()),
            None => (read["whole"] == true).then(String::new),
        };
        Ok(paths
            .iter()
            .filter_map(|path| Some(((*path).to_owned(), revision(path)?)))
            .collect())
    }

    pub(crate) async fn files_viewed_here(
        &self,
        host: Ticking<'_>,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        const OPERATION: &str = "filesViewed";
        let number = input["number"].as_u64().unwrap_or_default();
        let scope = self.ticks_of(host, repository, number, OPERATION).await?;
        let store = self.store.as_ref().ok_or_else(|| unkept(OPERATION))?;
        let listed = listed(store, scope).await;
        let (marks, truncated) = listed.map_err(|_| unkept(OPERATION))?;
        let revisions = if marks.is_empty() {
            HashMap::new()
        } else {
            let paths: Vec<&str> = marks.iter().map(|(path, _)| path.as_str()).collect();
            let read = self.blobs_at_head(host, repository, number, &paths);
            read.await.unwrap_or_else(|error| {
                tracing::warn!(
                    error,
                    "reporting viewed files without what the head has of them"
                );
                HashMap::new()
            })
        };
        let files: Vec<Value> = marks
            .iter()
            .map(|(path, ticked)| {
                let changed = ticked
                    .as_ref()
                    .is_some_and(|ticked| revisions.get(path).is_some_and(|now| now != ticked));
                let state = if changed { "dismissed" } else { "viewed" };
                json!({ "path": path, "state": state })
            })
            .collect();
        Ok(json!({ "files": files, "truncated": truncated }))
    }

    pub(crate) async fn set_files_viewed_here(
        &self,
        host: Ticking<'_>,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        const OPERATION: &str = "setFilesViewed";
        let number = input["number"].as_u64().unwrap_or_default();
        // One press at a time, so that a slow one cannot undo a later one.
        let turn = self.flight(format!("ticks {} {number}", repository.key()));
        let _turn = turn.lock().await;
        let scope = self.ticks_of(host, repository, number, OPERATION).await?;
        let store = self.store.as_ref().ok_or_else(|| unkept(OPERATION))?;
        let files = input["files"].as_array().map_or(&[][..], Vec::as_slice);
        // What was shown says which blob; of the others the head is asked.
        let unsaid: Vec<&str> = files
            .iter()
            .filter(|file| file["viewed"] == true && file["revision"].as_str().is_none())
            .filter_map(|file| file["path"].as_str())
            .collect();
        let revisions = if unsaid.is_empty() {
            HashMap::new()
        } else {
            let read = self.blobs_at_head(host, repository, number, &unsaid);
            read.await.unwrap_or_else(|error| {
                tracing::warn!(
                    error,
                    "recording viewed files without what the head has of them"
                );
                HashMap::new()
            })
        };
        let files = files
            .iter()
            .filter_map(|file| {
                let path = file["path"].as_str()?;
                let ticked = (file["viewed"] == true).then(|| {
                    let shown = file["revision"].as_str().map(str::to_owned);
                    shown.or_else(|| revisions.get(path).cloned())
                });
                Some((path.to_owned(), ticked))
            })
            .collect();
        let at = DateTimeUtc::now(self.clock.as_ref()).format_iso();
        let kept = keep(store, scope, files, at).await;
        kept.map_err(|_| unkept(OPERATION))
    }
}
