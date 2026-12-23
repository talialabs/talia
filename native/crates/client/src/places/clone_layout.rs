//! The `<host>/<owner>/<repo>` folders a clone goes into with "Clone into host folders", like ghq
//! (`cloneUrlRepositoryPath` of the web app's `cloneUrl.ts`).

use std::sync::LazyLock;

use regex::Regex;

use crate::outside::percent_decoded;

fn fixed(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a fixed pattern")
}

static SSH: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"^ssh://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(?::\d+)?/(.+)$"));
static HTTPS: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"^https?://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(?::\d+)?/(.+)$"));
static SCP: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"^(?:[^@/\s]+@)?(\[[^\]@/\s]+\]|[^:/\s\[\]]+):(.+)$"));
static DRIVE: LazyLock<Regex> = LazyLock::new(|| fixed(r"^[a-zA-Z]:([/\\]|$)"));

// What stands for a query in the path of `user@host:path`.
static QUERY_AFTER_SLASH: LazyLock<Regex> = LazyLock::new(|| fixed(r"/\?[^/?=]+=.*$"));
static QUERY_AFTER_GIT: LazyLock<Regex> = LazyLock::new(|| fixed(r"(?i)^(.*?\.git/*)\?[^/?=]+="));
static PAGE_QUERY: LazyLock<Regex> = LazyLock::new(|| fixed(r"^(.*?[^/?])\?(?:ref|branch|view)="));
static LAST_QUERY: LazyLock<Regex> = LazyLock::new(|| fixed(r"\?[^/]*/*$"));

static UNSAFE: LazyLock<Regex> = LazyLock::new(|| fixed(r#"^\.{1,2}$|[\\:*?"<>|\p{Cc}]|[ .]$"#));
static DEVICE: LazyLock<Regex> = LazyLock::new(|| {
    fixed(r"(?i)^(?:con|prn|aux|nul|conin\$|conout\$|com[0-9¹²³]|lpt[0-9¹²³])(?: *\.| *$)")
});

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Ssh,
    Https,
    /// `user@host:owner/repository`, whose path git sends as it is written.
    Scp,
}

fn parsed(url: &str) -> Option<(Form, &str, &str)> {
    if DRIVE.is_match(url) {
        return None;
    }
    let forms = [
        (Form::Ssh, &*SSH),
        (Form::Https, &*HTTPS),
        (Form::Scp, &*SCP),
    ];
    forms.into_iter().find_map(|(form, pattern)| {
        let found = pattern.captures(url)?;
        let (host, path) = (found.get(1)?.as_str(), found.get(2)?.as_str());
        // `scheme://` is no `host:path`.
        (form != Form::Scp || !path.starts_with("//")).then_some((form, host, path))
    })
}

fn without_scp_query(path: &str) -> String {
    let separated = QUERY_AFTER_SLASH.replace(path, "/");
    if separated != path {
        return separated.into_owned();
    }
    let kept = QUERY_AFTER_GIT
        .captures(path)
        .or_else(|| PAGE_QUERY.captures(path))
        .and_then(|found| found.get(1));
    match kept {
        Some(kept) => kept.as_str().to_owned(),
        None => LAST_QUERY.replace(path, "").into_owned(),
    }
}

/// A `%` that starts no escape, written as git would send it.
fn escaped_percents(path: &str) -> String {
    let mut parts = path.split('%');
    let mut escaped = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let digits = part.as_bytes().get(..2);
        let is_escape = digits.is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit));
        escaped.push_str(if is_escape { "%" } else { "%25" });
        escaped.push_str(part);
    }
    escaped
}

/// `<host>/<owner>/<repo>` of an address; none for a local path, and for anything with a folder that
/// could leave the folder it goes under.
#[must_use]
pub fn repository_path(url: &str) -> Option<String> {
    let (form, host, path) = parsed(url.trim())?;
    let path = match form {
        Form::Scp => without_scp_query(path),
        Form::Ssh => escaped_percents(path.split('?').next().unwrap_or_default()),
        Form::Https => path.split(['?', '#']).next().unwrap_or_default().to_owned(),
    };
    let path = if form == Form::Scp {
        path
    } else {
        percent_decoded(&path)?
    };
    let mut folders: Vec<&str> = std::iter::once(host)
        .chain(path.split('/').filter(|part| !part.is_empty()))
        .collect();
    if let Some(last) = folders.last_mut() {
        *last = last.strip_suffix(".git").unwrap_or(last);
    }
    let unsafe_one =
        |folder: &&str| folder.is_empty() || UNSAFE.is_match(folder) || DEVICE.is_match(folder);
    (folders.len() >= 2 && !folders.iter().any(unsafe_one)).then(|| folders.join("/"))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::places::projects::{clone_name, destination};

    fn upstream() -> Value {
        let text = include_str!("../../tests/upstream/expected/snooze_options.json");
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_clone_goes_into_the_folders_the_web_app_names() {
        for case in upstream()["clones"].as_array().unwrap() {
            let url = case["url"].as_str().unwrap();
            assert_eq!(
                repository_path(url).as_deref(),
                case["path"].as_str(),
                "{url}"
            );
            // The name of the clone's own folder, where there are no host folders.
            if case["path"].is_null() {
                assert_eq!(case["host"], case["plain"], "{url}");
            }
        }
        for case in upstream()["destinations"].as_array().unwrap() {
            let base = case["base"].as_str().unwrap();
            let url = "git@github.com:owner/repo.git";
            assert_eq!(
                destination(Some(base), url, url, true),
                case["path"],
                "{base}"
            );
        }
        // Off, and for what has no host: the repository's name alone.
        let url = "git@github.com:owner/repo.git";
        assert_eq!(destination(None, url, url, false), "~/repo");
        assert_eq!(
            destination(None, "/srv/git/lamp.git", "o/lamp", true),
            "~/lamp"
        );
        assert_eq!(clone_name("o/lamp"), "lamp");
    }
}
