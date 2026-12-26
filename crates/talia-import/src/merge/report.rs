//! What came of an import into a talia in use.

use std::fmt;
use std::path::PathBuf;

use serde::Serialize;
use talia_kernel::KeysTaken;

use super::port::many;
use crate::not_here::Unrunnable;
use crate::report::{by_agent, of_agent, plain};
use crate::steps::Step;

/// How many names of one kind an agent is told; the file has all.
const TOLD: usize = 20;

/// Something that did not come, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    pub title: String,
    pub why: String,
}

/// How much there is of the threads that came: in the other app's copy and here
/// afterwards. The two are the same, or something is missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counted {
    pub threads: i64,
    pub messages: i64,
    pub turns: i64,
    pub entries: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Merged {
    pub source: PathBuf,
    /// When an import that was cut off began, which this one went on with.
    pub went_on_after: Option<String>,
    /// talia's database as it was before.
    pub backup: PathBuf,
    /// Projects that are new here, and those that joined one on their folder.
    pub projects: Vec<String>,
    pub joined_projects: Vec<String>,
    /// The threads that came.
    pub threads: usize,
    /// Those that were here already, which stay as they are.
    pub threads_here: usize,
    /// Of those, the ones that went on in the other app since: what was said
    /// there does not come.
    pub went_on: Vec<String>,
    /// Threads here that were made of an agent's own session, of which the other
    /// app had a thread too: they are here twice now.
    pub twice: Vec<String>,
    pub left_out: Vec<LeftOut>,
    pub there: Counted,
    pub here: Counted,
    pub attachments: usize,
    pub schedules: Vec<String>,
    /// Where the definitions of workflows are now; nothing runs them there.
    pub workflows: Option<PathBuf>,
    /// Settings by their place in the settings, and keybindings.
    pub settings: Vec<String>,
    pub settings_kept: Vec<String>,
    pub keybindings: Vec<String>,
    pub keybindings_kept: Vec<String>,
    /// Why the settings did not come.
    pub settings_failed: Option<String>,
    pub keybindings_failed: Option<String>,
    /// Whether the person let the API keys come, and what became of them, by
    /// their places in the settings; `None` where none was looked for.
    pub copies_keys: bool,
    pub keys: Option<KeysTaken>,
    /// Settings that are not taken over, and why.
    pub settings_not_taken: Vec<LeftOut>,
    /// Accounts that came, and whose agent talia cannot run, with that agent.
    pub accounts_not_run: Vec<String>,
    /// Threads that came with such an agent.
    pub unrunnable: Vec<Unrunnable>,
    /// What only the newer app has.
    pub not_known: Vec<String>,
    /// Files that could not be copied, and why, and those that no import copies.
    pub not_copied: Vec<LeftOut>,
    /// What was at work there, by kind, and stands still here.
    pub stopped: Vec<String>,
    /// Threads that came and were being moved to another machine, or had moved
    /// to one, with the name of that machine.
    pub moves_stopped: Vec<String>,
    pub moved_away: Vec<String>,
    /// Old threads there that do not read, and those that only a still older
    /// database has: how many. `None` where that one could not be read.
    pub unreadable_old_threads: i64,
    pub only_older: Option<i64>,
    /// What is left to do for a person.
    pub steps: Vec<Step>,
    /// The file with all of this in words.
    pub report: PathBuf,
}

impl Merged {
    /// Whether all of the threads that came is here.
    pub fn is_complete(&self) -> bool {
        self.there == self.here
    }
}

/// The first `most` of `names`, each on its line, and how many more there are.
fn list(f: &mut fmt::Formatter<'_>, names: &[&str], most: usize, indent: &str) -> fmt::Result {
    for name in names.iter().take(most) {
        writeln!(f, "{indent}{}", plain(name))?;
    }
    match names.len().saturating_sub(most) {
        0 => Ok(()),
        more => writeln!(f, "{indent}and {more} more"),
    }
}

