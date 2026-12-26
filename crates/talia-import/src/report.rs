use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use crate::access::Access;
use crate::antigravity::Antigravity;
use crate::newer::Newer;
use crate::not_here::{Account, COPILOT, UNKNOWN_SETTING, Unrunnable, in_words, is_of_none};
use crate::park::{MovedThread, Stopped, SwitchedOff};
use crate::sign_ins::SignIn;
use crate::unreadable::Unreadable;

/// What was imported, for whoever asked for it.
#[derive(Debug)]
pub struct Report {
    pub source: PathBuf,
    pub target: PathBuf,
    /// Where the data that was there before is now.
    pub backup: Option<PathBuf>,
    /// The database migrations of the source and of the copy.
    pub migrations: (u32, u32),
    /// The source is of an app that is newer than this talia.
    pub newer: Option<Newer>,
    pub projects: usize,
    /// All of them, `old_threads` too.
    pub threads: i64,
    /// Threads in the format before, which talia converts when it starts.
    pub old_threads: i64,
    /// Old threads that do not read, which the first start leaves out.
    pub unreadable_old_threads: i64,
    /// Threads that only the older database has, `state.sqlite` beside
    /// `statev2.sqlite`. Nothing is taken from it.
    pub only_older: i64,
    /// The older database could not be read to see that.
    pub older_unread: bool,
    /// Issue trackers whose key has to be entered again.
    pub sign_ins: Vec<SignIn>,
    /// Machines, devices and other sign-ins of the source, by name.
    pub access: Access,
    /// Threads that have a record that cannot be read: those at work, and those
    /// that the thread list cannot show.
    pub unreadable: Vec<Unreadable>,
    /// Threads that were waiting to move to another machine or moving: the
    /// move has ended in the copy, and the other app may finish it.
    pub moves_stopped: Vec<MovedThread>,
    /// Threads that had moved to another machine, and stay so.
    pub moved_away: Vec<MovedThread>,
    pub attachments: usize,
    pub stopped: Stopped,
    pub switched_off: SwitchedOff,
    pub antigravity: Antigravity,
    /// Files that were not copied with the others, and why.
    pub not_copied: Vec<(PathBuf, String)>,
    /// Accounts of Codex whose login the other app keeps.
    pub codex_accounts: Vec<String>,
    /// Settings whose secret has to be entered again.
    pub secrets: Vec<String>,
    /// Settings with their default again, and why.
    pub reset_settings: Vec<(String, &'static str)>,
    /// Settings that this talia does not have, by their place.
    pub unknown_settings: Vec<String>,
    /// The accounts of the settings, by id.
    pub(crate) accounts: BTreeMap<String, Account>,
    /// Threads that came, and whose agent talia cannot run.
    pub unrunnable: Vec<Unrunnable>,
    /// `settings.json` could not be read and was not copied.
    pub unreadable_settings: bool,
    /// Files that stayed behind.
    pub left_out: Vec<(&'static str, &'static str)>,
}

/// A name on one line: a terminal obeys what a title may hold.
pub(crate) fn plain(name: &str) -> String {
    name.replace(char::is_control, " ")
}

/// The titles of the threads of each agent.
pub(crate) fn by_agent(threads: &[Unrunnable]) -> BTreeMap<&str, Vec<&str>> {
    let mut agents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for thread in threads {
        let titles = agents.entry(&thread.agent).or_default();
        titles.push(&thread.title);
    }
    agents
}

/// What stands before the `count` threads of an agent that talia cannot run.
pub(crate) fn of_agent(agent: &str, count: usize) -> String {
    let (these, their, one) = match count {
        1 => ("This thread", "its", "it"),
        _ => ("These threads", "their", "one"),
    };
    let (cannot, instead) = if agent == COPILOT {
        let instead =
            " (GitHub Copilot can be added from the ACP Registry, in Settings > Providers)";
        (format!("use {their} GitHub Copilot account"), instead)
    } else {
        (format!("run {agent}"), "")
    };
    format!(
        "{these} came and can be read, but talia cannot {cannot}. To go on in {one}, pick another \
         agent{instead}:"
    )
}

fn tell_files(f: &mut fmt::Formatter<'_>, files: &[(PathBuf, String)]) -> fmt::Result {
    for (path, why) in files {
        writeln!(f, "  {}: {}", plain(&path.to_string_lossy()), plain(why))?;
    }
    Ok(())
}

impl Stopped {
    /// `3 running turns`, of each kind that there was.
    pub(crate) fn in_words(&self) -> Vec<String> {
        let ended = [
            (self.runs, "running turns"),
            (self.queued_messages, "queued messages"),
            (self.unread_messages, "messages an agent had not read yet"),
            (self.delegated_tasks, "delegated tasks"),
            (self.pull_request_watches, "pull request watches"),
            (self.workflow_runs, "workflow runs"),
            (self.guest_links, "guest links"),
            (
                self.limit_notes,
                "notes about a reached usage limit, after which only the other app may go on by itself",
            ),
        ];
        { ended.iter().filter(|(count, _)| *count > 0) }
            .map(|(count, what)| format!("{count} {what}"))
            .collect()
    }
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

impl fmt::Display for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tracker = match self.tracker.as_str() {
            "linear" => "Linear",
            "jira" => "Jira",
            other => other,
        };
        write!(f, "{tracker}")?;
        if let Some(place) = self.added {
            write!(f, ", added account {place}")?;
        }
        if !self.projects.is_empty() {
            write!(f, " (read by {})", plain(&self.projects.join(", ")))?;
        }
        Ok(())
    }
}

