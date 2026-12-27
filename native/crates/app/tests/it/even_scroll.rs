//! A glide on the trackpad moves by the same in every frame (`rune_host::input::even_scroll`),
//! though its reports do not come in step with the screen and the times written on them are off.

use std::time::{Duration, Instant};

use rune::GesturePhase::{self, Began, Ended, Moved};
use rune_host::input::even_scroll::{BEHIND, EvenScroll, Movement};

const FRAME: Duration = Duration::from_nanos(8_333_333);

struct Report {
    /// The time written on it.
    at: Duration,
    /// When the app hears of it.
    heard: Duration,
    y: f64,
    phase: GesturePhase,
}

/// `count` reports of 10 points, one to each frame, written up to 4 ms late and then 0.5 to
/// 1.5 ms on their way.
fn glide(count: u32) -> Vec<Report> {
    (0..count)
        .map(|n| {
            let late = [0, 700, 200, 4_000, 0, 400, 1_100][n as usize % 7];
            let at = FRAME * n + Duration::from_micros(late);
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
                scroll.push(movement(start, report), FRAME);
            }
            let until = now.checked_sub(BEHIND).map(|until| start + until);
            let mut even = 0.0;
            // Before the first moment there is nothing to take.
            let until = until.map(|until| scroll.frame(until));
            while let Some(moved) = until.and_then(|until| scroll.take(Some(until))) {
                even += moved.y;
            }
            (even, came)
        })
        .unzip()
}

#[test]
fn a_glide_moves_by_the_same_in_every_frame() {
    // Wherever between two reports the frames fall.
    for after in 0..8 {
        let drawn: Vec<_> = (0..240)
            .map(|n| FRAME * n + Duration::from_millis(after))
            .collect();
        let (even, came) = both_ways(&glide(300), &drawn);
        // At first the glide gets behind little by little.
        for moved in &even[12..] {
            assert!((moved - 10.0).abs() < 0.7, "{moved} instead of 10");
        }
        // As they come, some frames stand still and some move by twice as much.
        if after == 1 {
            assert!(came[4..].contains(&0.0));
            assert!(came[4..].contains(&20.0));
        }
    }
}

#[test]
fn a_frame_that_comes_late_moves_by_what_it_missed() {
    let drawn: Vec<_> = (0..60).filter(|n| *n != 30).map(|n| FRAME * n).collect();
    let (even, _) = both_ways(&glide(80), &drawn);
    assert!((even[30] - 20.0).abs() < 1.0);
    assert!((even[31] - 10.0).abs() < 0.7);
}

#[test]
fn everything_arrives_once_and_in_order() {
    let reports = glide(20);
    let start = Instant::now();
    let mut scroll = EvenScroll::default();
    for report in &reports {
        scroll.push(movement(start, report), FRAME);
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
        scroll.push(report, FRAME);
    }
    assert!(scroll.take(Some(start + FRAME / 2)).is_some());
    let rest: Vec<_> = std::iter::from_fn(|| scroll.take(None)).collect();
    assert!(scroll.is_empty());
    assert!(!scroll.is_gliding());
    let last = rest.last().expect("the end");
    assert_eq!((last.phase, last.cancelled), (Ended, true));
}

/// The first report after a rest is not spread over the whole rest.
#[test]
fn a_rest_is_not_part_of_the_next_movement() {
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
    scroll.push(report(Duration::from_secs(1), Began), FRAME);
    while scroll.take(None).is_some() {}
    // All that has come is shown, but its end has not come yet.
    assert!(scroll.is_empty() && scroll.is_gliding());
    scroll.push(report(Duration::from_secs(2), Moved), FRAME);
    assert!(
        scroll
            .take(Some(start + Duration::from_millis(1_980)))
            .is_none()
    );
    let half = scroll
        .take(Some(start + Duration::from_secs(2) - FRAME / 2))
        .expect("a part of it");
    assert!((half.y - 3.0).abs() < 0.001);
}

