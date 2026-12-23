use std::fmt;
use std::path::PathBuf;

use crate::antigravity::Antigravity;
use crate::park::{Stopped, SwitchedOff};

/// What was imported, for whoever asked for it.
#[derive(Debug)]
pub struct Report {
    pub source: PathBuf,
    pub target: PathBuf,
    /// Where the data that was there before is now.
    pub backup: Option<PathBuf>,
    /// The database migrations of the source and of the copy.
    pub migrations: (u32, u32),
    pub projects: usize,
    pub threads: i64,
    pub attachments: usize,
    pub stopped: Stopped,
    pub switched_off: SwitchedOff,
    pub antigravity: Antigravity,
    /// Files that were not copied with the others, and why.
    pub not_copied: Vec<(PathBuf, String)>,
    /// Settings whose secret has to be entered again.
    pub secrets: Vec<String>,
    /// Settings with their default again, and why.
    pub reset_settings: Vec<(String, &'static str)>,
    /// `settings.json` could not be read and was not copied.
    pub unreadable_settings: bool,
    /// Files that stayed behind.
    pub left_out: Vec<(&'static str, &'static str)>,
}

/// A name on one line: a terminal obeys what a title may hold.
fn plain(name: &str) -> String {
    name.replace(char::is_control, " ")
}

fn tell_files(f: &mut fmt::Formatter<'_>, files: &[(PathBuf, String)]) -> fmt::Result {
    for (path, why) in files {
        writeln!(f, "  {}: {}", plain(&path.to_string_lossy()), plain(why))?;
    }
    Ok(())
}

impl SwitchedOff {
    fn tell(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = |f: &mut fmt::Formatter<'_>, names: &[String]| {
            { names.iter() }.try_for_each(|name| writeln!(f, "    {}", plain(name)))
        };
        if self == &Self::default() {
            return Ok(());
        }
        writeln!(
            f,
            "\nSwitched off in the copy, as the other app goes on with it. To have it here, switch it \
             off there and on here:"
        )?;
        if self.pulls_by_default || !self.pulling.is_empty() {
            let default = if self.pulls_by_default {
                ", and by default for every project"
            } else {
                ""
            };
            writeln!(
                f,
                "  \"Automatically pull\" of these projects{default} (Settings > Source control, for \
                 all or for the project you choose there):"
            )?;
            names(f, &self.pulling)?;
        }
        if !self.tasks.is_empty() {
            writeln!(f, "  These scheduled tasks (Settings > Scheduled tasks):")?;
            names(f, &self.tasks)?;
        }
        if !self.webhooks.is_empty() {
            writeln!(
                f,
                "  The webhooks of these scheduled tasks. Their addresses and secrets are not copied. \
                 Edit the task in Settings > Scheduled tasks, enter its secret if it had one, and \
                 save: it gets a new address, which whoever calls it needs:"
            )?;
            names(f, &self.webhooks)?;
        }
        Ok(())
    }
}

impl Antigravity {
    fn tell(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self == &Self::default() {
            return Ok(());
        }
        writeln!(
            f,
            "\nAntigravity: {} conversations were copied with what belongs to them. Nothing else of its \
             folder was, and not its login.",
            self.conversations
        )?;
        if !self.sign_in.is_empty() {
            writeln!(f, "  Sign in again in Settings > Providers:")?;
            for name in &self.sign_in {
                writeln!(f, "    {}", plain(name))?;
            }
        }
        if !self.not_copied.is_empty() {
            writeln!(
                f,
                "  Not copied. A thread whose conversation is missing starts a new one and is given \
                 what was said so far:"
            )?;
            tell_files(f, &self.not_copied)?;
        }
        Ok(())
    }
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
        self.switched_off.tell(f)?;
        self.antigravity.tell(f)?;
        if !self.not_copied.is_empty() {
            writeln!(f, "\nNot copied:")?;
            tell_files(f, &self.not_copied)?;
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