impl Access {
    fn tell(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut tell = |what: &str, names: &[String]| {
            if names.is_empty() {
                return Ok(());
            }
            writeln!(f, "\n{what}")?;
            { names.iter() }.try_for_each(|name| writeln!(f, "  {}", plain(name)))
        };
        tell(
            "Sign in to these accounts of Cursor again, in Settings > Providers:",
            &self.cursor_accounts,
        )?;
        tell(
            "Sign in to these MCP servers again, in Settings > Tools:",
            &self.mcp_servers,
        )?;
        let machines: Vec<String> = { self.machines.iter() }
            .map(|machine| format!("{} ({})", machine.name, machine.addresses.join(", ")))
            .collect();
        tell(
            "Link these machines again, in Settings > Linked machines. Each needs a pairing code that \
             it makes itself:",
            &machines,
        )?;
        tell(
            "Pair these browsers and devices again, where you want talia on them (`talia pair`):",
            &self.devices,
        )?;
        if self.is_connected {
            writeln!(
                f,
                "\nThe other app could be reached through T3 Connect, which does not reach talia. \
                 `talia connect` does the same with an account of talia's own, and `talia up` opens \
                 talia to your network."
            )?;
        }
        Ok(())
    }
}

impl Report {
    /// The places of the keys that a person enters again: not those of an
    /// account that nobody can use here.
    pub(crate) fn keys_to_enter(&self) -> impl Iterator<Item = &String> {
        { self.secrets.iter() }.filter(|path| !is_of_none(path, &self.accounts))
    }

    fn tell_moves(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut tell = |threads: &[MovedThread], what: &str| {
            if threads.is_empty() {
                return Ok(());
            }
            writeln!(f, "\n{what}")?;
            for thread in threads {
                let (title, label) = (plain(&thread.title), plain(&thread.label));
                writeln!(f, "  {title} (to {label})")?;
            }
            Ok(())
        };
        tell(
            &self.moves_stopped,
            "These threads were being moved to another machine. The move has ended in the copy, but \
             the other app may finish it: look on that machine before you go on with one here:",
        )?;
        tell(
            &self.moved_away,
            "These threads had moved to another machine and go on there. talia shows one only from \
             that machine, so link it first (Settings > Environments):",
        )
    }

