//! Files ticked as viewed on a host that keeps no ticks of its own: this
//! server keeps them, each with the blob the head had when it was ticked
//! (`pullRequestViewedFiles.ts` and `PullRequestFilesViewed.ts`). Bitbucket is
//! the one such host whose pages offer it here.

use std::collections::HashMap;

use rusqlite::params;
use serde_json::{Value, json};
use talia_prims::DateTimeUtc;
use talia_store::{Error, Store};

use crate::answers::About;
use crate::bitbucket::{Bitbucket, BitbucketError};
use crate::bitbucket_page::{repository_path, unavailable};
use crate::diff::file_revisions;
use crate::list::{Listing, Repository};

/// The most ticks one read gives.
const MOST: usize = 500;
/// How long the blobs of a head are taken for what they were read as.
const REVISIONS_MS: i64 = 60_000;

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
    /// `pullRequests.filesViewed` or `setFilesViewed` of a Bitbucket pull
    /// request's scope: its reader's, by the account signed in.
    async fn bitbucket_scope(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        number: u64,
        operation: &str,
    ) -> Result<Scope, Value> {
        // Without the account the ticks would be nobody's, and not found again.
        let viewer = self.bitbucket_viewer(api, &repository.host).await;
        Ok(Scope {
            provider: "bitbucket",
            host: repository.host.clone(),
            repository: format!("{}/{}", repository.host, repository.name.to_lowercase()),
            number: number.cast_signed(),
            viewer: viewer.map_err(|error| unavailable(&error, operation))?,
        })
    }

    /// The blob of each of `paths` at the head, as far as the diff says; a path
    /// that a whole diff does not have is empty, which says it is gone.
    async fn bitbucket_revisions(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        number: u64,
        paths: &[&str],
    ) -> Result<HashMap<String, String>, BitbucketError> {
        let key = format!("bitbucket revisions {} {number}", repository.key());
        let read = match self.held(&key, REVISIONS_MS, REVISIONS_MS) {
            Some(held) => held,
            None => {
                let path = repository_path(&repository.name)?;
                let body = api
                    .get(&format!("{path}/pullrequests/{number}/diff"))
                    .await?;
                let revisions = file_revisions(&String::from_utf8_lossy(&body.bytes));
                let read = json!({ "revisions": revisions, "whole": !body.truncated });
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

    pub(crate) async fn bitbucket_files_viewed(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        const OPERATION: &str = "filesViewed";
        let number = input["number"].as_u64().unwrap_or_default();
        let scope = self
            .bitbucket_scope(api, repository, number, OPERATION)
            .await?;
        let store = self.store.as_ref().ok_or_else(|| unkept(OPERATION))?;
        let listed = listed(store, scope).await;
        let (marks, truncated) = listed.map_err(|_| unkept(OPERATION))?;
        let revisions = if marks.is_empty() {
            HashMap::new()
        } else {
            let paths: Vec<&str> = marks.iter().map(|(path, _)| path.as_str()).collect();
            let read = self.bitbucket_revisions(api, repository, number, &paths);
            read.await.unwrap_or_else(|error| {
                tracing::warn!(
                    error = error.tag(),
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

    pub(crate) async fn bitbucket_set_files_viewed(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        const OPERATION: &str = "setFilesViewed";
        let number = input["number"].as_u64().unwrap_or_default();
        // One press at a time, so that a slow one cannot undo a later one.
        let turn = self.flight(format!("ticks {} {number}", repository.key()));
        let _turn = turn.lock().await;
        let scope = self
            .bitbucket_scope(api, repository, number, OPERATION)
            .await?;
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
            let read = self.bitbucket_revisions(api, repository, number, &unsaid);
            read.await.unwrap_or_else(|error| {
                tracing::warn!(
                    error = error.tag(),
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
