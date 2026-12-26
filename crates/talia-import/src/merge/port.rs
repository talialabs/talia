//! The import as the rest of the server asks for it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::{AppImport, AppImportLook, AppImported, Cause, cause};

use super::{Look, Merger};

pub(super) struct Port {
    merger: Arc<Merger>,
    usual: Option<PathBuf>,
}

impl Port {
    pub fn new(merger: Arc<Merger>, usual: Option<PathBuf>) -> Self {
        Self { merger, usual }
    }
}

/// `1 thread`, `3 threads`
pub(super) fn many(count: usize, one: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {one}s"),
    }
}

/// What the person says yes or no to.
fn question(look: &Look) -> String {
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
    format!(
        "Import from T3 Code ({}) into talia: {}, and the settings that are not set here?{goes_on} \
         talia's database is copied first. Nothing that is here is changed, and T3 Code keeps \
         everything. Keys and sign-ins do not come, unless one is written into a chat, a command, \
         an address or a workflow, or into a variable that does not look like a key.",
        look.home.display(),
        comes.join(", "),
    )
}

#[async_trait]
impl AppImport for Port {
    fn usual(&self) -> Option<PathBuf> {
        self.usual.clone()
    }

    async fn look(&self, home: &Path) -> Result<AppImportLook, Cause> {
        let look = self.merger.look(home).await.map_err(cause)?;
        Ok(AppImportLook {
            home: look.home.clone(),
            report: look.to_string(),
            question: question(&look),
            refused: look.refused,
        })
    }

    async fn bring(&self, home: &Path) -> Result<AppImported, Cause> {
        let told = Box::new(|step: &str| tracing::info!(step, "import"));
        let merged = self.merger.merge(home.to_owned(), told).await;
        let merged = merged.map_err(cause)?;
        Ok(AppImported {
            report: merged.to_string(),
            is_complete: merged.is_complete(),
        })
    }
}
