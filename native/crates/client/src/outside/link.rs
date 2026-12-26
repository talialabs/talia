//! What a link asks for, read as the web app and its desktop shell read one (`promptLinks.ts`,
//! `readPairingAppLink`). A link is a string a web page or another program may have written, so
//! nothing here reads a file, and no form of it names one. What is read is only described: the app
//! decides what it does by itself and what it asks the person first.

use std::iter::once;

use serde_json::Value;
use url::Url;

use super::{HOSTED, LONGEST, ThreadLink, hosted, thread_link};
use crate::pairing::Pairing;
use crate::thread_pulls::url as pull_url;
use crate::wire::Project;

/// No link is longer: a prompt of [`LONGEST_PROMPT`], every character of it percent-encoded.
pub const LONGEST_LINK: usize = 80 * 1024;
/// `PROMPT_LINK_MAX_PROMPT_LENGTH`, counted as JavaScript counts a string's length.
const LONGEST_PROMPT: usize = 8_000;
/// The app's own scheme.
const SCHEME: &str = "talia";

const UNKNOWN: &str = "This is not a link the app opens.";
const UNREADABLE_REPOSITORY: &str = "This link names a repository that cannot be read.";
const UNREADABLE_PULL: &str = "This link names a pull request that cannot be read.";

#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    /// A server to pair with: the link to fill the pairing screen with, and the address it leads
    /// to.
    Pairing { text: String, origin: String },
    /// A new thread with a prompt.
    New(NewThread),
    /// A thread for a pull request (`pr=`).
    Pull(PullLink),
    /// A thread, perhaps with a prompt for it.
    Thread {
        thread: ThreadLink,
        prompt: Option<Prompt>,
    },
    /// A web page.
    Web(String),
}

/// A prompt as it may be shown in the message field: without what nobody can see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    /// How many characters were taken out.
    pub hidden: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct NewThread {
    pub prompt: Prompt,
    pub repository: Option<Repository>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PullLink {
    pub repository: Repository,
    pub number: u64,
    /// The request's page, as its forge writes it.
    pub url: String,
    pub prompt: Option<Prompt>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// Lower case, as repository keys spell it.
    pub host: String,
    /// Below the host, as written: `owner/name`.
    pub path: String,
    /// The address it is cloned from, over https.
    pub address: String,
}

impl Repository {
    /// How it is named to the person: without the host for GitHub.
    #[must_use]
    pub fn name(&self) -> String {
        if self.host == "github.com" {
            self.path.clone()
        } else {
            format!("{}/{}", self.host, self.path)
        }
    }

    /// Whether the project is a checkout of it (`findPromptLinkProjects`).
    #[must_use]
    pub fn is_of(&self, project: &Project) -> bool {
        let Some(identity) = &project.repository_identity else {
            return false;
        };
        let key = identity.origin.as_ref().map(|one| &one.canonical_key);
        let key = key.unwrap_or(&identity.canonical_key);
        // One spelling for both, as for a pull request's key (`canonicalRepositoryKey`): a forge
        // knows one repository by more than one address.
        let spelled = |host: &str, path: &str| pull_url::key(host, path, 1, None);
        let (host, path) = key.split_once('/').unwrap_or(("", key));
        let theirs = spelled(host, path);
        // GitCafe syncs a repository both ways with GitHub under the same path.
        let mirrors: &[&str] = if self.host == "github.com" {
            &["git.cafe", "staging.git.cafe"]
        } else {
            &[]
        };
        let mut hosts = once(self.host.as_str()).chain(mirrors.iter().copied());
        hosts.any(|host| spelled(host, &self.path) == theirs)
    }
}

/// The host of a web link, as it is asked about.
#[must_use]
pub fn host_of(address: &str) -> String {
    let url = Url::parse(address).ok();
    let host = url.and_then(|url| url.host_str().map(str::to_owned));
    host.unwrap_or_default()
}

/// Reads a link. `origins`: the servers this app is paired with, whose addresses of threads are
/// links to them.
///
/// # Errors
/// Why nothing is opened, in words for the person.
pub fn link(text: &str, origins: &[String]) -> Result<Link, &'static str> {
    if text.len() > LONGEST_LINK || text.chars().any(char::is_control) {
        return Err(UNKNOWN);
    }
    let url = Url::parse(text).map_err(|_| UNKNOWN)?;
    match url.scheme() {
        SCHEME => own(&url),
        "t3-thread" => thread(text, origins),
        "http" | "https" => web(&url, text, origins),
        "file" => Err("A link cannot open a file."),
        _ => Err(UNKNOWN),
    }
}

