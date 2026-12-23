//! Which machines upstream's speech engines run on (`platform.ts`), in Node's
//! names for them.

use crate::engine::install;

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

/// The engine for reading aloud (`audioCppRuntime`), on the machines it is
/// built for.
pub(crate) fn reading_library() -> Option<install::Library> {
    install::library(os(), arch()).filter(|_| libc_fits())
}

/// `atLeast`: whether the version `version` is `minimum` or later.
pub(crate) fn at_least(version: &str, minimum: &str) -> bool {
    let parts = |text: &str| {
        let mut parts = text.split('.').map(|part| part.parse::<u32>().ok());
        let mut next = || parts.next().unwrap_or(Some(0));
        (next(), next())
    };
    let ((Some(major), minor), (Some(wanted), wanted_minor)) = (parts(version), parts(minimum))
    else {
        return false;
    };
    major > wanted || (major == wanted && minor.unwrap_or(0) >= wanted_minor.unwrap_or(0))
}

/// Why the reading library does not load on a Node.js of this glibc.
pub(crate) fn glibc_too_old(glibc: Option<&str>, minimum: Option<&str>) -> Option<String> {
    let minimum = minimum.filter(|_| os() == "linux")?;
    let fits = glibc.is_some_and(|glibc| at_least(glibc, minimum));
    (!fits).then(|| {
        format!(
            "Local speech models need glibc {minimum} or newer. This environment has glibc {}.",
            glibc.unwrap_or("unknown")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_glibc_is_said_as_upstream_says_it() {
        assert!(at_least("2.28", "2.28") && at_least("2.39", "2.28") && at_least("3.0", "2.28"));
        assert!(!at_least("2.27", "2.28") && !at_least("1.99", "2.28") && !at_least("x", "2.28"));
        if os() == "linux" {
            assert_eq!(glibc_too_old(Some("2.35"), Some("2.28")), None);
            let old = glibc_too_old(None, Some("2.28"));
            assert!(old.is_some_and(|said| said.ends_with("has glibc unknown.")));
        }
        assert_eq!(glibc_too_old(None, None), None);
    }
}
