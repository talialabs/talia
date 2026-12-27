//! A glide on the trackpad moves by the same in every frame (`rune_host::input::even_scroll`),
//! though its reports do not come in step with the screen.

use std::time::{Duration, Instant};

use rune::GesturePhase::{self, Began, Ended, Moved};
use rune_host::input::even_scroll::{BEHIND, EvenScroll, Movement};

const FRAME: Duration = Duration::from_nanos(8_333_333);

struct Report {
    at: Duration,
    /// When the app hears of it.
    heard: Duration,
    y: f64,
    phase: GesturePhase,
}

/// `count` reports of 10 points, a little less often than the screen draws, each 0.5 to 1.5 ms on its way.
fn glide(count: u32) -> Vec<Report> {
    (0..count)
        .map(|n| {
            let at = Duration::from_micros(8_400) * n;
            let phase = match n {
                0 => Began,
                n if n + 1 == count => Ended,
                _ => Moved,
            };
            let way = Duration::from_micros(500 + u64::from(n * 7 % 5) * 250);
            Report {
                at,
                heard: at + way,
                y: 10.0,
                phase,
            }
        })
        .collect()
}

fn movement(start: Instant, report: &Report) -> Movement<()> {
    Movement {
        at: start + report.at,
        x: 0.0,
        y: report.y,
        phase: report.phase,
        cancelled: false,
        with: (),
    }
}

/// What each frame moves by, with a frame drawn at each of `drawn`: in even steps, and as Rune
/// does it, with whatever has come by then.
fn both_ways(reports: &[Report], drawn: &[Duration]) -> (Vec<f64>, Vec<f64>) {
    let start = Instant::now();
    let mut scroll = EvenScroll::default();
    let mut coming = reports.iter().peekable();
    drawn
        .iter()
        .map(|now| {
            let mut came = 0.0;
            while let Some(report) = coming.next_if(|report| report.heard <= *now) {
                came += report.y;
                scroll.push(movement(start, report));
            }
            let until = now.checked_sub(BEHIND).map(|until| start + until);
            let mut even = 0.0;
            // Before the first moment there is nothing to take.
            while let Some(moved) = until.and_then(|until| scroll.take(Some(until))) {
                even += moved.y;
            }
            (even, came)
        })
        .unzip()
}

#[test]
fn a_glide_moves_by_the_same_in_every_frame() {
    let drawn: Vec<_> = (0..240).map(|n| FRAME * n).collect();
    let (even, came) = both_ways(&glide(300), &drawn);
    // The first frames begin the glide.
    let step = 10.0 * FRAME.as_secs_f64() / 0.0084;
    for moved in &even[4..] {
        assert!((moved - step).abs() < 0.001, "{moved} instead of {step}");
    }
    // As they come, some frames stand still and some move by twice as much.
    assert!(came[4..].contains(&0.0));
    assert!(came[4..].contains(&20.0));
}

#[test]
fn a_frame_that_comes_late_moves_by_what_it_missed() {
    let drawn: Vec<_> = (0..60).filter(|n| *n != 30).map(|n| FRAME * n).collect();
    let (even, _) = both_ways(&glide(80), &drawn);
    assert!((even[30] - 2.0 * even[29]).abs() < 0.001);
    assert!((even[31] - even[29]).abs() < 0.001);
}

#[test]
fn everything_arrives_once_and_in_order() {
    let reports = glide(20);
    let start = Instant::now();
    let mut scroll = EvenScroll::default();
    for report in &reports {
        scroll.push(movement(start, report));
    }
    let mut moves = Vec::new();
    for frame in 0..40 {
        while let Some(moved) = scroll.take(Some(start + FRAME * frame)) {
            moves.push(moved);
        }
    }
    assert!(scroll.is_empty());
    let sum: f64 = moves.iter().map(|moved| moved.y).sum();
    assert!((sum - 200.0).abs() < 0.001);
    assert!(moves.iter().all(|moved| moved.y >= 0.0));
    assert!(moves.is_sorted_by_key(|moved| moved.at));
    assert_eq!(moves.first().map(|moved| moved.phase), Some(Began));
    assert_eq!(moves.last().map(|moved| moved.phase), Some(Ended));
    assert!(
        moves[1..moves.len() - 1]
            .iter()
            .all(|moved| moved.phase == Moved)
    );
}

/// A press, a key or a covered window does not wait for frames.
#[test]
fn all_of_it_can_be_taken_at_once() {
    let start = Instant::now();
    let mut scroll = EvenScroll::default();
    for (n, phase) in [(0, Began), (1, Moved), (2, Moved), (3, Ended)] {
        let mut report = movement(
            start,
            &Report {
                at: FRAME * n,
                heard: FRAME * n,
                y: 4.0,
                phase,
            },
        );
        report.cancelled = phase == Ended;
        scroll.push(report);
    }
    assert!(scroll.take(Some(start + FRAME / 2)).is_some());
    let rest: Vec<_> = std::iter::from_fn(|| scroll.take(None)).collect();
    assert!(scroll.is_empty());
    let last = rest.last().expect("the end");
    assert_eq!((last.phase, last.cancelled), (Ended, true));
}

/// The first report after a rest is not spread over the whole rest.
#[test]
fn a_rest_of_the_fingers_is_not_part_of_the_next_movement() {
    let start = Instant::now();
    let mut scroll = EvenScroll::default();
    let report = |at: Duration, phase| {
        movement(
            start,
            &Report {
                at,
                heard: at,
                y: 6.0,
                phase,
            },
        )
    };
    scroll.push(report(Duration::from_secs(1), Began));
    while scroll.take(None).is_some() {}
    scroll.push(report(Duration::from_secs(2), Moved));
    assert!(
        scroll
            .take(Some(start + Duration::from_millis(1_980)))
            .is_none()
    );
    let half = scroll
        .take(Some(start + Duration::from_secs(2) - FRAME))
        .expect("a part of it");
    assert!((half.y - 3.0).abs() < 0.001);
}

/// What was scrolled with a key held down stays apart from what was scrolled without it.
#[test]
fn movement_with_other_keys_is_not_added_up() {
    let start = Instant::now();
    let mut scroll = EvenScroll::default();
    for (n, with) in [(1, "none"), (2, "none"), (3, "shift")] {
        scroll.push(Movement {
            at: start + FRAME * n,
            x: 1.0,
            y: 0.0,
            phase: Moved,
            cancelled: false,
            with,
        });
    }
    let taken: Vec<_> = std::iter::from_fn(|| scroll.take(None))
        .map(|moved| (moved.x, moved.with))
        .collect();
    assert_eq!(taken, [(2.0, "none"), (1.0, "shift")]);
}
