//! Where the processor draws the window, the work of a frame does not lengthen the time to the next
//! (`rune_host::window::cpu_first::next_frame_at`).

use std::time::{Duration, Instant};

use rune_host::window::cpu_first::{monitor_frame_interval, next_frame_at};

fn frames_in_a_second(work: Duration) -> usize {
    let interval = monitor_frame_interval(None);
    let start = Instant::now();
    let (mut began, mut frames) = (start, 0);
    while began < start + Duration::from_millis(999) {
        frames += 1;
        began = next_frame_at(began, began + work, interval);
    }
    frames
}

#[test]
fn the_work_of_a_frame_is_part_of_its_interval() {
    assert_eq!(frames_in_a_second(Duration::ZERO), 60);
    assert_eq!(frames_in_a_second(Duration::from_millis(8)), 60);
}

#[test]
fn after_a_frame_longer_than_the_interval_the_next_begins_when_it_is_done() {
    assert_eq!(frames_in_a_second(Duration::from_millis(25)), 40);
}
