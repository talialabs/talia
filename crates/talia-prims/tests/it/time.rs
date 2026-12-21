use std::sync::{Arc, Mutex};
use std::time::Duration as Std;

use serde_json::Value;
use talia_prims::datetime::{Disambiguation, Parts, date_parse_in};
use talia_prims::{
    Clock, DateTimeUtc, Duration, ManualClock, Schedule, SeededRandom, Zone, timeout,
};

use crate::support::{all_match, rows};

#[test]
fn date_strings() {
    let new_york = Zone::named("America/New_York").unwrap();
    let mut failures = Vec::new();
    for (text, made, parsed) in
        rows::<(String, Option<i64>, Option<i64>)>(include_str!("../data/dates.jsonl"))
    {
        let got_made = DateTimeUtc::parse_in(&text, &new_york).map(DateTimeUtc::millis);
        let got_parsed = date_parse_in(&text, &new_york);
        if got_made != made || got_parsed != parsed {
            failures.push(format!(
                "{text:?}: make {got_made:?} not {made:?}, parse {got_parsed:?} not {parsed:?}"
            ));
        }
    }
    all_match(&failures);
}

#[test]
fn iso_format() {
    let mut failures = Vec::new();
    for (millis, text) in rows::<(i64, String)>(include_str!("../data/iso.jsonl")) {
        let instant = DateTimeUtc::from_millis(millis).unwrap();
        let back = DateTimeUtc::parse(&text).map(DateTimeUtc::millis);
        // Expanded years do not all read back in `Date.parse`.
        if instant.format_iso() != text || (text.len() == 24 && back != Some(millis)) {
            failures.push(format!("{millis}: {instant} not {text}, back {back:?}"));
        }
    }
    all_match(&failures);
}

#[test]
fn stored_form() {
    let at: DateTimeUtc = serde_json::from_str("\"2024-01-02T03:04:05+01:00\"").unwrap();
    assert_eq!(
        serde_json::to_string(&at).unwrap(),
        "\"2024-01-02T02:04:05.000Z\""
    );
    assert_eq!(at.format_iso_date(), "2024-01-02");
    assert!(serde_json::from_str::<DateTimeUtc>("\"soon\"").is_err());
    assert!(DateTimeUtc::from_millis(i64::MAX).is_none());
}

fn fields(
    [
        year,
        month,
        day,
        hour,
        minute,
        second,
        millisecond,
        week_day,
    ]: [i64; 8],
) -> Parts {
    Parts {
        year,
        month,
        day,
        hour,
        minute,
        second,
        millisecond,
        week_day,
    }
}

#[test]
fn zoned_parts() {
    let mut failures = Vec::new();
    for (zone, millis, expected) in
        rows::<(String, i64, [i64; 8])>(include_str!("../data/zone_parts.jsonl"))
    {
        let got = Zone::named(&zone)
            .unwrap()
            .parts(DateTimeUtc::from_millis(millis).unwrap());
        if got != fields(expected) {
            failures.push(format!("{zone} {millis}: {got:?}"));
        }
    }
    all_match(&failures);
}

#[test]
fn wall_clock_times() {
    let mut failures = Vec::new();
    let data = include_str!("../data/zone_wall.jsonl");
    for (zone, [year, month, day, hour, minute], how, expected) in
        rows::<(String, [i64; 5], String, i64)>(data)
    {
        let disambiguation = match how.as_str() {
            "earlier" => Disambiguation::Earlier,
            "later" => Disambiguation::Later,
            _ => Disambiguation::Compatible,
        };
        let wall = fields([year, month, day, hour, minute, 0, 0, 0]);
        let got = Zone::named(&zone)
            .unwrap()
            .resolve(wall, disambiguation)
            .map(DateTimeUtc::millis);
        if got != Some(expected) {
            failures.push(format!(
                "{zone} {year}-{month}-{day} {hour}:{minute} {how}: {got:?} not {expected}"
            ));
        }
    }
    all_match(&failures);
}

#[test]
fn zone_names() {
    assert_eq!(Zone::named("europe/london").unwrap().id(), "Europe/London");
    assert_eq!(Zone::utc().id(), "UTC");
    assert!(Zone::named("Mars/Olympus").is_none());
    assert!(Zone::named("").is_none());
}

#[test]
fn durations() {
    let mut failures = Vec::new();
    let data = include_str!("../data/durations.jsonl");
    for (kind, input, millis, format) in rows::<(String, Value, Value, Option<String>)>(data) {
        let got = match kind.as_str() {
            "text" => Duration::parse(input.as_str().unwrap()),
            "millis" => Some(Duration::from_millis(input.as_f64().unwrap())),
            _ => Some(Duration::from_hrtime(
                input[0].as_f64().unwrap(),
                input[1].as_f64().unwrap(),
            )),
        };
        let expected = match &millis {
            Value::String(infinite) => infinite.parse::<f64>().ok(),
            other => other.as_f64(),
        };
        let matches =
            got.map(Duration::as_millis) == expected && got.map(Duration::format) == format;
        if !matches {
            failures.push(format!("{kind} {input}: {got:?}, not {millis} {format:?}"));
        }
    }
    all_match(&failures);
}

