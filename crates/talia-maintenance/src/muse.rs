//! Muse's releases, their order and its launcher
//! (`provider-muse/src/server/maintenance.ts`).

use std::cmp::Ordering;
use std::ffi::OsStr;

use talia_claude_cli::options::Env;

use crate::semver;

const CHANNELS: [&str; 2] = ["muse-stable", "muse-canary"];
const MANIFESTS: &str = "https://api.meta.ai/muse-code/channels/";
/// A file larger than this is Muse itself, not the launcher.
const LAUNCHER_BYTES: u64 = 128 * 1024;

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `1.4.4-R2` and `1.4.4-R2.1`: what stands before `-R`, and the revision's two
/// numbers.
fn revision(version: &str) -> Option<(&str, &str, &str)> {
    let (release, revision) = version.rsplit_once("-R")?;
    let (major, minor) = match revision.split_once('.') {
        Some((major, minor)) => (major, minor),
        None => (revision, "0"),
    };
    (digits(major) && digits(minor)).then_some((release, major, minor))
}

/// A release as a channel names it: `x.y.z-R1` or `x.y.z-R1.2`.
pub(crate) fn is_release(text: &str) -> bool {
    revision(text).is_some_and(|(release, ..)| {
        release.split('.').count() == 3 && release.split('.').all(digits)
    })
}

/// `compareMuseVersions`: the revision counts when both have one.
pub(crate) fn compare(current: &str, latest: &str) -> Ordering {
    let comparable = |version: &str| match revision(version) {
        Some((release, major, minor)) => format!("{release}-release.{major}.{minor}"),
        None => version.to_owned(),
    };
    let stripped = |version: &str| {
        revision(version)
            .map_or(version, |(release, ..)| release)
            .to_owned()
    };
    if revision(current).is_some() == revision(latest).is_some() {
        semver::compare(&comparable(current), &comparable(latest))
    } else {
        semver::compare(&stripped(current), &stripped(latest))
    }
}

fn set<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    let value = env.get(OsStr::new(name))?.to_str()?;
    (!value.is_empty()).then_some(value)
}

/// Where the newest release of the instance's channel is named; nothing for a
/// channel that is not Muse's own.
pub(crate) fn manifest(env: &Env) -> Option<String> {
    let channel = set(env, "MUSE_CHANNEL").unwrap_or(CHANNELS[0]);
    let known = CHANNELS.contains(&channel);
    known.then(|| format!("{MANIFESTS}{channel}"))
}

/// Whether the program is Muse's launcher, the one thing that updates itself.
pub(crate) fn is_launcher(real: &str) -> bool {
    let small =
        std::fs::metadata(real).is_ok_and(|about| about.is_file() && about.len() <= LAUNCHER_BYTES);
    small
        && std::fs::read(real).is_ok_and(|source| {
            let source = String::from_utf8_lossy(&source);
            source.contains("muse-code/launcher-") && source.contains("MUSE_SYNC_UPDATE")
        })
}

/// What has the launcher bring its own installation up to date: it has no
/// `update` command, only these variables.
pub(crate) fn update_variables(env: &Env) -> Vec<(&'static str, String)> {
    let channel = set(env, "MUSE_CHANNEL").map(|channel| ("MUSE_CHANNEL", channel.to_owned()));
    let mut variables: Vec<_> = channel.into_iter().collect();
    variables.extend([
        ("MUSE_NO_AUTO_UPDATE", "0".to_owned()),
        ("MUSE_SYNC_UPDATE", "1".to_owned()),
        ("MUSE_UPDATE_INTERVAL_SECONDS", "0".to_owned()),
    ]);
    variables
}

/// A word of the command the settings show to be copied.
pub(crate) fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_./:@=-".contains(&byte));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_in_upstreams_order() {
        let recorded = include_str!("../tests/upstream/expected-muse-order.json");
        let pairs: Vec<(String, String, i8)> = serde_json::from_str(recorded).unwrap();
        for (current, latest, sign) in pairs {
            assert_eq!(
                compare(&current, &latest),
                sign.cmp(&0),
                "{current} {latest}"
            );
        }
    }

    #[test]
    fn only_a_small_script_that_names_itself_is_the_launcher() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("muse");
        let real = file.to_str().unwrap();
        let script = "# muse-code/launcher-2\nMUSE_SYNC_UPDATE\n";
        std::fs::write(&file, script).unwrap();
        assert!(is_launcher(real));
        std::fs::write(&file, "# muse-code/launcher-2\n").unwrap();
        assert!(!is_launcher(real));
        std::fs::write(&file, script.repeat(4_000)).unwrap();
        assert!(!is_launcher(real));
    }
}