/// In words. `{:#}` names everything, for the file; else long lists are cut.
impl fmt::Display for Merged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let most = if f.alternate() { usize::MAX } else { TOLD };
        let names = |f: &mut fmt::Formatter<'_>, what: &str, names: &[String]| {
            if names.is_empty() {
                return Ok(());
            }
            writeln!(f, "\n{what}")?;
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            list(f, &names, most, "  ")
        };
        // By their reasons, which many share.
        let left_out = |f: &mut fmt::Formatter<'_>, what: &str, all: &[LeftOut]| -> fmt::Result {
            let mut reasons: Vec<(&str, Vec<&str>)> = Vec::new();
            for one in all {
                match reasons.iter_mut().find(|(why, _)| *why == one.why) {
                    Some((_, titles)) => titles.push(&one.title),
                    None => reasons.push((&one.why, vec![&one.title])),
                }
            }
            if !reasons.is_empty() {
                writeln!(f, "\n{what}")?;
            }
            for (why, titles) in reasons {
                writeln!(f, "  {} ({}):", plain(why), titles.len())?;
                list(f, &titles, most, "    ")?;
            }
            Ok(())
        };
        writeln!(
            f,
            "Imported from {}: {}, {}, {}, {}.",
            self.source.display(),
            many(self.threads, "thread"),
            many(self.projects.len(), "new project"),
            many(self.attachments, "attachment"),
            many(self.schedules.len(), "scheduled task"),
        )?;
        if let Some(began) = &self.went_on_after {
            writeln!(
                f,
                "It went on after an import that began at {began} and was cut off."
            )?;
        }
        if self.threads_here > 0 {
            writeln!(
                f,
                "Here already, and left as they are: {} threads.",
                self.threads_here
            )?;
        }
        let (there, here) = (&self.there, &self.here);
        if self.is_complete() {
            writeln!(
                f,
                "Checked: all {} messages, {} turns and {} timeline entries of the {} threads are \
                 here.",
                here.messages, here.turns, here.entries, here.threads
            )?;
        } else {
            writeln!(
                f,
                "NOT ALL OF IT IS HERE. Of the threads that came, the other app has {} threads, {} \
                 messages, {} turns and {} timeline entries, and talia {}, {}, {} and {}.",
                there.threads,
                there.messages,
                there.turns,
                there.entries,
                here.threads,
                here.messages,
                here.turns,
                here.entries
            )?;
        }
        writeln!(
            f,
            "talia's database as it was before is {}.",
            self.backup.display()
        )?;
        names(f, "New projects:", &self.projects)?;
        names(
            f,
            "Projects that joined the one here on the same folder:",
            &self.joined_projects,
        )?;
        left_out(f, "Did not come:", &self.left_out)?;
        if self.unreadable_old_threads > 0 {
            writeln!(
                f,
                "\nThreads in the format of an older version that cannot be read, and did not \
                 come: {}.",
                self.unreadable_old_threads
            )?;
        }
        match self.only_older {
            Some(0) => {}
            Some(count) => writeln!(
                f,
                "\nThreads that only the older database there, userdata/state.sqlite, has, and \
                 that did not come: {count}."
            )?,
            None => writeln!(
                f,
                "\nThe older database there, userdata/state.sqlite, could not be read. Threads \
                 that only it has did not come."
            )?,
        }
        names(
            f,
            "At work in the other app when it was copied, and going on only there:",
            &self.stopped,
        )?;
        names(
            f,
            "These threads were being moved to another machine, and the other app may finish that. \
             Look on that machine before you go on with one here:",
            &self.moves_stopped,
        )?;
        names(
            f,
            "These threads had moved to another machine and go on there. talia shows one only from \
             that machine, once it is linked:",
            &self.moved_away,
        )?;
        names(
            f,
            "These threads were here already and went on in the other app since. What was said \
             there since does not come:",
            &self.went_on,
        )?;
        names(
            f,
            "These threads are here twice now, once from an agent's own sessions and once from the \
             other app:",
            &self.twice,
        )?;
        names(
            f,
            "Scheduled tasks that came, switched off:",
            &self.schedules,
        )?;
        for (agent, titles) in by_agent(&self.unrunnable) {
            writeln!(f, "\n{}", of_agent(agent, titles.len()))?;
            list(f, &titles, most, "  ")?;
        }
        names(
            f,
            "Accounts that came, and that talia cannot use:",
            &self.accounts_not_run,
        )?;
        names(f, "Settings that came:", &self.settings)?;
        names(
            f,
            "Settings that are different here, and stay so:",
            &self.settings_kept,
        )?;
        names(f, "Keybindings that came:", &self.keybindings)?;
        names(
            f,
            "Keybindings that are different here, and stay so:",
            &self.keybindings_kept,
        )?;
        if let Some(why) = &self.settings_failed {
            writeln!(f, "\nThe settings did not come: {}", plain(why))?;
        }
        if let Some(why) = &self.keybindings_failed {
            writeln!(f, "\nNot all keybindings came: {}", plain(why))?;
        }
        match &self.keys {
            None if self.copies_keys => {
                writeln!(
                    f,
                    "\nNo API key came: talia could not read the settings that name them."
                )?;
            }
            None => {}
            Some(keys) if *keys == KeysTaken::default() => {
                writeln!(f, "\nThe other app has no API key that could be copied.")?;
            }
            Some(keys) => {
                let came = "API keys that came. talia copied them itself. The agents that use an \
                            account get its key, as in T3 Code:";
                names(f, came, &keys.taken)?;
                names(f, "API keys that talia has already, and keeps:", &keys.here)?;
                let apart = "API keys that did not come, as what they are for is not here or is set \
                             otherwise here:";
                names(f, apart, &keys.apart)?;
                names(f, "API keys that could not be copied:", &keys.failed)?;
            }
        }
        left_out(f, "Settings that do not come:", &self.settings_not_taken)?;
        names(
            f,
            "Left out, because only the newer app has it:",
            &self.not_known,
        )?;
        left_out(f, "Files that were not copied:", &self.not_copied)?;
        if let Some(folder) = &self.workflows {
            writeln!(
                f,
                "\nDefinitions of workflows were copied to {}, where nothing runs them. To use \
                 them, move them into the folder workflows beside it and switch on Workflows in \
                 the settings.",
                folder.display()
            )?;
        }
        if !f.alternate() {
            writeln!(
                f,
                "\nAll of this with every name is in {}.",
                self.report.display()
            )?;
        }
        writeln!(f, "\nLeft to do for a person:")?;
        for (nth, step) in self.steps.iter().enumerate() {
            let moving = match step.only_when_moving {
                true => "(Only when moving to talia for good.) ",
                false => "",
            };
            write!(f, "{}. {moving}{step}", nth + 1)?;
        }
        Ok(())
    }
}
