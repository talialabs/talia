//! The addresses that the machine told itself, so that the next start tries them. They are nothing
//! that the person saved, so they are here and not with the saved servers.

use serde_json::{Value, json};

use super::disk::{Job, Place, VERSION};
use crate::routes::{Found, FoundWays, MOST_FOUND};

/// `checked`: nothing of it is in doubt. While something is, `told` says so itself
/// ([`FoundWays::from_before`]), so that writing it ends no doubt.
pub(super) fn job(told: &FoundWays) -> Job {
    let checked = !told.from_before;
    Job::Found(json!({"version": VERSION, "told": told, "sure": true, "checked": checked}))
}

/// None when there is none that can be read. Then whether the file is as this version writes it. An
/// app from before did not write `sure`: of what it kept only the plain ones at home stay, and the
/// machine tells the others again. A later one wrote `sure` and no `checked`: it kept those at home from
/// before that as well.
pub(super) fn read(place: &Place) -> Option<(FoundWays, bool)> {
    let text = std::fs::read(place.found()).ok()?;
    let mut file: Value = serde_json::from_slice(&text).ok()?;
    if file["version"] != VERSION {
        return None;
    }
    let sure = file["sure"] == true;
    let mut told: FoundWays = serde_json::from_value(file["told"].take()).ok()?;
    told.found
        .retain(|one| one.is_used() && (sure || one.stays_from_before()));
    told.found.truncate(MOST_FOUND);
    let checked = sure && file["checked"] == true;
    told.from_before |= !checked && told.found.iter().any(Found::stays_from_before);
    Some((told, sure))
}
