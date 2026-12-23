//! What `thread.copyReference` copies, after the web app's `resolveActiveReferenceCopyTarget`: the
//! thing the side panel shows if it has an address of its own, else the thread's pull request, else
//! the link that opens the thread. And the links that carry a prompt.

use url::Url;

use crate::quotes::space;
use crate::thread_pulls::identity::Identity;

/// What the panel's shown tab is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown<'a> {
    /// No tab, or one with nothing of its own to copy.
    #[default]
    Nothing,
    /// The tree of the folder.
    Files { root: &'a str },
    /// A file, by its path in the folder.
    File { path: &'a str, root: &'a str },
    /// A pull request, by its address; empty while that is not known.
    Pull(&'a str),
    /// An issue, likewise.
    Issue(&'a str),
    /// A page of the preview browser.
    Browser(&'a str),
    /// The one commit the diff shows.
    Commit(&'a str),
    /// A side chat, by the link that opens it.
    Side(&'a str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// As the palette lists it.
    pub title: &'static str,
    pub value: String,
    /// What is said once it is on the clipboard.
    pub done: &'static str,
    /// The words the palette finds it by.
    pub terms: &'static [&'static str],
}

fn target(title: &'static str, value: impl Into<String>, done: &'static str) -> Target {
    let terms: &[&str] = match title {
        "Copy file path" => &["copy", "file", "path", "link", "reference"],
        "Copy folder path" => &["copy", "folder", "directory", "path", "files", "reference"],
        "Copy issue link" => &["copy", "issue", "link", "url", "reference"],
        "Copy browser URL" => &["copy", "browser", "preview", "url", "link", "reference"],
        "Copy commit SHA" => &["copy", "commit", "sha", "hash", "diff", "reference"],
        "Copy thread" => &["copy", "thread", "thread id", "link", "reference"],
        _ => &[
            "copy",
            "pull request",
            "pr",
            "mr",
            "link",
            "url",
            "reference",
        ],
    };
    Target {
        terms,
        title,
        value: value.into(),
        done,
    }
}

/// `isWindowsAbsolutePath`.
fn windows(path: &str) -> bool {
    let mut bytes = path.bytes();
    let drive = bytes.next().is_some_and(|one| one.is_ascii_alphabetic())
        && bytes.next() == Some(b':')
        && matches!(bytes.next(), Some(b'/' | b'\\'));
    drive || path.starts_with("\\\\")
}

fn pull(url: &str) -> Target {
    if url.contains("/-/merge_requests/") {
        target("Copy MR link", url, "MR link copied")
    } else {
        target("Copy PR link", url, "PR link copied")
    }
}

/// The thread's own link, where the server has one.
#[must_use]
pub fn thread(link: &str) -> Target {
    target("Copy thread", link, "Thread copied")
}

/// `request` is the thread's pull request, `link` the link that opens the thread.
#[must_use]
pub fn reference(shown: Shown, request: Option<&str>, link: Option<&str>) -> Option<Target> {
    match shown {
        Shown::File { path, root } if !path.trim().is_empty() => {
            let host = if root.is_empty() {
                path.to_owned()
            } else {
                format!("{root}/{path}")
            };
            let value = if windows(root) || windows(&host) {
                path.replace('/', "\\")
            } else {
                path.to_owned()
            };
            Some(target("Copy file path", value, "File path copied"))
        }
        Shown::Files { root } if !root.trim().is_empty() => Some(target(
            "Copy folder path",
            root.trim(),
            "Folder path copied",
        )),
        // While the pane still loads, nothing else is copied in its place.
        Shown::Pull(url) => Some(url.trim()).filter(|url| !url.is_empty()).map(pull),
        Shown::Issue(url) => Some(url.trim())
            .filter(|url| !url.is_empty())
            .map(|url| target("Copy issue link", url, "Issue link copied")),
        Shown::Browser(url) if !url.trim().is_empty() => {
            Some(target("Copy browser URL", url.trim(), "Browser URL copied"))
        }
        Shown::Commit(sha) if !sha.trim().is_empty() => {
            Some(target("Copy commit SHA", sha, "Commit SHA copied"))
        }
        Shown::Side(link) => Some(thread(link)),
        _ => match request.filter(|url| !url.is_empty()) {
            Some(url) => Some(pull(url)),
            None => link.map(thread),
        },
    }
}

/// The longest prompt a link may carry, in UTF-16 units (`PROMPT_LINK_MAX_PROMPT_LENGTH`).
const PROMPT_MAX: usize = 8_000;

/// What a prompt link says beside the prompt.
#[derive(Clone, Copy, Debug, Default)]
pub struct PromptContext<'a> {
    pub repository: Option<&'a Identity>,
    /// The kind of agent, as the server calls it.
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
}

/// A link that opens a new thread with `words` in its message field (`promptLinkFor`); none where
/// there is nothing a link can carry. `origin` is where the web app is served.
#[must_use]
pub fn prompt_link(origin: &str, words: &str, context: PromptContext) -> Option<String> {
    let prompt = trim_message(words);
    if prompt.encode_utf16().count() > PROMPT_MAX || !carries(&prompt) {
        return None;
    }
    let mut url = Url::parse(origin).ok()?.join("/new").ok()?;
    let mut query = url.query_pairs_mut();
    query.append_pair("prompt", &prompt);
    if let Some(repository) = context.repository.and_then(repository) {
        query.append_pair("repo", &repository);
    }
    if let Some(provider) = context.provider.filter(|one| !one.is_empty()) {
        query.append_pair("provider", provider);
        if let Some(model) = context.model.filter(|one| !one.is_empty()) {
            query.append_pair("model", model);
        }
    }
    drop(query);
    Some(url.into())
}

/// How a link names a project's repository: `owner/name` on GitHub, else its address. None where
/// no host is known to serve it.
#[must_use]
pub fn repository(identity: &Identity) -> Option<String> {
    let known = identity.provider.as_deref();
    if known.is_none_or(|kind| kind == "unknown") {
        return None;
    }
    let key = identity
        .origin
        .as_ref()
        .map_or("", |one| &one.canonical_key);
    let key = if key.is_empty() {
        &identity.canonical_key
    } else {
        key
    };
    let (host, path) = key
        .to_lowercase()
        .split_once('/')
        .map(|(a, b)| (a.to_owned(), b.to_owned()))?;
    let plain = path.split('/').count() >= 2 && { path.split('/') }
        .all(|one| !one.chars().all(|letter| letter == '.'));
    if !plain {
        return None;
    }
    Some(match host.as_str() {
        "github.com" | "www.github.com" => path,
        _ => format!("https://{host}/{path}"),
    })
}

/// `trimMessageText`: the indentation of a first line stays, where there are more lines and it is
/// no command.
fn trim_message(words: &str) -> String {
    let mut from = 0;
    for (at, letter) in words.char_indices() {
        if !space(letter) {
            break;
        }
        if letter == '\n' {
            from = at + 1;
        }
    }
    let trimmed = words[from..].trim_end_matches(space);
    let body = trimmed.trim_start_matches(space);
    let command = body.strip_prefix('/').is_some_and(|rest| {
        let name = rest.split(|letter| space(letter) || letter == '/').next();
        let name = name.unwrap_or_default();
        !name.is_empty() && !rest[name.len()..].starts_with('/')
    });
    let kept = trimmed.contains('\n') && !command;
    if kept { trimmed } else { body }.to_owned()
}

/// Something is left of the prompt once what cannot be seen is gone (`sanitizeLinkedPrompt`).
fn carries(prompt: &str) -> bool {
    prompt
        .chars()
        .any(|letter| !space(letter) && !hidden(letter))
}

/// The characters a reader of a link would not see, the joiner of two signs among them.
fn hidden(letter: char) -> bool {
    matches!(
        letter,
        '\u{0}'..='\u{8}'
            | '\u{b}'
            | '\u{c}'
            | '\u{e}'..='\u{1f}'
            | '\u{7f}'..='\u{9f}'
            | '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'
            | '\u{1160}'
            | '\u{17b4}'
            | '\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0d}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// What the web app's own code copies (`tests/upstream/copy-reference.mjs`).
    const EXPECTED: &str = include_str!("../tests/upstream/expected/copy-reference.json");

    #[test]
    fn what_is_copied_is_what_the_web_app_copies() {
        let cases: Value = serde_json::from_str(EXPECTED).expect("the recording");
        for case in cases.as_array().expect("cases") {
            let surface = &case["surface"];
            let text = |name: &str| surface[name].as_str().unwrap_or_default();
            let (root, url) = (text("root"), text("url"));
            let shown = match text("kind") {
                "files" => Shown::Files { root },
                "file" => Shown::File {
                    path: text("path"),
                    root,
                },
                "pull" => Shown::Pull(url),
                "issue" => Shown::Issue(url),
                "browser" => Shown::Browser(url),
                "commit" => Shown::Commit(text("sha")),
                "side" => Shown::Side("link:side"),
                _ => Shown::Nothing,
            };
            let first = reference(shown, case["pull"].as_str(), Some("link:open"));
            let own = Some(thread("link:open"))
                .filter(|own| first.as_ref().is_none_or(|one| one.value != own.value));
            let row = |one: Option<Target>| {
                one.map_or(Value::Null, |one| {
                    serde_json::json!([one.title, one.value, one.terms])
                })
            };
            assert_eq!(
                serde_json::json!([row(first), row(own)]),
                case["rows"],
                "{case}"
            );
        }
    }

    /// What the web app's own code builds (`tests/upstream/prompt-links.mjs`).
    const LINKS: &str = include_str!("../tests/upstream/expected/prompt-links.json");

    #[test]
    fn a_prompt_link_is_what_the_web_app_builds() {
        let cases: Value = serde_json::from_str(LINKS).expect("the recording");
        for case in cases.as_array().expect("cases") {
            let context = &case["context"];
            let text = |name: &str| context[name].as_str();
            let identity = context["repository"]["host"].as_str().map(|host| Identity {
                canonical_key: format!(
                    "{host}/{}",
                    context["repository"]["path"].as_str().unwrap_or_default()
                ),
                provider: Some("github".to_owned()),
                ..Identity::default()
            });
            let context = PromptContext {
                repository: identity.as_ref(),
                provider: text("provider"),
                model: text("model"),
            };
            let prompt = case["prompt"].as_str().expect("a prompt");
            let link = prompt_link("https://box.example:8443", prompt, context);
            assert_eq!(link.as_deref(), case["link"].as_str(), "{prompt:?}");
        }
    }

    #[test]
    fn a_repository_of_no_known_host_is_not_named() {
        let mut identity = Identity {
            canonical_key: "box.example/keeper/lamp".to_owned(),
            ..Identity::default()
        };
        assert_eq!(repository(&identity), None);
        identity.provider = Some("unknown".to_owned());
        assert_eq!(repository(&identity), None);
    }
}