/// `talia://pair`, `talia://new`, `talia://threads/<environment>/<thread>`.
fn own(url: &Url) -> Result<Link, &'static str> {
    let at_root = matches!(url.path(), "" | "/");
    match url.host_str() {
        Some("pair") if at_root => pairing(url),
        Some("new") if at_root => new_thread(url),
        Some("threads") => {
            let thread = two_parts(url.path()).ok_or(UNKNOWN)?;
            with_prompt(url, thread)
        }
        _ => Err(UNKNOWN),
    }
}

fn web(url: &Url, text: &str, origins: &[String]) -> Result<Link, &'static str> {
    let ours = HOSTED.contains(&url.origin().ascii_serialization().as_str());
    if ours {
        let path = url.path();
        if matches!(path, "/new" | "/new/") {
            return new_thread(url);
        }
        // The web app's own thread route is a link only with a prompt, so a reload never asks.
        let thread = match path.strip_prefix("/threads") {
            Some(rest) if rest.starts_with('/') => two_parts(rest),
            _ => url
                .query_pairs()
                .any(|(name, _)| name == "prompt")
                .then(|| two_parts(path))
                .flatten(),
        };
        if let Some(thread) = thread {
            return with_prompt(url, thread);
        }
    }
    if let Some(thread) = thread_link(text, origins) {
        return Ok(Link::Thread {
            thread,
            prompt: None,
        });
    }
    let address = url.as_str();
    if address.len() > LONGEST {
        return Err("This address is too long to open.");
    }
    Ok(Link::Web(address.to_owned()))
}

fn thread(text: &str, origins: &[String]) -> Result<Link, &'static str> {
    let thread = thread_link(text, origins).ok_or(UNKNOWN)?;
    Ok(Link::Thread {
        thread,
        prompt: None,
    })
}

/// `/<environment>/<thread>`.
fn two_parts(path: &str) -> Option<ThreadLink> {
    let path = path.strip_prefix('/')?;
    hosted(path.strip_suffix('/').unwrap_or(path))
}

fn parameter(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(found, _)| found == name)
        .map(|(_, value)| value.into_owned())
}

fn pairing(url: &Url) -> Result<Link, &'static str> {
    let unreadable = "This pairing link cannot be read.";
    let inner = parameter(url, "pairingUrl").ok_or(unreadable)?;
    let inner = inner.trim();
    if inner.len() > LONGEST || inner.chars().any(char::is_control) {
        return Err(unreadable);
    }
    let pairing = Pairing::parse(inner).map_err(|_| unreadable)?;
    Ok(Link::Pairing {
        text: inner.to_owned(),
        origin: pairing.origin,
    })
}

fn with_prompt(url: &Url, thread: ThreadLink) -> Result<Link, &'static str> {
    let prompt = prompt(url)?;
    Ok(Link::Thread { thread, prompt })
}

fn new_thread(url: &Url) -> Result<Link, &'static str> {
    let prompt = prompt(url)?;
    // A request needs no prompt, and says for itself which repository it is of.
    if let Some(pull) = parameter(url, "pr") {
        let (repository, number, url) = pull_request(pull.trim()).ok_or(UNREADABLE_PULL)?;
        return Ok(Link::Pull(PullLink {
            repository,
            number,
            url,
            prompt,
        }));
    }
    let prompt = prompt.ok_or("This link has no prompt.")?;
    let repository = parameter(url, "repo")
        .map(|repo| repository(repo.trim()).ok_or(UNREADABLE_REPOSITORY))
        .transpose()?;
    let named = |name| {
        let value = parameter(url, name)?;
        let value = sanitized(value.trim()).text;
        let value: String = value.chars().take(64).filter(|one| *one != '\n').collect();
        (!value.is_empty()).then_some(value)
    };
    Ok(Link::New(NewThread {
        prompt,
        repository,
        provider: named("provider").map(|one| one.to_lowercase()),
        model: named("model"),
    }))
}

