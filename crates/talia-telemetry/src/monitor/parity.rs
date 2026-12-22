//! The tree and the history against what upstream's own `mergeProcesses`,
//! `buildResourceTelemetryHistory` and `ProcessResourceMonitor` made of the
//! same readings (`tests/oracle/monitor.mjs`).

use std::sync::Arc;

use serde_json::Value;

use super::model::{self, Counters, Previous, Sample};
use super::{history, process_history, telemetry_history};

fn recorded() -> Value {
    let packed = include_bytes!("../../tests/fixtures/monitor.json.zst");
    let text = zstd::decode_all(packed.as_slice()).expect("the recording unpacks");
    serde_json::from_slice(&text).expect("the recording is JSON")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

fn number(value: &Value) -> u64 {
    value.as_u64().expect("a number")
}

fn samples(case: &Value) -> Vec<Sample> {
    let read = |snapshot: &Value| serde_json::from_value(snapshot.clone()).expect("a reading");
    list(&case["snapshots"]).iter().map(read).collect()
}

/// The bytes on the wire: the order of the keys and the form of the numbers
/// count.
fn same(ours: impl serde::Serialize, theirs: &Value, about: &str) {
    let ours = serde_json::to_value(ours).expect("it encodes");
    assert_eq!(
        talia_json::stringify(&ours),
        talia_json::stringify(theirs),
        "{about}"
    );
}

#[test]
fn the_tree_and_its_sums_are_upstreams_reading_after_reading() {
    let recorded = recorded();
    let server = u32::try_from(number(&recorded["serverPid"])).expect("a pid");
    let mut readings = 0;
    for (index, case) in list(&recorded["cases"]).iter().enumerate() {
        let mut previous = Previous::new();
        let mut counters = Counters::default();
        for (step, (sample, live)) in samples(case).iter().zip(list(&case["live"])).enumerate() {
            let about = format!("case {index}, reading {step}");
            let (deltas, next) = model::merge(server, sample, &previous);
            model::count(&mut counters, &deltas, &next, &previous);
            previous = next;
            let processes: Vec<_> = deltas.iter().map(|delta| &delta.process).collect();
            same(processes, &live["processes"], &about);
            same(model::groups(&deltas, counters), &live["groups"], &about);
            readings += 1;
        }
    }
    assert!(readings > 250, "{readings}");
}

#[test]
fn both_histories_are_upstreams() {
    let recorded = recorded();
    let server = u32::try_from(number(&recorded["serverPid"])).expect("a pid");
    let (mut reads, mut incremental) = (0, 0);
    for (index, case) in list(&recorded["cases"]).iter().enumerate() {
        let samples: Vec<Arc<Sample>> = samples(case).into_iter().map(Arc::new).collect();
        for (which, read) in list(&case["reads"]).iter().enumerate() {
            let about = format!("case {index}, read {which}: {}", read["since"]);
            let at = i64::try_from(number(&read["readAt"])).expect("a time");
            let build = || {
                history::build(
                    at,
                    number(&read["windowMs"]),
                    number(&read["bucketMs"]),
                    read["since"].as_u64(),
                    server,
                    &samples,
                )
            };
            let health = || {
                serde_json::from_value(read["history"]["health"].clone()).expect("a health")
            };
            let built = build();
            incremental += u32::from(built.incremental);
            same(
                telemetry_history(at, built, 1_000, health()),
                &read["history"],
                &about,
            );
            same(
                process_history(at, build(), 1_000, health()),
                &read["legacy"],
                &about,
            );
            reads += 1;
        }
    }
    assert!(reads >= 90 && incremental > 0, "{reads} {incremental}");
}
