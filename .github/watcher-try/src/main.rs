//! Watches and leaves folders as fast as it can. Ends with 1 when a call takes 12 seconds.
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

fn main() {
    let top = std::env::temp_dir().join(format!("watcher-try-{}", std::process::id()));
    let calls: Vec<_> = (0..6).map(|_| Arc::new(AtomicU64::new(0))).collect();
    // The gap is short: a busy machine makes it longer.
    for _ in 0..6 {
        std::thread::spawn(|| loop { std::hint::spin_loop() });
    }
    for (at, calls) in calls.iter().cloned().enumerate() {
        let (a, b) = (top.join(format!("{at}a")), top.join(format!("{at}b")));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::thread::spawn(move || {
            let mut watcher = RecommendedWatcher::new(|_| {}, notify::Config::default()).unwrap();
            watcher.watch(&a, RecursiveMode::NonRecursive).unwrap();
            loop {
                watcher.watch(&b, RecursiveMode::NonRecursive).unwrap();
                watcher.unwatch(&b).unwrap();
                calls.fetch_add(2, Ordering::Relaxed);
            }
        });
    }
    let started = Instant::now();
    let mut seen: Vec<_> = calls.iter().map(|_| (0, Instant::now())).collect();
    while started.elapsed() < Duration::from_secs(55) {
        std::thread::sleep(Duration::from_millis(200));
        for (calls, seen) in calls.iter().zip(&mut seen) {
            let now = calls.load(Ordering::Relaxed);
            if now != seen.0 {
                *seen = (now, Instant::now());
            } else if seen.1.elapsed() > Duration::from_secs(12) {
                println!("HUNG after {now} calls of one watcher, {:?} after the start", started.elapsed());
                std::process::exit(1);
            }
        }
    }
    println!("no hang in {} calls", seen.iter().map(|it| it.0).sum::<u64>());
}
