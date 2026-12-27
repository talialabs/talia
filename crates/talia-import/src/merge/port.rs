//! The import as the rest of the server asks for it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::{AppImport, AppImportLook, AppImported, Cause, cause};

use super::keys::Allowed;
use super::{Look, Merger};
use crate::report::plain;

pub(super) struct Port {
    merger: Arc<Merger>,
    usual: Option<PathBuf>,
    allowed: Arc<Allowed>,
}

impl Port {
    pub fn new(merger: Arc<Merger>, usual: Option<PathBuf>, allowed: Arc<Allowed>) -> Self {
        Self {
            merger,
            usual,
            allowed,
        }
    }

    /// Whether `home` is the one that the app showed the person when they let the
    /// API keys come, not another that an agent names.
    fn is_usual(&self, home: &Path) -> bool {
        let usual = self.usual.as_deref().map(crate::resolved);
        matches!(usual, Some(Ok(usual)) if usual == home)
    }
}

/// What the agent is told of the keys before it.
const COPIES_KEYS: &str = "\nThe person has chosen in the app that these API keys come too, each \
    where talia has the same entry without one. talia copies them itself, and you are not shown \
    one. Sign-ins, tokens and passwords do not come.";
const NO_KEYS: &str = "\nThe person has chosen in the app that API keys come too, but the other \
    app has none that can be copied.\n";

/// Why nothing is imported when the person agreed to keys and has given them to
/// another thread since, or taken them back.
const CHANGED: &str = "Nothing was imported: whether API keys come too was changed in the app \
    meanwhile. Look again, and ask again.";

/// How many keys are named in the question. All of them are in the report.
const NAMED: usize = 6;

/// Where a key can be that nobody finds, or that is of no use when it is cut out.
const UNLESS: &str = "unless one is written into a chat, a command, an address or a workflow, or \
    into a variable that does not look like a key";

/// `1 thread`, `3 threads`
pub(super) fn many(count: usize, one: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {one}s"),
    }
}

/// What the person says yes or no to.
fn question(look: &Look, keys: Option<&[String]>) -> String {
    let new = look.projects.iter().filter(|one| one.becomes == "new");
    let mut comes = vec![
        many(look.threads_new, "thread"),
        many(new.count(), "new project"),
    ];
    if !look.schedules.is_empty() {
        let schedules = many(look.schedules.len(), "scheduled task");
        comes.push(format!("{schedules} (switched off)"));
    }
    let goes_on = match &look.cut_off {
        Some(_) => " This goes on with an import that was cut off.",
        None => "",
    };
    let keys = match keys {
        None => format!("Keys and sign-ins do not come, {UNLESS}."),
        Some([]) => format!(
            "There is no API key that could come. Other keys and sign-ins do not, {UNLESS}."
        ),
        Some(keys) => {
            let mut names: Vec<String> = keys.iter().take(NAMED).map(|key| plain(key)).collect();
            if keys.len() > NAMED {
                names.push(format!("and {} more", keys.len() - NAMED));
            }
            format!(
                "API keys come too, as you chose: up to {} ({}). One that talia has already stays. \
                 Sign-ins, tokens and passwords do not come, {UNLESS}.",
                keys.len(),
                names.join(", ")
            )
        }
    };
    format!(
        "Import from T3 Code ({}) into talia: {}, and the settings that are not set here?{goes_on} \
         talia's database is copied first. Nothing that is here is changed, and T3 Code keeps \
         everything. {} {keys}",
        look.home.display(),
        comes.join(", "),
        look.space,
    )
}

#[async_trait]
impl AppImport for Port {
    fn usual(&self) -> Option<PathBuf> {
        self.usual.clone()
    }

    async fn look(&self, home: &Path, thread: &str) -> Result<AppImportLook, Cause> {
        let look = self.merger.look(home).await.map_err(cause)?;
        let copies_keys = self.allowed.is_for(thread) && self.is_usual(&look.home);
        let keys = copies_keys.then(|| look.api_keys.clone());
        let mut report = look.to_string();
        match keys.as_deref() {
            None => {}
            Some([]) => report.push_str(NO_KEYS),
            Some(keys) => {
                report.push_str(COPIES_KEYS);
                for key in keys {
                    report.push_str("\n  ");
                    report.push_str(&plain(key));
                }
                report.push('\n');
            }
        }
        Ok(AppImportLook {
            home: look.home.clone(),
            report,
            question: question(&look, keys.as_deref()),
            refused: look.refused,
            keys,
        })
    }

    async fn bring(
        &self,
        home: &Path,
        thread: &str,
        keys: Option<&[String]>,
    ) -> Result<AppImported, Cause> {
        // Taken before it begins, as the caller may leave on the way.
        if keys.is_some() && !(self.is_usual(home) && self.allowed.take(thread)) {
            return Err(cause(CHANGED));
        }
        let told = Box::new(|step: &str| tracing::info!(step, "import"));
        let places = keys.map(<[_]>::to_vec);
        let merging = self.merger.merge_with(home.to_owned(), places, told);
        let merged = merging.await.map_err(|error| {
            if keys.is_some() {
                // It is tried again as it was.
                self.allowed.give_back(thread);
            }
            cause(error)
        })?;
        Ok(AppImported {
            report: merged.to_string(),
            is_complete: merged.is_complete(),
        })
    }
}