/// `readPrompt`.
fn prompt(url: &Url) -> Result<Option<Prompt>, &'static str> {
    let Some(raw) = parameter(url, "prompt") else {
        return Ok(None);
    };
    if raw.encode_utf16().count() > LONGEST_PROMPT {
        return Err("This prompt is longer than 8,000 characters, so it was not opened.");
    }
    let prompt = sanitized(&raw);
    if prompt.text.is_empty() && prompt.hidden > 0 {
        return Err(
            "This prompt had only hidden characters, so it may be malicious. It was not \
                    opened.",
        );
    }
    Ok((!prompt.text.is_empty()).then_some(prompt))
}

/// Characters that show as nothing, with which a prompt can say what its reader does not see
/// (`HIDDEN_CHARACTERS`).
fn is_hidden(one: char) -> bool {
    matches!(one,
        '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{7F}'..='\u{9F}'
        | '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
        | '\u{180B}'..='\u{180F}' | '\u{200B}' | '\u{200C}' | '\u{200E}' | '\u{200F}'
        | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}'
        | '\u{FE00}'..='\u{FE0D}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}'
        | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}')
}

/// The joiner that makes one emoji of two stays between them.
fn is_emoji_part(one: Option<&char>) -> bool {
    matches!(
        one,
        Some('\u{1F000}'..='\u{1FAFF}' | '\u{2190}'..='\u{2BFF}' | '\u{FE0F}')
    )
}

/// `raw` without the characters that show as nothing, and how many those were.
fn seen(raw: &str) -> (String, usize) {
    let mut hidden = 0;
    let visible: Vec<char> = raw
        .chars()
        .filter(|one| {
            let out = is_hidden(*one);
            hidden += usize::from(out);
            !out
        })
        .collect();
    let mut text = String::with_capacity(raw.len());
    for (index, one) in visible.iter().enumerate() {
        let before = index.checked_sub(1).and_then(|before| visible.get(before));
        if *one == '\u{200D}' && !(is_emoji_part(before) && is_emoji_part(visible.get(index + 1))) {
            hidden += 1;
        } else {
            text.push(*one);
        }
    }
    (text, hidden)
}

/// `raw` as a reader sees it: without invisible letters, those that turn the reading around and
/// tags.
pub(crate) fn visible(raw: &str) -> String {
    seen(raw).0
}

/// `sanitizeLinkedPrompt`.
fn sanitized(raw: &str) -> Prompt {
    let lines = raw
        .replace("\r\n", "\n")
        .replace(['\r', '\u{2028}', '\u{2029}'], "\n");
    let (text, hidden) = seen(&lines);
    Prompt {
        text: trimmed(&text).to_owned(),
        hidden,
    }
}

/// `trimMessageText`: without blank lines before and space after; a first line's indentation stays
/// where there are more lines, unless it is a command.
fn trimmed(text: &str) -> &str {
    let start = text.len() - text.trim_start().len();
    let blank = text[..start].rfind('\n').map_or(0, |end| end + 1);
    let kept = text[blank..].trim_end();
    let body = kept.trim_start();
    let command = body.strip_prefix('/').is_some_and(|rest| {
        let word = rest
            .find(|one: char| one.is_whitespace() || one == '/')
            .unwrap_or(rest.len());
        word > 0 && !rest[word..].starts_with('/')
    });
    if kept.contains('\n') && !command {
        kept
    } else {
        body
    }
}

