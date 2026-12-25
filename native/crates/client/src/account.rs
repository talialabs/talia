//! The account a message goes to where the wanted one is gone or turned off, by refurnish's rules
//! (`resolveComposerProviderSelection`, `deriveLockedProvider`, `threadSupportsProviderHandoff`).

use serde_json::Value;

use crate::spread;

/// What binds a thread that has begun and that no other program can go on with.
#[derive(Clone, Copy, Debug)]
pub struct Bound<'a> {
    /// The account it is on.
    pub own: &'a str,
    /// The program behind its session, where that is known.
    pub driver: Option<&'a str>,
}

fn text<'a>(one: &'a Value, key: &str) -> &'a str {
    one[key].as_str().unwrap_or_default()
}

/// `isProviderInstanceHealthy`, of an account that is on.
fn healthy(one: &Value) -> bool {
    let all = |key: &str| one[key].as_array().into_iter().flatten();
    match text(one, "status") {
        "ready" => true,
        "warning" => all("models").any(|model| {
            model["subProvider"].is_string()
                && all("subProviders").any(|backend| {
                    backend["name"] == model["subProvider"]
                        && backend["unavailableReason"].is_null()
                })
        }),
        _ => false,
    }
}

/// The first of the `wanted` accounts that can be used, else another that takes its place, of the
/// same program if there is one: for a thread that is `bound` only such a one, and of the same
/// session where that is known. None where there is none.
#[must_use]
pub fn taken<'a>(
    config: &'a Value,
    project: &str,
    wanted: &[&str],
    bound: Option<Bound<'_>>,
) -> Option<&'a str> {
    let told: Vec<&Value> = config["providers"].as_array()?.iter().collect();
    let find = |id: &str| told.iter().find(|one| one["instanceId"] == id).copied();
    let driver_of = |id: &str| find(id).map(|one| text(one, "driver"));
    // Each program's own account comes before those that were added (`sortProviderInstanceEntries`).
    let mut all: Vec<&Value> = Vec::new();
    for one in &told {
        let driver = &one["driver"];
        if all.iter().any(|known| known["driver"] == *driver) {
            continue;
        }
        let same = || told.iter().filter(|other| other["driver"] == *driver);
        all.extend(same().filter(|one| one["instanceId"] == *driver));
        all.extend(same().filter(|one| one["instanceId"] != *driver));
    }

    // An account that is gone does not say its program; then only its own name can.
    let program = bound.map(|bound| {
        (bound.driver.filter(|driver| !driver.is_empty()))
            .or_else(|| driver_of(bound.own))
            .unwrap_or(bound.own)
    });
    let first = wanted.iter().find(|id| !id.is_empty());
    let driver = program
        .or_else(|| first.and_then(|id| driver_of(id)))
        .or_else(|| all.first().map(|one| text(one, "driver")))?;
    let session = bound.and_then(|bound| find(bound.own));
    let session = session.and_then(|own| own["continuation"]["groupKey"].as_str());
    let session = session.filter(|key| !key.is_empty());
    // One's history must not get into another profile of Google's.
    let exact = bound.filter(|_| program == Some("antigravity") && session.is_none());
    let fits: Vec<&Value> = (all.into_iter())
        .filter(|one| program.is_none_or(|driver| one["driver"] == driver))
        .filter(|one| session.is_none_or(|key| one["continuation"]["groupKey"] == key))
        .filter(|one| exact.is_none_or(|bound| one["instanceId"] == bound.own))
        .filter(|one| spread::on(config, project, one))
        .collect();
    let named = |id: &&str| fits.iter().find(|one| one["instanceId"] == **id).copied();
    let best = |fits: &[&'a Value]| {
        (fits.iter().find(|one| healthy(one)))
            .or_else(|| fits.iter().find(|one| one["status"] != "error"))
            .copied()
    };
    let same: Vec<&Value> = (fits.iter().copied())
        .filter(|one| one["driver"] == driver)
        .collect();
    { wanted.iter().find_map(named) }
        .or_else(|| best(&same))
        .or_else(|| best(&fits))
        .and_then(|one| one["instanceId"].as_str())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Bound, taken};

    /// What refurnish's own code gives (`tests/upstream/account.mjs`).
    #[test]
    fn the_account_is_the_one_refurnish_takes() {
        let text = include_str!("../tests/upstream/expected/account.json");
        let all: Value = serde_json::from_str(text).expect("the cases");
        let cases = all["cases"].as_array().expect("cases");
        assert!(cases.len() > 1_000, "{}", cases.len());
        for case in cases {
            let at = usize::try_from(case[0].as_u64().expect("a number")).expect("a number");
            let config = json!({"providers": all["accounts"][at]});
            let wanted = case[1].as_array().expect("wanted").iter();
            let wanted: Vec<&str> = wanted.filter_map(Value::as_str).collect();
            let bound = case[2].as_str().map(|own| Bound {
                own,
                driver: case[3].as_str(),
            });
            let found = taken(&config, "lamp", &wanted, bound);
            assert_eq!(found, case[4].as_str(), "{case}");
        }
    }
}
