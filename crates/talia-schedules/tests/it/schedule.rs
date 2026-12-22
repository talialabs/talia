//! `talia_schedules::schedule` against what upstream's `Schedule.ts` answered
//! (`tests/upstream/regenerate.sh`).

use serde_json::Value;
use talia_contracts_rpc::ScheduledTaskSchedule;
use talia_prims::{DateTimeUtc, Zone};
use talia_schedules::schedule::{
    current_fixed_time_slot, is_missed_fixed_time_run, is_same_schedule, next_scheduled_run_at,
    parse_time_of_day,
};

struct Recorded {
    zones: Vec<Zone>,
    file: Value,
}

impl Recorded {
    fn read() -> Self {
        let file: Value = serde_json::from_str(include_str!("../schedule.json")).expect("JSON");
        let zones = file["zones"]
            .as_array()
            .expect("the zones")
            .iter()
            .map(|name| Zone::named(name.as_str().expect("a name")).expect("a zone"))
            .collect();
        Self { zones, file }
    }

    fn rows(&self, name: &str) -> &[Value] {
        self.file[name].as_array().expect("the cases")
    }

    fn zone(&self, index: &Value) -> &Zone {
        &self.zones[usize::try_from(index.as_u64().expect("an index")).expect("an index")]
    }
}

fn schedule(value: &Value) -> ScheduledTaskSchedule {
    serde_json::from_value(value.clone()).expect("a schedule")
}

fn instant(value: &Value) -> DateTimeUtc {
    DateTimeUtc::from_millis(value.as_i64().expect("an instant")).expect("in range")
}

/// Fails with the first few cases that differ, not thousands.
fn assert_none_differ(differing: &[String], cases: usize) {
    assert!(
        differing.is_empty(),
        "{} of {cases} cases differ, among them:\n{}",
        differing.len(),
        differing[..differing.len().min(8)].join("\n")
    );
}

#[test]
fn next_run_times_are_upstreams() {
    let recorded = Recorded::read();
    let rows = recorded.rows("next");
    assert!(rows.len() > 4000);
    let differing: Vec<String> = rows
        .iter()
        .filter_map(|row| {
            let zone = recorded.zone(&row[1]);
            let due = (!row[3].is_null()).then(|| instant(&row[3]));
            let ours = next_scheduled_run_at(&schedule(&row[0]), instant(&row[2]), due, zone);
            let theirs = row[4].as_i64();
            (ours.map(DateTimeUtc::millis) != theirs).then(|| {
                format!(
                    "{} {} from {} due {}: upstream {:?}, talia {:?}",
                    zone.id(),
                    row[0],
                    instant(&row[2]),
                    row[3],
                    theirs
                        .and_then(DateTimeUtc::from_millis)
                        .map(|at| at.to_string()),
                    ours.map(|at| at.to_string()),
                )
            })
        })
        .collect();
    assert_none_differ(&differing, rows.len());
}

#[test]
fn equal_schedules_are_upstreams() {
    let recorded = Recorded::read();
    let rows = recorded.rows("same");
    let differing: Vec<String> = rows
        .iter()
        .filter(|row| {
            let ours = is_same_schedule(
                &schedule(&row[0]),
                &schedule(&row[1]),
                recorded.zone(&row[2]),
            );
            Some(ours) != row[3].as_bool()
        })
        .map(Value::to_string)
        .collect();
    assert_none_differ(&differing, rows.len());
}

#[test]
fn missed_runs_and_current_slots_are_upstreams() {
    let recorded = Recorded::read();
    for row in recorded.rows("missed") {
        let ours = is_missed_fixed_time_run(&schedule(&row[0]), instant(&row[1]), instant(&row[2]));
        assert_eq!(Some(ours), row[3].as_bool(), "{row}");
    }
    let rows = recorded.rows("slot");
    let differing: Vec<String> = rows
        .iter()
        .filter(|row| {
            let ours = current_fixed_time_slot(
                &schedule(&row[0]),
                instant(&row[2]),
                recorded.zone(&row[1]),
            );
            ours.map(DateTimeUtc::millis) != row[3].as_i64()
        })
        .map(Value::to_string)
        .collect();
    assert_none_differ(&differing, rows.len());
}

#[test]
fn times_of_day_are_upstreams() {
    for row in Recorded::read().rows("time") {
        let ours = parse_time_of_day(row[0].as_str().expect("a text"));
        let theirs = row[1]
            .as_object()
            .map(|time| (time["hour"].as_i64(), time["minute"].as_i64()));
        assert_eq!(
            ours.map(|time| (Some(time.hour), Some(time.minute))),
            theirs,
            "{row}"
        );
    }
}