/// The repository a `repo` parameter names: `owner/name` of GitHub, or its address or that of
/// one of its requests (`readRepository`). Only of a host whose kind the app knows, since it may
/// be cloned from there.
fn repository(value: &str) -> Option<Repository> {
    let short = value.split_once('/').filter(|(owner, name)| {
        let plain = |part: &str| !part.contains(['/', ':']) && !part.contains(char::is_whitespace);
        plain(owner) && plain(name)
    });
    match short {
        Some((owner, name)) => repository_at(&github(owner, name)?),
        None => repository_at(value),
    }
}

/// The address of GitHub's `owner/name` (`shortFormRepositoryUrl`).
fn github(owner: &str, name: &str) -> Option<String> {
    let name = without_git(name);
    let owner_letter = |one: u8| one.is_ascii_alphanumeric() || b"_-".contains(&one);
    let name_letter = |one: u8| one.is_ascii_alphanumeric() || b"._-".contains(&one);
    let well_formed = (1..=39).contains(&owner.len())
        && owner.bytes().all(owner_letter)
        && !owner.starts_with(['_', '-'])
        && !owner.ends_with('_')
        && (1..=100).contains(&name.len())
        && name.bytes().all(name_letter)
        && !name.bytes().all(|one| one == b'.');
    well_formed.then(|| format!("https://github.com/{owner}/{name}"))
}

/// Whose the pages of a host are, where the app knows (`recognizeRemote`).
fn forge_of_host(host: &str) -> Option<&'static str> {
    let labelled = |label: &str| host.split('.').any(|one| one == label);
    Some(match host {
        "git.cafe" | "staging.git.cafe" => "gitcafe",
        "source.tanstack.com" => "tanstack-source",
        "origin.cursor.com" => "cursor-origin",
        "codeberg.org" => "forgejo",
        _ if labelled("forgejo") || labelled("gitea") => "forgejo",
        _ if host.ends_with(".ghe.com") || labelled("github") => "github",
        "altssh.gitlab.com" => "gitlab",
        _ if labelled("gitlab") => "gitlab",
        "dev.azure.com" => "azure-devops",
        _ if host.ends_with(".dev.azure.com") || host.ends_with(".visualstudio.com") => {
            "azure-devops"
        }
        _ if pull_url::is_bitbucket(host) => "bitbucket",
        _ => return None,
    })
}

fn repository_at(address: &str) -> Option<Repository> {
    let url = Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https") || signs_in(&url) {
        return None;
    }
    let written = url.path().trim_matches('/');
    let mut host = url.host_str()?;
    if host == "www.github.com" {
        host = "github.com";
    }
    let mut parts: Vec<&str> = written.split('/').collect();
    // A request's address stands for its repository, which is as deep as the forge reads it.
    let request = pull_url::parse(address);
    if let Some(request) = &request {
        if request.forge == "cursor-origin" && matches!(host, "cursor.com" | "www.cursor.com") {
            host = "origin.cursor.com";
            parts.remove(0);
        }
        parts.truncate(request.repository.split('/').count());
    }
    let forge = forge_of_host(host)?;
    let joined = parts.join("/");
    // Azure DevOps keeps the suffix in what names a repository.
    let path = if forge == "azure-devops" {
        joined.as_str()
    } else {
        without_git(&joined)
    };
    let parts: Vec<&str> = path.split('/').collect();
    let many = parts.len();
    let numbered = |name: &str| {
        let number = parts.last().and_then(|one| pull_url::positive(one));
        many > 3 && parts[many - 2] == name && number.is_some()
    };
    // Where the repository's path ends is the forge's to say.
    let at_root = match forge {
        "azure-devops" => many >= 3 && parts[many - 2] == "_git",
        "gitlab" => many >= 2 && !parts.contains(&"-"),
        "forgejo" => many >= 2 && !numbered("issues"),
        _ => many == 2,
    };
    if !at_root || parts.iter().any(|part| part.bytes().all(|one| one == b'.')) {
        return None;
    }
    let port = url
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    Some(Repository {
        host: host.to_owned(),
        path: path.to_owned(),
        address: format!("https://{host}{port}/{path}"),
    })
}

