//! The issue trackers that somebody has to sign in to again. Their keys are not
//! copied; the added accounts and which project reads what are.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use talia_store::{Error, Store};

/// One sign-in that the copy lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    /// `linear`, `jira`.
    pub tracker: String,
    /// Which added account, counted from 1 in the order the settings list them.
    /// `None` for the tracker's first. The source stores no names for them: the
    /// tracker says a name once its key is there.
    pub added: Option<usize>,
    /// The titles of the projects that read it.
    pub projects: Vec<String>,
}

/// The trackers whose first account has a key in the source. Only the names of
/// the files are looked at: upstream's `issueTrackerSecretName` has the tracker
/// in base64url.
fn first_accounts(source_state: &Path) -> Vec<String> {
    let entries = fs::read_dir(source_state.join("secrets"));
    let entries = entries.into_iter().flatten().flatten();
    let tracker = |name: &str| {
        let kind = name.strip_prefix("issue-tracker-")?;
        let kind = kind.strip_suffix("-token.bin")?;
        // An added account's name has more in it, and no tracker decodes from that.
        if kind.contains("-account-") {
            return None;
        }
        String::from_utf8(URL_SAFE_NO_PAD.decode(kind).ok()?).ok()
    };
    entries
        .filter_map(|entry| tracker(entry.file_name().to_str()?))
        .collect()
}

/// The sign-ins of the upgraded copy in `store`, by tracker, the first account
/// before the added ones.
pub(crate) async fn read(store: &Store, source_state: &Path) -> Result<Vec<SignIn>, Error> {
    let first = first_accounts(source_state);
    store
        .read(move |conn| -> Result<Vec<SignIn>, Error> {
            // By tracker, then the account's place; 0 is the first account.
            let mut found: BTreeMap<(String, usize), Vec<String>> = BTreeMap::new();
            for tracker in first {
                found.entry((tracker, 0)).or_default();
            }
            let mut places = BTreeMap::new();
            let mut accounts = conn.prepare(
                "SELECT tracker, account_id FROM issue_tracker_accounts
                 ORDER BY tracker, created_at, account_id",
            )?;
            let mut rows = accounts.query([])?;
            while let Some(row) = rows.next()? {
                let (tracker, account): (String, String) = (row.get(0)?, row.get(1)?);
                let before = found.range((tracker.clone(), 1)..=(tracker.clone(), usize::MAX));
                let place = before.count() + 1;
                found.entry((tracker.clone(), place)).or_default();
                places.insert((tracker, account), place);
            }
            let mut bindings = conn.prepare(
                "SELECT bindings.tracker, bindings.account_id, projects.title
                 FROM issue_tracker_bindings AS bindings
                 JOIN projection_projects AS projects USING (project_id)
                 WHERE projects.deleted_at IS NULL
                 ORDER BY projects.title",
            )?;
            let mut rows = bindings.query([])?;
            while let Some(row) = rows.next()? {
                let tracker: String = row.get(0)?;
                let account: Option<String> = row.get(1)?;
                let place = match account {
                    None => Some(0),
                    Some(account) => places.get(&(tracker.clone(), account)).copied(),
                };
                // One of an account that is gone reads nothing.
                if let Some(place) = place {
                    found.entry((tracker, place)).or_default().push(row.get(2)?);
                }
            }
            Ok(found
                .into_iter()
                .map(|((tracker, place), projects)| SignIn {
                    tracker,
                    added: (place > 0).then_some(place),
                    projects,
                })
                .collect())
        })
        .await
}
