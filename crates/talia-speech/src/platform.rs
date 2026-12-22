//! Which machines upstream's speech engines run on (`platform.ts`), in Node's
//! names for them.

/// `process.platform`.
pub(crate) const fn os() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "other"
    }
}

/// `process.arch`.
pub(crate) const fn arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "other"
    }
}

/// Whether the C library is glibc, which the engines need on Linux.
const fn libc_fits() -> bool {
    !cfg!(target_os = "linux") || cfg!(target_env = "gnu")
}

/// `isSpeechPlatformSupported`: dictation's engine.
pub(crate) fn dictation_supported() -> bool {
    libc_fits()
        && matches!(
            (os(), arch()),
            ("darwin", "arm64" | "x64") | ("win32", "x64") | ("linux", "x64" | "arm64")
        )
}

/// Why dictation on this machine is not available, if it is not.
pub(crate) fn unsupported_reason() -> Option<String> {
    (!dictation_supported()).then(|| {
        format!(
            "voice transcription is not available on {}-{}",
            os(),
            arch()
        )
    })
}

/// The size of the engine for reading aloud (`audioCppRuntime`), for the
/// machines it is built for.
pub(crate) fn synthesis_runtime_size() -> Option<u64> {
    if !libc_fits() {
        return None;
    }
    match (os(), arch()) {
        ("darwin", "arm64") => Some(16_899_419),
        ("darwin", "x64") => Some(18_015_764),
        ("linux", "x64") => Some(49_079_881),
        ("linux", "arm64") => Some(42_474_999),
        ("win32", "arm64") => Some(36_353_028),
        ("win32", "x64") => Some(36_031_915),
        _ => None,
    }
}
