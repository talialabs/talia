//! The user's rules (`resolveWorktreeCleanup` in `projectSettings.ts`), and
//! when a worktree is due by them.

use talia_contracts::{WorktreeCleanup, WorktreeCleanupRules, WorktreeCleanupValue};
use talia_kernel::ShippedRule;
use talia_model::{ProjectId, ServerSettings};

pub(crate) const DAY_MS: i64 = 86_400_000;

/// A project's own rules, else the server's.
#[must_use]
pub fn rules_for(settings: &ServerSettings, project: Option<&ProjectId>) -> WorktreeCleanupRules {
    let storage = &settings.storage_cleanup;
    let mut rules = WorktreeCleanupRules {
        worktree_keep_when: storage.worktree_keep_when,
        worktree_after_days: storage.worktree_after_days,
        worktree_settled_after_days: storage.worktree_settled_after_days,
        worktree_on_merge: storage.worktree_on_merge,
        worktree_on_delete: storage.worktree_on_delete,
        worktree_unchanged: storage.worktree_unchanged,
    };
    let own = project
        .and_then(|id| settings.project_settings_overrides.get(id))
        .and_then(|own| own.worktree_cleanup.clone());
    // A `null` of the project is a value: the rules of `storageCleanup`,
    // whatever the server's own policy says.
    let policy: WorktreeCleanup = own.unwrap_or_else(|| server_policy(settings));
    match policy {
        Some(WorktreeCleanupValue::Variant1(custom)) => custom.rules,
        Some(WorktreeCleanupValue::ServerSettingsFullWireWorktreeCleanupVariant0(_)) => {
            rules.worktree_after_days = None;
            rules.worktree_settled_after_days = None;
            rules.worktree_on_merge = false;
            rules.worktree_on_delete = false;
            rules.worktree_unchanged = false;
            rules
        }
        None => rules,
    }
}

/// The same shape under another name.
fn server_policy(settings: &ServerSettings) -> WorktreeCleanup {
    let policy = serde_json::to_value(settings.worktree_cleanup.as_ref()?).ok()?;
    serde_json::from_value(policy).ok()
}

#[must_use]
pub fn is_on(rules: &WorktreeCleanupRules) -> bool {
    rules.worktree_after_days.is_some()
        || rules.worktree_settled_after_days.is_some()
        || rules.worktree_on_merge
        || rules.worktree_on_delete
        || rules.worktree_unchanged
}

/// Whether the rules of the server or of any project are such.
pub(crate) fn any(settings: &ServerSettings, is: fn(&WorktreeCleanupRules) -> bool) -> bool {
    let mut projects = settings.project_settings_overrides.keys();
    is(&rules_for(settings, None)) || projects.any(|id| is(&rules_for(settings, Some(id))))
}

/// What of the settings asks for a sweep when it changes.
pub(crate) fn key(settings: &ServerSettings) -> impl PartialEq + use<> {
    let projects: Vec<_> = settings
        .project_settings_overrides
        .iter()
        .filter_map(|(id, own)| Some((id.clone(), own.worktree_cleanup.clone()?)))
        .collect();
    (
        settings.storage_cleanup.clone(),
        settings.worktree_cleanup.clone(),
        projects,
    )
}

/// What the rules look at. Times are in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    pub now: i64,
    pub deleted: bool,
    pub archived: bool,
    pub activity_at: i64,
    /// Of the thread, or of the parent that a subagent's thread waits for.
    pub settled_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Due {
    /// With the reason for the report.
    Now(String),
    IfShipped {
        rule: ShippedRule,
        otherwise: String,
    },
    NotYet(String),
}

fn days(count: i64) -> String {
    match count {
        1 => "1 day".to_owned(),
        count => format!("{count} days"),
    }
}

/// `None` for more days than there are.
fn limit(days: u64) -> Option<i64> {
    i64::try_from(days).ok()?.checked_mul(DAY_MS)
}

#[must_use]
pub fn due(rules: &WorktreeCleanupRules, facts: &Facts) -> Due {
    if facts.deleted {
        return match rules.worktree_on_delete {
            true => Due::Now("thread was deleted".to_owned()),
            false => Due::NotYet("no rules apply".to_owned()),
        };
    }
    let quiet = facts.now - facts.activity_at;
    let settled = facts
        .settled_at
        .map(|at| facts.now - at.max(facts.activity_at));
    if let Some(after) = rules.worktree_after_days
        && limit(after).is_some_and(|after| quiet > after)
    {
        return Due::Now(format!("inactive for {}", days(quiet.div_euclid(DAY_MS))));
    }
    if let (Some(after), Some(settled)) = (rules.worktree_settled_after_days, settled)
        && limit(after).is_some_and(|after| settled >= after)
    {
        return Due::Now(format!("settled for {}", days(settled.div_euclid(DAY_MS))));
    }
    // One without commits yet looks unchanged, so only finished threads count.
    let unchanged = rules.worktree_unchanged && (settled.is_some() || facts.archived);
    let of = |after: u64| days(i64::try_from(after).unwrap_or(i64::MAX));
    let otherwise = if let Some(after) = rules.worktree_after_days {
        format!("inactive for {} of {}", quiet.div_euclid(DAY_MS), of(after))
    } else if let Some(after) = rules.worktree_settled_after_days {
        match settled {
            None => "not settled".to_owned(),
            Some(settled) => {
                format!(
                    "settled for {} of {}",
                    settled.div_euclid(DAY_MS),
                    of(after)
                )
            }
        }
    } else if rules.worktree_on_merge {
        "not merged".to_owned()
    } else if unchanged {
        "has commits beyond the default branch".to_owned()
    } else if rules.worktree_unchanged {
        "not settled".to_owned()
    } else {
        "no rules apply".to_owned()
    };
    if !unchanged && !rules.worktree_on_merge {
        return Due::NotYet(otherwise);
    }
    Due::IfShipped {
        rule: ShippedRule {
            merged: rules.worktree_on_merge,
            unchanged,
        },
        otherwise,
    }
}