/// Whether the address carries what signs somebody in. Upstream drops that and goes on; such an
/// address has no business in a link, so nothing is made of it.
fn signs_in(url: &Url) -> bool {
    let secret = |name: &str| {
        let name = name.to_ascii_lowercase();
        let held = [
            "token",
            "secret",
            "password",
            "apikey",
            "api_key",
            "access_key",
        ];
        held.iter().any(|one| name.contains(one)) || name == "key" || name == "auth"
    };
    !url.username().is_empty()
        || url.password().is_some()
        || url.query_pairs().any(|(name, _)| secret(&name))
}

/// The request a `pr` parameter names (`readPullRequest`): `owner/name#12` or `owner/name/12` of
/// GitHub, or its address. With it, its page as the forge writes it.
fn pull_request(value: &str) -> Option<(Repository, u64, String)> {
    let plain = |part: &str| {
        !part.is_empty() && !part.contains(['/', '#']) && !part.contains(char::is_whitespace)
    };
    let short = value.split_once('/').and_then(|(owner, rest)| {
        let (name, number) = rest.rsplit_once(['/', '#'])?;
        let digits = !number.is_empty() && number.bytes().all(|one| one.is_ascii_digit());
        (plain(owner) && !owner.contains(':') && plain(name) && digits)
            .then_some((owner, name, number))
    });
    let address = match short {
        Some((owner, name, number)) => format!("{}/pull/{number}", github(owner, name)?),
        None => value.to_owned(),
    };
    let request = pull_url::parse(&address)?;
    let repository = repository_at(&address)?;
    let number = request.number;
    let route = match request.forge {
        "gitlab" => "-/merge_requests",
        "forgejo" | "gitcafe" => "pulls",
        "azure-devops" => "pullrequest",
        "bitbucket" => "pull-requests",
        _ => "pull",
    };
    let url = if request.forge == "cursor-origin" {
        let path = &repository.path;
        format!("https://cursor.com/codebase/{path}/pull/{number}")
    } else {
        format!("{}/{route}/{number}", repository.address)
    };
    Some((repository, number, url))
}

fn without_git(name: &str) -> &str {
    let cut = name.len().saturating_sub(4);
    match name.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(".git") => &name[..cut],
        _ => name,
    }
}

/// The provider and model for the `provider` and `model` of a link, out of `server.getConfig`'s
/// answer (`resolvePromptLinkModelSelection`).
#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    pub instance: String,
    pub model: String,
    /// The model the link named, or it named none.
    pub exact: bool,
}

/// None where there is no usable provider of that name.
#[must_use]
pub fn choice(config: &Value, provider: &str, model: Option<&str>) -> Option<Choice> {
    let driver = if provider == "claude" {
        "claudeagent"
    } else {
        provider
    };
    let providers = config["providers"].as_array()?;
    let usable = providers.iter().filter(|one| {
        one["driver"]
            .as_str()
            .is_some_and(|found| found.to_lowercase() == driver)
            && one["enabled"] == Value::Bool(true)
            && one["availability"] != "unavailable"
    });
    let with = |status: &'static str| usable.clone().filter(move |one| one["status"] == status);
    let candidates: Vec<&Value> = with("ready").chain(with("warning")).collect();
    let fallback = candidates.first()?;
    let chosen = |one: &Value, slug: &str, exact| {
        Some(Choice {
            instance: one["instanceId"].as_str()?.to_owned(),
            model: slug.to_owned(),
            exact,
        })
    };
    let models = |one: &Value| one["models"].as_array().cloned().unwrap_or_default();
    if let Some(wanted) = model {
        for one in &candidates {
            let driver = one["driver"].as_str().unwrap_or_default();
            if let Some(slug) = selectable(&models(one), driver, wanted.trim()) {
                return chosen(one, &slug, true);
            }
        }
    }
    let all = models(fallback);
    let default = all.iter().find(|one| one["isDefault"] == Value::Bool(true));
    let slug = default.or_else(|| all.first())?["slug"].as_str()?;
    chosen(fallback, slug, model.is_none())
}

