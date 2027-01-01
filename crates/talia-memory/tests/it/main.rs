//! One test in a program of its own: the settings are the whole process's.
#![cfg(all(target_os = "linux", target_env = "gnu"))]

use std::sync::{Arc, Barrier};

/// The pools glibc has made besides the first. Each lies in 64 MB of addresses
/// of its own, from a multiple of 64 MB on, whose beginning is in use and whose
/// rest is kept closed. By its beginning alone a thread's stack can look so.
fn pools() -> usize {
    const SIZE: u64 = 64 << 20;
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    let maps: Vec<(u64, u64, &str)> = maps
        .lines()
        .filter_map(|line| {
            let (range, rest) = line.split_once(' ')?;
            let (start, end) = range.split_once('-')?;
            let at = |text| u64::from_str_radix(text, 16).unwrap();
            Some((at(start), at(end), rest))
        })
        .collect();
    maps.windows(2)
        .filter(|maps| {
            let [(start, used, open), (next, end, closed)] = maps else {
                return false;
            };
            start % SIZE == 0
                && open.starts_with("rw-p ")
                && !open.contains('/')
                && next == used
                && closed.starts_with("---p ")
                && *end >= start + SIZE
        })
        .count()
}

/// Sixteen threads allocate and stay, as tokio's do. Without the settings they
/// have a pool each.
#[test]
fn many_threads_share_two_pools() {
    assert!(talia_memory::give_back_freed());
    let (all_here, counted) = (Arc::new(Barrier::new(17)), Arc::new(Barrier::new(17)));
    let threads: Vec<_> = (0..16)
        .map(|_| {
            let (all_here, counted) = (all_here.clone(), counted.clone());
            std::thread::spawn(move || {
                let mine = vec![1_u8; 1_000];
                all_here.wait();
                counted.wait();
                mine.len()
            })
        })
        .collect();
    all_here.wait();
    let pools = pools();
    counted.wait();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 1_000);
    }
    assert!(pools <= 1, "{pools} pools besides the first");
}
