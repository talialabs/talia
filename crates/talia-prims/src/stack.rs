//! The stack of the threads that run talia's code.

use std::io;

use tokio::runtime::{Builder, Runtime};

/// What such a thread gets, where a thread has 2 MiB by itself. An async call
/// keeps its frames on the stack of the thread that polls it, so a long chain of
/// calls can outgrow 2 MiB, and that ends the whole process. Only the part a
/// thread has reached takes memory.
pub const THREAD_STACK: usize = 8 << 20;

/// The runtime `builder` makes, with all of tokio enabled and [`THREAD_STACK`]
/// on each thread it starts: the workers and those of `spawn_blocking`.
pub fn runtime(mut builder: Builder) -> io::Result<Runtime> {
    builder.enable_all().thread_stack_size(THREAD_STACK).build()
}
