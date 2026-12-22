use std::fmt;
use std::path::PathBuf;

use crate::park::Stopped;

/// What was imported, for whoever asked for it.
#[derive(Debug)]
pub struct Report {
    pub source: PathBuf,
    pub target: PathBuf,
    /// Where the data that was there before is now.
    pub backup: Option<PathBuf>,
    /// The database migrations of the source and of the copy.
    pub migrations: (u32, u32),
    pub projects: i64,
    pub threads: i64,
    pub attachments: usize,
    pub stopped: Stopped,
    /// Settings whose secret has to be entered again.
    pub secrets: Vec<String>,
    /// Settings with their default again, and why.
    pub reset_settings: Vec<(String, &'static str)>,
    /// `settings.json` could not be read and was not copied.
    pub unreadable_settings: bool,
    /// Files that stayed behind.
    pub left_out: Vec<(&'static str, &'static str)>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (from, to) = self.migrations;
        writeln!(
            f,
            "Imported {} into {}: {} projects, {} threads, {} attachments.",
            self.source.display(),
            self.target.display(),
            self.projects,
            self.threads,
            self.attachments,
        )?;
        if from != to {
            writeln!(f, "The copy went from database migration {from} to {to}.")?;
        }
        if let Some(backup) = &self.backup {
            writeln!(f, "What was there before is in {}.", backup.display())?;
        }
        let stopped = &self.stopped;
        let ended = [
            (stopped.runs, "running turns"),
            (stopped.queued_messages, "queued messages"),
            (
                stopped.unread_messages,
                "messages an agent had not read yet",
            ),
            (stopped.delegated_tasks, "delegated tasks"),
            (stopped.scheduled_tasks, "scheduled tasks (switched off)"),
            (stopped.pull_request_watches, "pull request watches"),
            (stopped.workflow_runs, "workflow runs"),
            (stopped.guest_links, "guest links"),
        ];
        if ended.iter().any(|(count, _)| *count > 0) {
            writeln!(f, "\nStopped in the copy, and going on where they were:")?;
            for (count, what) in ended.iter().filter(|(count, _)| *count > 0) {
                writeln!(f, "  {count} {what}")?;
            }
        }
        if self.unreadable_settings {
            writeln!(f, "\nNot copied: settings.json, which is not valid JSON.")?;
        }
        if !self.secrets.is_empty() {
            writeln!(
                f,
                "\nSecrets are not copied. Enter these again in the settings:"
            )?;
            for secret in &self.secrets {
                writeln!(f, "  {secret}")?;
            }
        }
        if !self.reset_settings.is_empty() {
            writeln!(f, "\nSettings that have their default in the copy:")?;
            for (setting, why) in &self.reset_settings {
                writeln!(f, "  {setting}: {why}")?;
            }
        }
        writeln!(
            f,
            "\nLeft out: signed-in browsers and devices, links to other machines, sign-ins of MCP \
             servers and issue trackers, logs, caches."
        )?;
        for (name, what) in &self.left_out {
            writeln!(f, "  {name}: {what}")?;
        }
        Ok(())
    }
}
