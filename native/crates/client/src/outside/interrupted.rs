//! For the tests: a reader that is disturbed as the app's are while its processes end.

use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::os::unix::thread::JoinHandleExt as _;
use std::sync::mpsc;
use std::time::Duration;

use nix::sys::pthread::pthread_kill;
use nix::sys::signal::Signal;
use tokio::signal::unix::{SignalKind, signal};

/// How long the line may take in these tests: on a busy machine the signals alone take seconds.
pub(super) const PATIENCE: Duration = Duration::from_secs(60);

/// What `read` makes of `first` and then, after many a process has ended, of `rest`.
pub(super) fn interrupted<T: Send + 'static>(
    first: &[u8],
    rest: &[u8],
    read: impl FnOnce(&mut UnixStream) -> T + Send + 'static,
) -> T {
    // With nobody listening for it the signal is dropped before it reaches a thread.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let _entered = runtime.enter();
    let _listens = signal(SignalKind::child()).expect("heard");

    let (mut ours, mut theirs) = UnixStream::pair().expect("a pair");
    ours.write_all(first).expect("written");
    let (quiet, mut silent) = UnixStream::pair().expect("a pair");
    let (reads, read_on) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        // Else the test would prove nothing. A Mac begins such a read again by itself.
        if cfg!(target_os = "linux") {
            silent.set_read_timeout(Some(PATIENCE)).expect("set");
            let ended = silent.read(&mut [0]).expect_err("nothing was sent");
            assert_eq!(ended.kind(), ErrorKind::Interrupted);
        }
        reads.send(()).expect("heard");
        read(&mut theirs)
    });
    // The system hands such a signal to any thread, here always to the one that reads.
    let process_ends = || {
        // To one that has just ended it cannot be sent.
        let _ = pthread_kill(reader.as_pthread_t(), Signal::SIGCHLD);
        std::thread::yield_now();
    };
    while read_on.try_recv().is_err() && !reader.is_finished() {
        process_ends();
    }
    // It waits for more by the time most of them come.
    for _ in 0..500 {
        process_ends();
    }
    drop(quiet);
    // One that gave up has hung up too.
    let _ = ours.write_all(rest);
    reader.join().expect("an end")
}
