//! The steps of an import and their words (`browserImportWizard.logic.ts`, `BrowserImportWizard.tsx`).

use super::{Imported, Reason, Refused, Source, SourceProfile};
use crate::pull_branch::grouped;

/// What is looked at again after the person did something about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// Whether the browser was quit.
    Browser,
    FullDiskAccess,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// The browser is to be quit.
    Quit,
    /// macOS is to let the app read Safari's file.
    FullDiskAccess {
        /// It was an import that failed for it, which goes on then.
        imports: bool,
        /// It was looked at already, and was not there.
        checked: bool,
    },
    Configure,
    Checking(Check),
    Importing,
    Done {
        what: Imported,
        /// The profile that they went into.
        target: String,
    },
    Blocked(Refused),
}

impl Step {
    /// `initialWizardStep`.
    #[must_use]
    pub fn first(source: &Source) -> Self {
        match &source.profiles {
            Err(reason) => Self::refused(Refused::Because(*reason), false),
            Ok(profiles) if profiles.is_empty() => {
                Self::Blocked(Reason::UnknownSourceProfile.into())
            }
            Ok(_) => Self::Configure,
        }
    }

    /// `fullDiskAccessRecheckStep` and `refreshedSourceStep`.
    #[must_use]
    pub fn after_check(check: Check, source: &Source) -> Self {
        match Self::first(source) {
            Self::FullDiskAccess { imports, .. } if check == Check::FullDiskAccess => {
                Self::FullDiskAccess {
                    imports,
                    checked: true,
                }
            }
            step => step,
        }
    }

    /// `outcomeToStep`, of an import that was refused.
    #[must_use]
    pub fn after_import(refused: Refused) -> Self {
        Self::refused(refused, true)
    }

    fn refused(refused: Refused, imports: bool) -> Self {
        match refused {
            Refused::Because(Reason::BrowserRunning) => Self::Quit,
            Refused::Because(Reason::NeedsFullDiskAccess) => Self::FullDiskAccess {
                imports,
                checked: imports,
            },
            refused => Self::Blocked(refused),
        }
    }

    /// `canCloseWizard`.
    #[must_use]
    pub fn can_close(&self) -> bool {
        *self != Self::Importing
    }

    /// Whether "Try again" can help (`isRetryableReason`).
    #[must_use]
    pub fn can_retry(&self) -> bool {
        matches!(
            self,
            Self::Blocked(Refused::Because(
                Reason::NeedsKeychainApproval
                    | Reason::KeychainItemMissing
                    | Reason::KeychainUnavailable
                    | Reason::ReadFailed
                    | Reason::SessionUnavailable
                    | Reason::ProfileNotSaved
            ))
        )
    }

    #[must_use]
    pub fn title(&self, browser: &str) -> String {
        match self {
            Self::Quit => format!("Quit {browser} to import"),
            Self::FullDiskAccess { .. } => format!("Let talia read {browser}\u{2019}s cookies"),
            Self::Configure => format!("Import from {browser}"),
            Self::Checking(_) => format!("Checking {browser}"),
            Self::Importing => "Importing cookies".to_owned(),
            Self::Done { what, .. } => match (what.imported, what.skipped) {
                (0, 0) => "No cookies found".to_owned(),
                (0, skipped) => format!("Skipped {}", cookies(skipped)),
                (imported, _) => format!("Imported {}", cookies(imported)),
            },
            Self::Blocked(_) => format!("Couldn\u{2019}t import from {browser}"),
        }
    }

    /// The sentence below the title. `environment` is the server whose browser gets them.
    #[must_use]
    pub fn about(&self, browser: &str, environment: &str) -> String {
        match self {
            Self::Quit => format!(
                "{browser} is open, so its cookies can\u{2019}t be read yet. Quit it, then continue."
            ),
            Self::FullDiskAccess { .. } => format!(
                "To import cookies from {browser}, talia needs Full Disk Access. Turn it on in \
                 System Settings, then come back to finish the import. You can revoke it again once \
                 the import is done."
            ),
            Self::Configure => format!("Choose which cookies to import for {environment}."),
            Self::Checking(Check::Browser) => {
                "Checking whether the browser has closed.".to_owned()
            }
            Self::Checking(Check::FullDiskAccess) => "Checking Full Disk Access.".to_owned(),
            Self::Importing => "This may take a moment.".to_owned(),
            Self::Done { what, target } => match (what.imported, what.skipped) {
                (0, 0) => format!("There were no cookies to import for {environment}."),
                (0, _) => format!("No cookies were imported for {environment}."),
                (_, 0) => format!("Added to {target} for {environment}."),
                (_, skipped) => format!(
                    "Added to {target} for {environment}. {} skipped.",
                    cookies(skipped)
                ),
            },
            Self::Blocked(refused) => refused.words().to_owned(),
        }
    }
}

