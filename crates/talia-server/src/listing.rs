//! `talia methods`: which of the web app's calls this server answers.

use std::ffi::OsString;
use std::fmt::Write as _;

use talia_app::Registry;
use talia_contracts::METHODS;

/// What to list; neither flag lists everything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Show {
    pub missing: bool,
    pub placeholder: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answered {
    /// A feature answers.
    Built,
    /// A fixed, empty or refusing answer stands in.
    Placeholder,
    Missing,
}

impl Answered {
    fn word(self) -> &'static str {
        match self {
            Self::Built => "built",
            Self::Placeholder => "placeholder",
            Self::Missing => "missing",
        }
    }
}

/// The arguments after `methods`. None when help was asked for.
pub(crate) fn flags(arguments: impl Iterator<Item = OsString>) -> Result<Option<Show>, String> {
    let mut show = Show::default();
    for argument in arguments {
        match argument.to_str() {
            Some("--missing") => show.missing = true,
            Some("--placeholder") => show.placeholder = true,
            Some("-h" | "--help") => return Ok(None),
            _ => return Err(format!("methods does not take {}", argument.display())),
        }
    }
    Ok(Some(show))
}

/// Every call of the contract, by name, and what answers it.
pub fn calls() -> Vec<(&'static str, Answered)> {
    let mut registry = Registry::new();
    for feature in crate::features(false, talia_service::Serves::Nobody) {
        registry.add(&*feature);
    }
    let table = registry.into_calls();
    let mut calls: Vec<_> = METHODS
        .iter()
        .map(|call| {
            let answered = if table.is_built(call.method) {
                Answered::Built
            } else if table.has_placeholder(call.method) {
                Answered::Placeholder
            } else {
                Answered::Missing
            };
            (call.method, answered)
        })
        .collect();
    calls.sort_unstable_by_key(|(method, _)| *method);
    calls
}

/// The lines to print, and one that counts them all.
pub fn listing(show: Show) -> (String, String) {
    let calls = calls();
    let everything = !show.missing && !show.placeholder;
    let mut lines = String::new();
    for &(method, answered) in &calls {
        let wanted = match answered {
            Answered::Built => everything,
            Answered::Placeholder => everything || show.placeholder,
            Answered::Missing => everything || show.missing,
        };
        if wanted {
            let _ = writeln!(lines, "{:<12}{method}", answered.word());
        }
    }
    let count = |kind| {
        calls
            .iter()
            .filter(|(_, answered)| *answered == kind)
            .count()
    };
    let summary = format!(
        "{} calls: {} built, {} placeholder, {} missing",
        calls.len(),
        count(Answered::Built),
        count(Answered::Placeholder),
        count(Answered::Missing),
    );
    (lines, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_call_is_listed_once_under_what_answers_it() {
        let calls = calls();
        assert_eq!(calls.len(), METHODS.len());
        assert!(calls.contains(&("server.getSettings", Answered::Built)));
        let (lines, summary) = listing(Show {
            missing: true,
            placeholder: false,
        });
        assert!(lines.lines().all(|line| line.starts_with("missing ")));
        let missing = format!("{} missing", lines.lines().count());
        assert!(summary.ends_with(&missing), "{summary}");
    }
}
