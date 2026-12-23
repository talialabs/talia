//! What the manifest says of the drivers, compared with
//! `tests/fixtures/ratings.json`.

use std::sync::Arc;

use serde_json::Value;
use talia_claude::ClaudeModels;
use talia_claude::compatibility::satisfies;
use talia_claude::models::Place;
use talia_claude::online::Nobody;
use talia_claude::provider_catalog::classify;
use talia_prims::ManualClock;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/ratings.json")).unwrap()
}

fn list(value: &Value) -> &Vec<Value> {
    value.as_array().unwrap()
}

/// This build's manifest, on the day of the recording.
fn models(now: i64) -> ClaudeModels {
    ClaudeModels::new(Arc::new(Nobody), move || Place {
        cache: None,
        clock: Arc::new(ManualClock::at(now)),
        checks: Box::new(|| false),
    })
}

#[test]
fn versions_are_in_a_range_as_upstream_reads_it() {
    let recorded = fixture();
    for case in list(&recorded["within"]) {
        let range = case["range"].as_str().unwrap();
        let satisfied: Vec<&Value> = list(&recorded["ranged"])
            .iter()
            .filter(|version| satisfies(version.as_str().unwrap(), range))
            .collect();
        assert_eq!(
            satisfied,
            list(&case["satisfied"]).iter().collect::<Vec<_>>(),
            "{range:?}"
        );
    }
}

#[test]
fn every_drivers_versions_are_rated_as_upstream_rates_them() {
    let recorded = fixture();
    let models = models(0);
    for case in list(&recorded["ratings"]) {
        let driver = case["driver"].as_str().unwrap();
        for (version, expected) in list(&recorded["versions"])
            .iter()
            .zip(list(&case["advisories"]))
        {
            let advisory = models.compatibility(driver, version.as_str());
            let advisory = advisory.unwrap_or(Value::Null);
            assert_eq!(&advisory, expected, "{driver} {version}");
        }
    }
}

#[test]
fn a_snapshot_is_rated_as_upstream_rates_it() {
    let models = models(0);
    for case in list(&fixture()["applied"]) {
        let mut snapshot = case["before"].clone();
        models.rate(&mut snapshot);
        assert_eq!(snapshot, case["after"], "{}", case["before"]);
    }
}

#[test]
fn listed_models_are_marked_as_upstream_marks_them() {
    let recorded = fixture();
    let models = models(recorded["now"].as_i64().unwrap());
    for case in list(&recorded["classified"]) {
        let driver = case["driver"].as_str().unwrap();
        let catalog = models.provider_catalog(driver);
        let mut listed = list(&case["before"]).clone();
        let slugs: Vec<String> = listed
            .iter()
            .map(|model| model["slug"].as_str().unwrap().to_owned())
            .collect();
        classify(&mut listed, catalog.as_ref(), |slug| {
            family(driver, &slugs, slug)
        });
        assert_eq!(&listed, list(&case["after"]), "{driver} {}", case["before"]);
    }
}

/// `codexModelFamily` and `legacyAntigravityFamily`, for the ids recorded.
fn family(driver: &str, listed: &[String], slug: &str) -> String {
    if driver == "codex" {
        return slug.strip_prefix("openai.").unwrap_or(slug).to_owned();
    }
    if listed.iter().any(|one| one == slug) {
        return slug.to_owned();
    }
    let family = listed.iter().filter(|one| {
        slug.strip_prefix(one.as_str())
            .is_some_and(|rest| rest.starts_with('-'))
    });
    let family = family.max_by_key(|one| one.len());
    family.map_or_else(|| slug.to_owned(), Clone::clone)
}