    fn tell_unreadable(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut tell = |left_out: bool, what: &str| {
            let threads = { self.unreadable.iter() }.filter(|thread| thread.left_out == left_out);
            for (nth, thread) in threads.enumerate() {
                if nth == 0 {
                    writeln!(f, "\n{what}")?;
                }
                let (title, id) = (plain(&thread.title), plain(&thread.id));
                writeln!(f, "  {title} ({id}): {} cannot be read", thread.records)?;
            }
            Ok(())
        };
        tell(
            false,
            "Not all of these threads can be read. They are copied as they are, with their work \
             stopped, but may not open here or take a message:",
        )?;
        tell(
            true,
            "Not copied: these threads, which cannot be read. The other app still has them:",
        )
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
        if self.old_threads > 0 {
            writeln!(
                f,
                "{} of the threads are in the old format. They appear once talia has started and \
                 converted them.",
                self.old_threads
            )?;
        }
        if self.unreadable_old_threads > 0 {
            writeln!(
                f,
                "Old threads that do not read, and will not be listed: {}. logs/talia.log names them \
                 after the first start.",
                self.unreadable_old_threads,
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
        if let Some(newer) = &self.newer {
            writeln!(
                f,
                "The other app is newer than this talia (database migration {from}; talia knows up \
                 to {to}). The copy is as talia knows it."
            )?;
            let names: Vec<&str> = { newer.left_out.iter() }
                .filter_map(|name| in_words(name))
                .collect();
            if !names.is_empty() {
                let names = names.join(", ");
                writeln!(f, "Left out, because only the newer app has it: {names}.")?;
            }
        } else if from != to {
            writeln!(f, "The copy went from database migration {from} to {to}.")?;
        }
        if let Some(backup) = &self.backup {
            writeln!(f, "What was there before is in {}.", backup.display())?;
        }
        let stopped = self.stopped.in_words();
        if !stopped.is_empty() {
            writeln!(f, "\nStopped in the copy, and going on where they were:")?;
            { stopped.iter() }.try_for_each(|what| writeln!(f, "  {what}"))?;
        }
        self.tell_unreadable(f)?;
        self.tell_moves(f)?;
        self.switched_off.tell(f)?;
        self.antigravity.tell(f)?;
        if !self.codex_accounts.is_empty() {
            writeln!(
                f,
                "\nThe other app keeps the logins of these Codex accounts itself, and they are not \
                 copied. Sign in again in Settings > Providers:"
            )?;
            for name in &self.codex_accounts {
                writeln!(f, "  {}", plain(name))?;
            }
        }
        if !self.not_copied.is_empty() {
            writeln!(f, "\nNot copied:")?;
            tell_files(f, &self.not_copied)?;
        }
        if self.unreadable_settings {
            writeln!(f, "\nNot copied: settings.json, which is not valid JSON.")?;
        }
        if self.keys_to_enter().next().is_some() {
            writeln!(
                f,
                "\nSecrets are not copied. Enter these again in the settings:"
            )?;
            for secret in self.keys_to_enter() {
                writeln!(f, "  {secret}")?;
            }
        }
        if !self.sign_ins.is_empty() {
            writeln!(
                f,
                "\nSign in to these issue trackers again, under Settings > Source control > Issue \
                 trackers. Added accounts and which project reads what are kept:"
            )?;
            for sign_in in &self.sign_ins {
                writeln!(f, "  {sign_in}")?;
            }
        }
        self.access.tell(f)?;
        if !self.unknown_settings.is_empty() {
            writeln!(f, "\nSettings that do nothing here, as {UNKNOWN_SETTING}:")?;
            for setting in &self.unknown_settings {
                writeln!(f, "  {}", plain(setting))?;
            }
        }
        for (agent, threads) in by_agent(&self.unrunnable) {
            writeln!(f, "\n{}", of_agent(agent, threads.len()))?;
            for title in threads {
                writeln!(f, "  {}", plain(title))?;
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
             servers, keys of issue trackers, logs, caches. What you typed and did not send stays \
             in the browser or app you typed it in."
        )?;
        for (name, what) in &self.left_out {
            writeln!(f, "  {name}: {what}")?;
        }
        Ok(())
    }
}
