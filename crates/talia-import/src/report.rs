use std::fmt;
use std::path::PathBuf;

use crate::park::Stopped;
use crate::sign_ins::SignIn;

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
    /// Old threads that do not read, which the first start leaves out.
    pub unreadable_threads: i64,
    /// Threads that only the older database has, `state.sqlite` beside
    /// `statev2.sqlite`. Nothing is taken from it.
    pub only_older: i64,
    /// The older database could not be read to see that.
    pub older_unread: bool,
    pub attachments: usize,
    pub stopped: Stopped,
    /// Issue trackers whose key has to be entered again.
    pub sign_ins: Vec<SignIn>,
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
        if self.unreadable_threads > 0 {
            writeln!(
                f,
                "Old threads that do not read, and will not be listed: {}. logs/talia.log names them \
                 after the first start.",
                self.unreadable_threads,
            )?;
        }
        if self.only_older > 0 {
            writeln!(
                f,
                "Not imported: threads that only the older database, userdata/state.sqlite, has: \
                 {}. An older app may have made them after the newer database was there.",
                self.only_older,
            )?;
        }
        if self.older_unread {
            writeln!(
                f,
                "The older database, userdata/state.sqlite, could not be read. Threads that only \
                 it has are not imported."
            )?;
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
        if !self.sign_ins.is_empty() {
            writeln!(
                f,
                "\nSign in to these issue trackers again, under Settings → Source Control → Issue \
                 trackers. Added accounts and which project reads what are kept:"
            )?;
            for sign_in in &self.sign_ins {
                let tracker = match sign_in.tracker.as_str() {
                    "linear" => "Linear",
                    "jira" => "Jira",
                    other => other,
                };
                write!(f, "  {tracker}")?;
                if let Some(place) = sign_in.added {
                    write!(f, ", added account {place}")?;
                }
                if !sign_in.projects.is_empty() {
                    write!(f, " (read by {})", sign_in.projects.join(", "))?;
                }
                writeln!(f)?;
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