/// `resolveSelectableModel`.
fn selectable(models: &[Value], driver: &str, wanted: &str) -> Option<String> {
    let slug = |one: &Value| one["slug"].as_str().map(str::to_owned);
    let by_slug = |wanted: &str| models.iter().find(|one| one["slug"] == wanted);
    let lower = wanted.to_lowercase();
    let same = |value: &Value| {
        value
            .as_str()
            .is_some_and(|one| one.to_lowercase() == lower)
    };
    let by_name = || models.iter().find(|one| same(&one["name"]));
    let by_alias = || {
        models.iter().find(|one| {
            let aliases = one["aliases"].as_array();
            aliases.is_some_and(|aliases| aliases.iter().any(same))
        })
    };
    let found = by_slug(wanted)
        .or_else(by_name)
        .or_else(by_alias)
        .or_else(|| by_slug(short_name(driver, wanted)?));
    found.and_then(slug)
}

/// `MODEL_SLUG_ALIASES_BY_PROVIDER`.
fn short_name(driver: &str, wanted: &str) -> Option<&'static str> {
    Some(match (driver, wanted) {
        ("codex", "gpt-5-codex" | "5.4") => "gpt-5.4",
        ("codex", "5.3" | "gpt-5.3") => "gpt-5.3-codex",
        ("codex", "5.3-spark" | "gpt-5.3-spark") => "gpt-5.3-codex-spark",
        ("cursor", "composer") => "composer-2.5",
        ("cursor", "composer-1.5" | "composer-1") => "composer-1.5",
        ("cursor", "opus-4.6-thinking" | "opus-4.6") => "claude-opus-4-6",
        ("cursor", "sonnet-4.6-thinking" | "sonnet-4.6") => "claude-sonnet-4-6",
        ("cursor", "opus-4.5-thinking" | "opus-4.5") => "claude-opus-4-5",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn recorded() -> Value {
        let recorded = include_str!("../../tests/upstream/expected/outside-links.json");
        serde_json::from_str(recorded).expect("the recording")
    }

    /// A link read, told as the recording tells upstream's reading of it.
    fn told(read: Result<Link, &str>) -> Value {
        let shown = |prompt: Prompt| json!({"text": prompt.text, "hidden": prompt.hidden});
        match read {
            Ok(Link::Pairing { text, .. }) => json!({ "pairing": text }),
            Ok(Link::New(new)) => {
                let repository = new.repository;
                let repository = repository
                    .map(|one| json!({"host": one.host, "path": one.path, "clone": one.address}));
                json!({"new": shown(new.prompt), "repository": repository,
                       "provider": new.provider, "model": new.model})
            }
            Ok(Link::Pull(pull)) => {
                let of = pull.repository;
                json!({"pull": {"host": of.host, "path": of.path, "clone": of.address,
                                "number": pull.number, "url": pull.url},
                       "prompt": pull.prompt.map(shown)})
            }
            Ok(Link::Thread { thread, prompt }) => {
                json!({"thread": [thread.environment, thread.threads[0]],
                       "prompt": prompt.map(shown)})
            }
            // Upstream takes these for no link of its own.
            Ok(Link::Web(_)) => Value::Null,
            Err(why) => {
                let kind = [
                    ("longer than", "too-long"),
                    ("only hidden", "only-hidden"),
                    ("pull request", "pull-request"),
                    ("no prompt", "no-prompt"),
                    ("repository", "repository"),
                ];
                let found = kind.iter().find(|(words, _)| why.contains(words));
                found.map_or(Value::Null, |(_, kind)| json!({ "error": kind }))
            }
        }
    }

    #[test]
    fn a_link_is_read_as_the_desktop_app_reads_it() {
        let recorded = recorded();
        let cases = recorded["cases"].as_array().expect("the cases");
        assert!(cases.len() > 50);
        for case in cases {
            let text = case[0].as_str().expect("a link");
            assert_eq!(told(link(text, &[])), case[1], "{text}");
        }
        for case in recorded["long"].as_array().expect("the long ones") {
            let unit = case[0].as_str().expect("what repeats");
            let count = usize::try_from(case[1].as_u64().expect("how often")).expect("a count");
            let prompt = unit.repeat(count) + case[2].as_str().expect("what follows");
            let mut url = Url::parse("talia://new").expect("a link");
            url.query_pairs_mut().append_pair("prompt", &prompt);
            let read = told(link(url.as_str(), &[]));
            assert_eq!(read["error"], case[3], "{count} of {unit}");
        }
    }

    #[test]
    fn a_model_and_a_project_are_chosen_as_upstream_chooses_them() {
        let recorded = recorded();
        let config = json!({"providers": recorded["providers"]});
        for case in recorded["choices"].as_array().expect("the choices") {
            let provider = case[0].as_str().expect("a provider");
            let found = choice(&config, provider, case[1].as_str()).map(|found| {
                json!({"instance": found.instance, "model": found.model, "exact": found.exact})
            });
            assert_eq!(found.unwrap_or(Value::Null), case[2], "{case}");
        }
        let projects: Vec<Project> = { recorded["projects"].as_array().expect("projects").iter() }
            .map(|one| {
                let mut one = one.clone();
                one["title"] = json!("lamp");
                serde_json::from_value(one).expect("a project")
            })
            .collect();
        for case in recorded["matched"].as_array().expect("the matches") {
            let repository = Repository {
                host: case[0]["host"].as_str().expect("a host").to_owned(),
                path: case[0]["path"].as_str().expect("a path").to_owned(),
                address: String::new(),
            };
            let found: Vec<&str> = { projects.iter() }
                .filter(|project| repository.is_of(project))
                .map(|project| project.id.as_str())
                .collect();
            assert_eq!(json!(found), case[1], "{repository:?}");
        }
    }

    #[test]
    fn a_link_names_no_file_and_runs_nothing() {
        for text in [
            "file:///etc/passwd",
            "FILE:///etc/passwd",
            "/etc/passwd",
            "../lamp.html",
            "javascript:alert(1)",
            "data:text/html,x",
            "talia:///etc/passwd",
            "talia://open?folder=/",
            "talia://new/../threads?prompt=x",
            "t3code://new?prompt=hi",
            "vscode://file/etc/passwd",
            "talia://new?prompt=a\nb",
        ] {
            let read = link(text, &[]);
            assert!(read.is_err(), "{text} became {read:?}");
        }
    }

    #[test]
    fn an_address_that_signs_in_or_is_no_web_address_is_not_taken() {
        let named = |name: &str, value: &str| {
            let mut url = Url::parse("talia://new?prompt=Oil").expect("a link");
            url.query_pairs_mut().append_pair(name, value);
            link(url.as_str(), &[])
        };
        for address in [
            "https://oil@github.com/octo/lamp",
            "https://oil:wick@github.com/octo/lamp",
            "https://github.com/octo/lamp?access_token=wick",
            "https://github.com/octo/lamp?key=wick",
            "git@github.com:octo/lamp",
            "file:///tmp/lamp",
            "ext::sh -c id",
            "--upload-pack=id",
            "-octo/lamp",
        ] {
            let read = named("repo", address);
            assert!(read.is_err(), "{address} became {read:?}");
            let pull = format!("{address}/pull/1");
            let read = named("pr", &pull);
            assert!(read.is_err(), "{pull} became {read:?}");
        }
        // What the rest of a request's address says is left out, not held against it.
        assert!(named("pr", "https://github.com/octo/lamp/pull/1/files?diff=split").is_ok());
    }

    #[test]
    fn what_a_paired_server_calls_a_thread_is_a_thread_and_the_rest_a_page() {
        let origins = ["http://127.0.0.1:3773".to_owned()];
        let thread = link("http://127.0.0.1:3773/threads/env/thread", &origins);
        assert!(matches!(thread, Ok(Link::Thread { prompt: None, .. })));
        for page in [
            "http://127.0.0.1:3773/settings/general",
            "http://tower.example.test/threads/env/thread",
            "https://example.test/a?b=c#d",
        ] {
            assert_eq!(link(page, &origins), Ok(Link::Web(page.to_owned())));
        }
        // Said as it will be loaded.
        assert_eq!(
            link("HTTPS://ex\u{E4}mple.test/a b", &origins),
            Ok(Link::Web("https://xn--exmple-cua.test/a%20b".to_owned()))
        );
    }

    /// Upstream's hosted app and the page of Talia Connect.
    #[test]
    fn a_link_to_a_hosted_app_opens_here() {
        for app in HOSTED {
            let thread = link(&format!("{app}/threads/env/thread"), &[]);
            let named = matches!(&thread, Ok(Link::Thread { prompt: None, .. }));
            assert!(named, "{app}: {thread:?}");
            let new = link(&format!("{app}/new?prompt=hi"), &[]);
            assert!(matches!(new, Ok(Link::New(_))), "{app}: {new:?}");
        }
        for other in [
            "https://app.talialabs.dev.example.test",
            "http://app.talialabs.dev",
        ] {
            let page = format!("{other}/threads/env/thread");
            assert_eq!(link(&page, &[]), Ok(Link::Web(page.clone())), "{page}");
        }
    }

    #[test]
    fn a_pairing_link_names_the_address_it_leads_to() {
        let of = |inner: &str| {
            let mut url = Url::parse("talia://pair").expect("a link");
            url.query_pairs_mut().append_pair("pairingUrl", inner);
            match link(url.as_str(), &[]) {
                Ok(Link::Pairing { origin, .. }) => Some(origin),
                _ => None,
            }
        };
        // Neither a name before the address nor the hosted app hides where it goes.
        assert_eq!(
            of("http://good.example.test@evil.example.test/pair#token=A").as_deref(),
            Some("http://evil.example.test")
        );
        assert_eq!(
            of("https://app.t3.codes/pair?host=evil.example.test#token=A").as_deref(),
            Some("https://evil.example.test")
        );
        assert_eq!(of("file:///pair#token=A"), None);
        assert_eq!(of("http://evil.example.test/pair"), None);
    }

    /// Review: spellings that could make a question or the pairing screen name another place.
    #[test]
    fn no_spelling_hides_where_a_link_leads() {
        let web = |text: &str| match link(text, &[]) {
            Ok(Link::Web(address)) => Some((host_of(&address), address)),
            _ => None,
        };
        for (text, host) in [
            (
                "https://good.example.test@evil.example.test/",
                "evil.example.test",
            ),
            (
                "https://good.example.test%2F@evil.example.test/",
                "evil.example.test",
            ),
            (
                "https://good.example.test\\@evil.example.test/",
                "good.example.test",
            ),
            ("https://EVIL.example.test/", "evil.example.test"),
            (
                "https://g\u{43E}\u{43E}d.example.test/",
                "xn--gd-fmca.example.test",
            ),
            ("http://2130706433/", "127.0.0.1"),
            ("http:evil.example.test", "evil.example.test"),
        ] {
            let read = web(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(read.0, host, "{text}");
            assert!(read.1.is_ascii(), "{text}");
        }
        // Right-to-left marks and invisible letters are written out or refused.
        let (_, said) = web("https://evil.example.test/\u{202E}gnp.exe").expect("a page");
        assert!(said.contains("%E2%80%AE"), "{said}");
        for text in [
            "https://a\u{0}b/",
            "talia://pair?pairingUrl=http%3A%2F%2Fa%0Ab%2F%23token%3DA",
        ] {
            assert!(link(text, &[]).is_err(), "{text}");
        }
        // The first of two counts, for what is shown and for what is used.
        let two = "talia://pair?pairingUrl=http%3A%2F%2Fa.test%2F%23token%3DA&pairingUrl=http%3A%2F%2Fb.test%2F%23token%3DB";
        assert!(
            matches!(link(two, &[]), Ok(Link::Pairing { origin, .. }) if origin == "http://a.test")
        );
        assert!(matches!(
            link("TALIA://new?prompt=a", &[]),
            Ok(Link::New(_))
        ));
        assert!(
            link(
                &format!("talia://new?prompt={}", "a".repeat(LONGEST_LINK)),
                &[]
            )
            .is_err()
        );
    }
}
