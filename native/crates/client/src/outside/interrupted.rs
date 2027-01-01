//! For the tests: a reader that is disturbed as the app's are while its processes end.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::os::unix::thread::JoinHandleExt as _;

use nix::sys::pthread::pthread_kill;
use nix::sys::signal::Signal;
use tokio::signal::unix::{SignalKind, signal};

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
    let reader = std::thread::spawn(move || read(&mut theirs));
    // The system hands such a signal to any thread, here always to the one that reads. It waits
    // for more by the time most of them come.
    for _ in 0..2_000 {
        if reader.is_finished() {
            break;
        }
        // To one that has just ended it cannot be sent.
        let _ = pthread_kill(reader.as_pthread_t(), Signal::SIGCHLD);
        std::thread::yield_now();
    }
    // One that gave up has hung up too.
    let _ = ours.write_all(rest);
    reader.join().expect("an end")
}