#[test]
fn duration_json() {
    let one: Duration = serde_json::from_str("1500").unwrap();
    assert_eq!(one.to_std(), Std::from_millis(1500));
    assert_eq!(talia_json::to_string(&one).unwrap(), "1500");
    assert_eq!(talia_json::to_string(&Duration::Infinity).unwrap(), "null");
}

#[test]
fn schedules() {
    let second = Std::from_secs(1);
    let half_minute = Std::from_secs(30);
    let capped = || Schedule::exponential(second).at_most(half_minute);
    let mut failures = Vec::new();
    for (name, steps, expected) in
        rows::<(String, Vec<u64>, Vec<Option<f64>>)>(include_str!("../data/schedules.jsonl"))
    {
        let schedule = match name.as_str() {
            "spaced" => Schedule::spaced(Std::from_millis(500)),
            "exponential" => Schedule::exponential(Std::from_millis(100)),
            "capped" => capped(),
            "floored" => capped().at_least(Std::from_secs(5)),
            "within" => capped().within(Std::from_secs(3600)),
            "times" => Schedule::spaced(second).times(3),
            "jittered" => capped().jittered(),
            "jitteredFirst" => Schedule::exponential(second)
                .jittered()
                .at_most(half_minute),
            other => panic!("no schedule {other}"),
        };
        let random = SeededRandom::from_number(7);
        let mut run = schedule.run();
        let mut got = Vec::new();
        for now in steps {
            let delay = run.next(Std::from_millis(now), &random);
            got.push(delay.map(|delay| delay.as_secs_f64() * 1000.0));
            if delay.is_none() {
                break;
            }
        }
        // To the nanosecond.
        let close = got.len() == expected.len()
            && got.iter().zip(&expected).all(|pair| match pair {
                (Some(got), Some(expected)) => (got - expected).abs() < 2e-6,
                (got, expected) => got == expected,
            });
        if !close {
            failures.push(format!("{name}: {got:?}, not {expected:?}"));
        }
    }
    all_match(&failures);
}

#[tokio::test]
async fn manual_clock_wakes_as_test_clock_does() {
    let mut failures = Vec::new();
    let data = include_str!("../data/clock.jsonl");
    for (tasks, moves, expected) in
        rows::<(Vec<Vec<u64>>, Vec<u64>, Vec<(usize, usize, i64)>)>(data)
    {
        let clock = ManualClock::default();
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut running = Vec::new();
        for (task, delays) in tasks.iter().cloned().enumerate() {
            let (clock, log) = (clock.clone(), Arc::clone(&log));
            // The first sleep starts here, in the tasks' order.
            let first = clock.sleep(Std::from_millis(delays[0]));
            running.push(tokio::spawn(async move {
                first.await;
                log.lock().unwrap().push((task, 0, clock.now_millis()));
                for (step, delay) in delays.into_iter().enumerate().skip(1) {
                    clock.sleep(Std::from_millis(delay)).await;
                    log.lock().unwrap().push((task, step, clock.now_millis()));
                }
            }));
        }
        for step in &moves {
            clock.advance(Std::from_millis(*step)).await;
        }
        let got = log.lock().unwrap().clone();
        if got != expected {
            failures.push(format!("{tasks:?} {moves:?}: {got:?}, not {expected:?}"));
        }
        running.iter().for_each(tokio::task::JoinHandle::abort);
    }
    all_match(&failures);
}

#[tokio::test]
async fn manual_clock_timeouts_and_dropped_sleeps() {
    let clock = ManualClock::at(1_000);
    let waiting = tokio::spawn({
        let clock = clock.clone();
        async move {
            let never = std::future::pending::<()>();
            timeout(&clock, Std::from_secs(2), never).await
        }
    });
    clock.advance(Std::from_secs(1)).await;
    assert!(!waiting.is_finished());
    clock.set_millis(3_000).await;
    assert_eq!(waiting.await.unwrap(), None);
    assert_eq!(clock.monotonic(), Std::from_secs(2));

    let done = timeout(&clock, Std::from_secs(1), async { 5 }).await;
    assert_eq!(done, Some(5));
    drop(clock.sleep(Std::from_secs(1)));
    assert_eq!(clock.sleepers(), 0);
    clock.sleep(Std::ZERO).await;
}

#[tokio::test]
async fn retries_until_the_schedule_is_done() {
    let clock = ManualClock::default();
    let tried = Arc::new(Mutex::new(Vec::new()));
    let task = tokio::spawn({
        let (clock, tried) = (clock.clone(), Arc::clone(&tried));
        async move {
            let schedule = Schedule::exponential(Std::from_secs(2)).times(3);
            let random = SeededRandom::from_number(0);
            let attempt = || {
                tried.lock().unwrap().push(clock.now_millis());
                async { Err::<(), _>("no") }
            };
            talia_prims::schedule::retry(&schedule, &clock, &random, |_| true, attempt).await
        }
    });
    clock.advance(Std::from_secs(60)).await;
    assert_eq!(task.await.unwrap(), Err("no"));
    assert_eq!(*tried.lock().unwrap(), [0, 2_000, 6_000, 14_000]);
}