/// What was scrolled with a key held down stays apart from what was scrolled without it.
#[test]
fn movement_with_other_keys_is_not_added_up() {
    let start = Instant::now();
    let mut scroll = EvenScroll::default();
    for (n, with) in [(1, "none"), (2, "none"), (3, "shift")] {
        let moved = Movement {
            at: start + FRAME * n,
            x: 1.0,
            y: 0.0,
            phase: Moved,
            cancelled: false,
            with,
        };
        scroll.push(moved, FRAME);
    }
    let taken: Vec<_> = std::iter::from_fn(|| scroll.take(None))
        .map(|moved| (moved.x, moved.with))
        .collect();
    assert_eq!(taken, [(2.0, "none"), (1.0, "shift")]);
}

/// macOS makes one report of three when the app was busy: it goes into three frames.
#[test]
fn a_report_that_stands_for_three_is_spread_over_three() {
    let start = Instant::now() + Duration::from_secs(1);
    let mut scroll = EvenScroll::default();
    for (n, y, phase) in [(0, 10.0, Began), (1, 10.0, Moved), (4, 30.0, Moved)] {
        let report = Report {
            at: FRAME * n,
            heard: FRAME * n,
            y,
            phase,
        };
        scroll.push(movement(start, &report), FRAME);
    }
    for n in 0..=4 {
        let moved: f64 = std::iter::from_fn(|| scroll.take(Some(start + FRAME * n)))
            .map(|moved| moved.y)
            .sum();
        assert!((moved - 10.0).abs() < 0.001, "{moved} in frame {n}");
    }
    assert!(scroll.is_empty());
}

/// A screen of 60 frames a second gets two reports to each.
#[test]
fn a_slower_screen_glides_evenly_too() {
    let start = Instant::now() + Duration::from_secs(1);
    let mut scroll = EvenScroll::default();
    for report in &glide(200) {
        scroll.push(movement(start, report), FRAME * 2);
    }
    for n in 0..90 {
        let until = scroll.frame(start + FRAME * 2 * n);
        let moved: f64 = std::iter::from_fn(|| scroll.take(Some(until)))
            .map(|moved| moved.y)
            .sum();
        assert!(n < 3 || (moved - 20.0).abs() < 1.0, "{moved} in frame {n}");
    }
}

/// Only where the reports fit into the frames; and wherever they come more often than that, what
/// waits does not grow.
#[test]
fn a_screen_that_does_not_fit_is_left_alone() {
    let suits = |hertz: f64| EvenScroll::<()>::suits(Duration::from_secs_f64(1.0 / hertz));
    assert!([59.94, 60.0, 119.88, 120.0].into_iter().all(suits));
    assert!(
        ![50.0, 75.0, 100.0, 144.0, 165.0, 240.0]
            .into_iter()
            .any(suits)
    );

    let start = Instant::now() + Duration::from_secs(1);
    let mut scroll = EvenScroll::default();
    let often = Duration::from_micros(6_900);
    for n in 0..300 {
        let report = Report {
            at: often * n,
            heard: often * n,
            y: 1.0,
            phase: if n == 0 { Began } else { Moved },
        };
        scroll.push(movement(start, &report), FRAME);
    }
    let last = start + often * 299;
    while scroll.take(Some(last + FRAME)).is_some() {}
    assert!(scroll.is_empty());
}

/// The fingers leave the trackpad: the page goes on in the next frame already.
#[test]
fn a_glide_does_not_begin_with_a_rest() {
    let start = Instant::now() + Duration::from_secs(1);
    for after in 1..8 {
        let mut scroll = EvenScroll::default();
        let mut coming = (0..40).map(|n| (FRAME * n, if n == 0 { Began } else { Moved }));
        let mut next = coming.next();
        for frame in 0..30 {
            let now = FRAME * frame + Duration::from_millis(after);
            while let Some((at, phase)) = next.filter(|(at, _)| *at <= now) {
                let report = Report {
                    at,
                    heard: at,
                    y: 10.0,
                    phase,
                };
                scroll.push(movement(start, &report), FRAME);
                next = coming.next();
            }
            let until = scroll.frame(start + now - BEHIND);
            let moved: f64 = std::iter::from_fn(|| scroll.take(Some(until)))
                .map(|moved| moved.y)
                .sum();
            assert!((7.9..10.1).contains(&moved), "{moved} in frame {frame}");
        }
    }
}
