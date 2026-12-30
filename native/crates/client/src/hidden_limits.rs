//! Which low limits the thread list no longer warns of, until they reset
//! (`usage-limit-dismissals` of `SidebarUsageLimitWarning.tsx`): on this device, for every server.

use serde::{Deserialize, Serialize};

use crate::limits::Tight;
use crate::store::Store;
use crate::time::Millis;

/// The choice that holds them.
const HIDDEN: &str = "hidden-limits";
/// How long a limit is hidden of which it is not known when it resets.
const DAY: Millis = 24 * 60 * 60 * 1000;

/// A limit that was hidden, by its [`Tight::key`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hidden {
    pub limit: String,
    pub until: Millis,
}

/// Whether `limit` is hidden now.
#[must_use]
pub fn hides(hidden: &[Hidden], limit: &Tight, now: Millis) -> bool {
    let key = limit.key();
    hidden.iter().any(|one| one.until > now && one.limit == key)
}

/// `hidden` with `limit` among them, and without those whose time is over.
#[must_use]
pub fn hide(hidden: Vec<Hidden>, limit: &Tight, now: Millis) -> Vec<Hidden> {
    let key = limit.key();
    let kept = hidden.into_iter();
    let mut kept: Vec<Hidden> = kept
        .filter(|one| one.until > now && one.limit != key)
        .collect();
    let resets = limit.resets_at.filter(|&at| at > now);
    kept.push(Hidden {
        limit: key,
        until: resets.unwrap_or(now + DAY),
    });
    kept
}

impl Store {
    #[must_use]
    pub fn hidden_limits(&self) -> Vec<Hidden> {
        let kept = std::fs::read(self.folder().join(HIDDEN)).ok();
        kept.and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default()
    }

    /// Hides `limit` beside what is hidden by now, also by another window.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn hide_limit(&self, limit: &Tight, now: Millis) -> std::io::Result<()> {
        let _lock = self.hold_choices()?;
        let hidden = hide(self.hidden_limits(), limit, now);
        self.put_choice(HIDDEN, &serde_json::to_vec(&hidden)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Kind;

    fn limit(label: &str, resets_at: Option<Millis>) -> Tight {
        Tight {
            driver: "codex".to_owned(),
            kind: Kind::Session,
            label: label.to_owned(),
            left: 9,
            resets_at,
            passed: false,
            checks: false,
        }
    }

    #[test]
    fn a_limit_is_hidden_until_it_resets_and_the_others_are_not() {
        let now = 1_000_000;
        let (session, other) = (limit("Session", Some(now + 10)), limit("Other", None));
        let hidden = hide(Vec::new(), &session, now);
        assert!(hides(&hidden, &session, now + 9));
        assert!(!hides(&hidden, &session, now + 10));
        assert!(!hides(&hidden, &other, now));
        // One that does not say when it resets is hidden for a day, as is one that is past it.
        let hidden = hide(hidden, &other, now + 5);
        assert_eq!(hidden.len(), 2);
        assert!(hides(&hidden, &other, now + DAY));
        let hidden = hide(hidden, &session, now + 20);
        assert!(hides(&hidden, &session, now + DAY));
        assert_eq!(hidden.len(), 2);
    }
}
