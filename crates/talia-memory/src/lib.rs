//! glibc gives each thread that allocates a pool of its own, up to eight for
//! each core, and a pool keeps what was freed in it. The list of 3,000 threads
//! is built on whichever thread is free, so after a few of them the server held
//! 308 MB with 30 MB in use. With two pools it holds 120 MB
//! (`docs/design/as-built/large-home.md`).

/// Two pools instead of eight for each core, and large blocks go back to the
/// system as soon as they are freed. Call it before any thread starts: a pool
/// that exists stays. Says whether the C library took it, which only glibc can.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn give_back_freed() -> bool {
    /// Blocks from this size on are the system's own. Set, because otherwise
    /// glibc raises it to the largest block that was ever freed, up to 32 MB.
    const OWN_BLOCK: libc::c_int = 256 * 1024;
    /// How much may stay free at the end of a pool.
    const KEPT: libc::c_int = 2 * 1024 * 1024;
    [
        (libc::M_ARENA_MAX, 2),
        (libc::M_MMAP_THRESHOLD, OWN_BLOCK),
        (libc::M_TRIM_THRESHOLD, KEPT),
    ]
    .into_iter()
    .all(|(what, value)| {
        // SAFETY: `mallopt` takes two integers and touches only the allocator's
        // own settings, under its lock.
        #[allow(unsafe_code)]
        let taken = unsafe { libc::mallopt(what, value) };
        taken == 1
    })
}

/// Other systems have other allocators; there is nothing to set.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn give_back_freed() -> bool {
    false
}
