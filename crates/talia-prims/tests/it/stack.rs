//! A chain that a thread's usual 2 MiB do not hold ends nothing on the threads
//! of [`talia_prims::stack::runtime`].

use std::hint::black_box;

use talia_prims::stack;
use tokio::runtime::Builder;

/// Uses more than `frames` KiB of stack.
#[inline(never)]
fn deep(frames: u32) -> u32 {
    let frame = [1u8; 1024];
    black_box(&frame);
    let below = match frames {
        0 => 0,
        _ => deep(black_box(frames - 1)),
    };
    below + u32::from(black_box(&frame)[1023])
}

#[test]
fn a_worker_and_a_blocking_thread_hold_a_chain_of_4_mib() {
    let runtime = stack::runtime(Builder::new_multi_thread()).unwrap();
    runtime.block_on(async {
        let on_a_worker = tokio::spawn(async { deep(4096) }).await.unwrap();
        let blocking = tokio::task::spawn_blocking(|| deep(4096)).await.unwrap();
        assert_eq!((on_a_worker, blocking), (4097, 4097));
    });
}
