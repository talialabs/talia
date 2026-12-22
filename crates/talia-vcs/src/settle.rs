//! The settle script of a project (`ProjectSetupScriptRunner.ts`, trigger
//! `settle`). Automatic settlement decides when one runs.

use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::{Cause, SettleRun, SettleScript, SettleScripts, cause};

use crate::feature::Shared;
use crate::records;
use crate::scripts::{self, SetupScript};
use crate::settings::project_scripts;

#[async_trait]
impl SettleScripts for Shared {
    async fn start(&self, input: SettleScript) -> Result<Option<SettleRun>, Cause> {
        let services = self.get();
        let (thread, worktree) = (input.thread_id.as_str(), input.worktree.as_str());
        let Some(terminals) = services.terminals.get() else {
            return Ok(None);
        };
        let may_run = services.may_run_project_commands(&input.thread_id, None);
        if !may_run.await? {
            return Ok(None);
        }
        let id = input.project_id.as_str();
        let project = records::project(&services.store, id).await;
        let project = project.map_err(cause)?.ok_or_else(|| {
            cause(scripts::ScriptError::NoProject {
                thread: thread.to_owned(),
                worktree: worktree.to_owned(),
            })
        })?;
        let settings = services.settings.current();
        let resolved = project_scripts(&settings, id, project.scripts);
        let Some(script) = scripts::of_settle(&resolved) else {
            return Ok(None);
        };
        // An earlier settle shell may still run a program in the foreground.
        let random: String = services.env.uuids.v4().chars().take(8).collect();
        let started = scripts::start(
            terminals,
            &services.env,
            SetupScript {
                thread_id: thread,
                project_root: &project.workspace_root,
                worktree,
                script,
                terminal_id: format!("settle-{}-{random}", script.id.as_str()),
                on_line: Some(Arc::new(|_| {})),
                may_write: input.may_write,
            },
        );
        let started = started.await.map_err(cause)?;
        Ok(started.map(|completion| {
            let (written, ended) = completion.settling();
            SettleRun { written, ended }
        }))
    }
}