/// `refreshedSourceProfileDirectory`: the chosen one, if it is there still.
#[must_use]
pub fn directory_in(source: &Source, chosen: &str) -> String {
    let profiles = source.profiles.as_deref().unwrap_or_default();
    let mut there = profiles.iter().map(|one| one.directory.as_str());
    let first = there.clone().next().unwrap_or_default();
    there
        .find(|one| *one == chosen)
        .unwrap_or(first)
        .to_owned()
}

fn cookies(count: usize) -> String {
    let word = if count == 1 { "cookie" } else { "cookies" };
    format!("{} {word}", grouped(count as u64))
}

/// `cookieCountLabel`.
#[must_use]
pub fn count_label(profile: &SourceProfile) -> Option<String> {
    let count = usize::try_from(profile.cookies?).unwrap_or_default();
    Some(match count {
        0 => "no cookies".to_owned(),
        count => cookies(count),
    })
}

/// `formatSkippedDomains`.
#[must_use]
pub fn hosts_in_words(hosts: &[String]) -> String {
    match hosts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] if hosts.len() <= 3 => format!("{} and {last}", first.join(", ")),
        hosts => format!("{} and {} more", hosts[..3].join(", "), hosts.len() - 3),
    }
}

#[cfg(test)]
mod tests {
    use super::super::SourceId;
    use super::*;

    fn source(profiles: Result<&[&str], Reason>) -> Source {
        let named = |name: &&str| SourceProfile {
            directory: (*name).to_owned(),
            name: (*name).to_owned(),
            cookies: None,
        };
        Source {
            id: SourceId::Helium,
            profiles: profiles.map(|names| names.iter().map(named).collect()),
        }
    }

    #[test]
    fn a_browser_begins_with_what_is_in_the_way() {
        let first = |profiles| Step::first(&source(profiles));
        assert_eq!(first(Err(Reason::BrowserRunning)), Step::Quit);
        let access = |imports, checked| Step::FullDiskAccess { imports, checked };
        let needs = || Err(Reason::NeedsFullDiskAccess);
        assert_eq!(first(needs()), access(false, false));
        let again = Step::after_check(Check::FullDiskAccess, &source(needs()));
        assert_eq!(again, access(false, true));
        let refused = Step::after_import(Reason::NeedsFullDiskAccess.into());
        assert_eq!(refused, access(true, true));
        let blocked = Step::Blocked(Reason::ReadFailed.into());
        assert_eq!(first(Err(Reason::ReadFailed)), blocked);
        assert_eq!(
            first(Ok(&[])),
            Step::Blocked(Reason::UnknownSourceProfile.into())
        );
        assert_eq!(first(Ok(&["Default"])), Step::Configure);
    }

    #[test]
    fn only_what_can_help_is_tried_again() {
        assert!(Step::Blocked(Reason::ReadFailed.into()).can_retry());
        assert!(!Step::Blocked(Reason::ProfileLimitReached.into()).can_retry());
        assert!(!Step::Blocked(Refused::Policy("No.".to_owned())).can_retry());
        assert!(!Step::Importing.can_close());
        assert!(Step::Quit.can_close());
    }

    #[test]
    fn a_chosen_profile_stays_chosen_after_the_browser_was_quit() {
        let source = source(Ok(&["Default", "Profile 2"]));
        assert_eq!(directory_in(&source, "Profile 2"), "Profile 2");
        assert_eq!(directory_in(&source, "Profile 3"), "Default");
    }

    #[test]
    fn what_was_imported_is_said_in_upstreams_words() {
        let done = |imported, skipped| Step::Done {
            what: Imported {
                imported,
                skipped,
                skipped_hosts: Vec::new(),
            },
            target: "Helium".to_owned(),
        };
        let says = |step: Step| [step.title("Helium"), step.about("Helium", "Desk")];
        assert_eq!(
            says(done(1234, 1)),
            [
                "Imported 1,234 cookies",
                "Added to Helium for Desk. 1 cookie skipped."
            ]
        );
        assert_eq!(
            says(done(1, 0)),
            ["Imported 1 cookie", "Added to Helium for Desk."]
        );
        assert_eq!(
            says(done(0, 2)),
            ["Skipped 2 cookies", "No cookies were imported for Desk."]
        );
        assert_eq!(
            says(done(0, 0)),
            [
                "No cookies found",
                "There were no cookies to import for Desk."
            ]
        );
        let hosts = |count| {
            let all = ["a", "b", "c", "d", "e"].map(str::to_owned);
            hosts_in_words(&all[..count])
        };
        assert_eq!(
            [0, 1, 2, 3, 5].map(hosts),
            ["", "a", "a and b", "a, b and c", "a, b, c and 2 more"]
        );
    }
}
