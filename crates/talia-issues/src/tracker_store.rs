//! Which scopes of a standalone tracker each project reads, and the accounts
//! added beside a tracker's first (`persistence/IssueTrackerBindings.ts`).

use indexmap::IndexMap;
use rusqlite::params;
use serde::Serialize;
use talia_store::{Error, Store};

/// `IssueTrackerProjectBinding`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBinding {
    pub tracker: String,
    /// `None` for the tracker's first account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Where new issues are filed.
    pub scope: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub additional_scopes: Vec<String>,
}

impl ProjectBinding {
    pub fn scopes(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.scope).chain(&self.additional_scopes)
    }
}

/// The bindings by project: all of them, or one project's.
pub async fn bindings(
    store: &Store,
    project: Option<&str>,
) -> Result<IndexMap<String, ProjectBinding>, Error> {
    let project = project.map(str::to_owned);
    store
        .read(move |conn| {
            let mut statement = conn.prepare(
                "SELECT project_id, tracker, account_id, scope, additional_scopes
                 FROM issue_tracker_bindings WHERE ?1 IS NULL OR project_id = ?1
                 ORDER BY project_id",
            )?;
            let mut rows = statement.query([project])?;
            let mut found = IndexMap::new();
            while let Some(row) = rows.next()? {
                let additional: String = row.get(4)?;
                found.insert(
                    row.get(0)?,
                    ProjectBinding {
                        tracker: row.get(1)?,
                        account_id: row.get(2)?,
                        scope: row.get(3)?,
                        additional_scopes: serde_json::from_str(&additional).map_err(|error| {
                            rusqlite::Error::ToSqlConversionFailure(error.into())
                        })?,
                    },
                );
            }
            Ok(found)
        })
        .await
}

/// Saves a project's binding; `None` unbinds it.
pub async fn bind(
    store: &Store,
    project: &str,
    binding: Option<ProjectBinding>,
    updated_at: String,
) -> Result<(), Error> {
    let project = project.to_owned();
    store
        .write(move |tx| {
            match binding {
                None => tx.execute(
                    "DELETE FROM issue_tracker_bindings WHERE project_id = ?1",
                    [project],
                )?,
                Some(binding) => tx.execute(
                    "INSERT INTO issue_tracker_bindings
                       (project_id, tracker, account_id, scope, additional_scopes, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (project_id) DO UPDATE SET tracker = excluded.tracker,
                       account_id = excluded.account_id, scope = excluded.scope,
                       additional_scopes = excluded.additional_scopes,
                       updated_at = excluded.updated_at",
                    params![
                        project,
                        binding.tracker,
                        binding.account_id,
                        binding.scope,
                        talia_json::to_string(&binding.additional_scopes).map_err(|error| {
                            rusqlite::Error::ToSqlConversionFailure(error.into())
                        })?,
                        updated_at,
                    ],
                )?,
            };
            Ok::<_, Error>(())
        })
        .await
}

/// Unbinds every project of one account and forgets an added account. The
/// first account has no row.
pub async fn remove_account(
    store: &Store,
    tracker: &str,
    account: Option<&str>,
) -> Result<(), Error> {
    let tracker = tracker.to_owned();
    let account = account.map(str::to_owned);
    store
        .write(move |tx| {
            tx.execute(
                "DELETE FROM issue_tracker_bindings WHERE tracker = ?1 AND account_id IS ?2",
                params![tracker, account],
            )?;
            if let Some(account) = account {
                tx.execute(
                    "DELETE FROM issue_tracker_accounts WHERE tracker = ?1 AND account_id = ?2",
                    params![tracker, account],
                )?;
            }
            Ok::<_, Error>(())
        })
        .await
}

/// The added accounts as `(tracker, account)`, the oldest first.
pub async fn accounts(store: &Store) -> Result<Vec<(String, String)>, Error> {
    store
        .read(|conn| {
            let mut statement = conn.prepare(
                "SELECT tracker, account_id FROM issue_tracker_accounts
                 ORDER BY created_at, account_id",
            )?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
}

pub async fn add_account(
    store: &Store,
    tracker: &str,
    account: &str,
    created_at: String,
) -> Result<(), Error> {
    let tracker = tracker.to_owned();
    let account = account.to_owned();
    store
        .write(move |tx| {
            tx.execute(
                "INSERT INTO issue_tracker_accounts (tracker, account_id, created_at)
                 VALUES (?1, ?2, ?3)",
                params![tracker, account, created_at],
            )?;
            Ok::<_, Error>(())
        })
        .await
}
