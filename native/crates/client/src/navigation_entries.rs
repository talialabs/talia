//! Which pages have no button in the bottom row of the sidebar (`useHiddenNavigationEntries.ts`):
//! a choice of this device, kept as the list of what is hidden.

use serde_json::{Value, json};

/// The setting's id, the web app's.
pub const ID: &str = "navigation-entries";
/// What it is kept under.
pub const HIDDEN: &str = "hiddenNavigationEntries";

/// The entries that can be hidden, by the web app's names and in its order
/// (`OPTIONAL_NAVIGATION_ENTRIES`). Workflows have an entry only here.
pub const PULL_REQUESTS: &str = "pullRequests";
pub const ISSUES: &str = "issues";
pub const WORKFLOWS: &str = "workflows";
pub const USAGE: &str = "usage";
const ALL: [&str; 4] = [PULL_REQUESTS, ISSUES, WORKFLOWS, USAGE];

#[must_use]
pub fn hides(kept: &Value, entry: &str) -> bool {
    let mut hidden = kept.as_array().into_iter().flatten();
    hidden.any(|one| one == entry)
}

/// Whether it hides an entry that exists.
#[must_use]
pub fn hides_any(kept: &Value) -> bool {
    ALL.iter().any(|entry| hides(kept, entry))
}

/// What is kept once `entry` is hidden or shown: nothing where all are shown. A name of a later
/// version stays.
#[must_use]
pub fn set(kept: &Value, entry: &str, hidden: bool) -> Value {
    let others = kept.as_array().into_iter().flatten();
    let mut next: Vec<Value> = others.filter(|one| *one != entry).cloned().collect();
    if hidden {
        next.push(json!(entry));
    }
    if next.is_empty() {
        Value::Null
    } else {
        next.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_hidden_once_and_nothing_is_kept_when_all_are_shown() {
        let one = set(&Value::Null, ISSUES, true);
        assert_eq!(one, json!(["issues"]));
        assert_eq!(set(&one, ISSUES, true), one);
        let two = set(&one, USAGE, true);
        assert!(hides(&two, ISSUES) && hides(&two, USAGE));
        assert!(!hides(&two, PULL_REQUESTS));
        assert_eq!(set(&set(&two, ISSUES, false), USAGE, false), Value::Null);
    }

    #[test]
    fn what_is_not_known_hides_nothing_and_stays() {
        for kept in [Value::Null, json!("issues"), json!({"issues": true})] {
            assert!(!hides_any(&kept), "{kept}");
        }
        let later = json!(["boards"]);
        assert!(!hides_any(&later));
        assert_eq!(set(&later, USAGE, true), json!(["boards", "usage"]));
    }
}
