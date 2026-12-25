//! What a link in an answer is: a thread, a change request or an issue of a host that a project
//! here is a checkout of, or neither (`threadLinks.ts`, `changeRequestLinks.ts`, `issueLinks.ts`
//! and each forge's `definition.ts`). Held against the web app's own code by
//! `tests/upstream/links.mjs`.

use std::borrow::Cow;
use std::ops::Range;

use ::url::Url;
use rune_markdown::{Event, LinkType, Options, Parser, Tag, TagEnd};
use serde_json::Value;

use crate::issues::Reference;
use crate::thread_pulls::identity::Identity;
use crate::thread_pulls::url::{self, canonical_path};

/// The thread routes of the hosted web apps: upstream's, and the page of Talia Connect.
const HOSTED: [&str; 2] = [
    "https://app.t3.codes/threads/",
    "https://app.talialabs.dev/threads/",
];

/// A link that names a thread. A v1 link names no environment: the message's own stands in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadLink {
    pub environment: Option<String>,
    pub thread: String,
    pub hosted: bool,
}

/// The first path segments the web app or its server serve as something other than a thread.
const NOT_THREADS: [&str; 8] = [
    "api",
    "assets",
    "attachments",
    "draft",
    "mcp",
    "oauth",
    "projects",
    "settings",
];

/// The server and the run a relative link to a workflow run names (`parseWorkflowRunHref`).
#[must_use]
pub fn workflow_run(href: &str) -> Option<(String, String)> {
    let query = href.strip_prefix("/workflows?")?;
    let query = query.split('#').next().unwrap_or_default();
    let pairs: Vec<_> = ::url::form_urlencoded::parse(query.as_bytes()).collect();
    let value = |wanted: &str| {
        let found = pairs.iter().find(|(name, _)| name == wanted);
        found
            .map(|(_, value)| value.to_string())
            .filter(|value| !value.trim().is_empty())
    };
    Some((value("env")?, value("run")?))
}

/// `parseThreadLinkHref`. `origins` serve the app, so their thread routes are thread links too.
#[must_use]
pub fn thread_link(href: &str, origins: &[&str]) -> Option<ThreadLink> {
    if let Some(path) = HOSTED.iter().find_map(|threads| href.strip_prefix(threads)) {
        return hosted(path);
    }
    let lower = href.get(..8).unwrap_or(href).to_ascii_lowercase();
    if !origins.is_empty() && (lower.starts_with("http:") || lower.starts_with("https:")) {
        return app_link(href, origins);
    }
    if let Some(thread) = href.strip_prefix("t3-thread://v1/") {
        return id(thread).map(|thread| ThreadLink {
            environment: None,
            thread,
            hosted: false,
        });
    }
    let (environment, thread) = href.strip_prefix("t3-thread://v2/")?.split_once('/')?;
    Some(ThreadLink {
        environment: Some(id(environment)?),
        thread: id(thread)?,
        hosted: false,
    })
}

/// An entity's id: text with something in it besides space.
fn id(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// `<env>/<thread>`, each escaped.
fn hosted(path: &str) -> Option<ThreadLink> {
    let (environment, thread) = path.split_once('/')?;
    let segment = |part: &str| {
        let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"_%-.".contains(&byte);
        let dots = part.starts_with('.') || part.ends_with('.');
        (!part.is_empty() && !dots && part.bytes().all(allowed)).then_some(())
    };
    segment(environment)?;
    segment(thread)?;
    Some(ThreadLink {
        environment: Some(id(&decode(environment)?)?),
        thread: id(&decode(thread)?)?,
        hosted: true,
    })
}

fn app_link(href: &str, origins: &[&str]) -> Option<ThreadLink> {
    let url = Url::parse(href).ok()?;
    let origin = url.origin();
    if !origin.is_tuple() || url.query().is_some_and(|q| !q.is_empty()) {
        return None;
    }
    if url.fragment().is_some_and(|f| !f.is_empty()) {
        return None;
    }
    let same = |one: &&str| Url::parse(one).is_ok_and(|one| one.origin() == origin);
    if !origins.iter().any(same) {
        return None;
    }
    if let Some(path) = url.path().strip_prefix("/threads/") {
        return hosted(path);
    }
    let path = url.path().strip_prefix('/')?;
    let first = path.split_once('/').map(|(first, _)| first);
    // `slice(0, -1)` of a path without a slash drops its last character, which no name is.
    if first.is_some_and(|first| NOT_THREADS.contains(&first)) {
        return None;
    }
    hosted(path)
}

/// `decodeURIComponent`, or `None` where it throws.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if first == b'%' {
            let hex = std::str::from_utf8(after.get(..2)?).ok()?;
            if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

impl ThreadLink {
    /// The threads it can name, as written and, for the app's own scheme, decoded
    /// (`threadLinkCandidates`).
    #[must_use]
    pub fn candidates(&self, own: &str) -> Vec<(String, String)> {
        let environment = self.environment.clone().unwrap_or_else(|| own.to_owned());
        let mut found = vec![(environment.clone(), self.thread.clone())];
        if !self.hosted
            && let Some(decoded) = decode(&self.thread)
            && decoded != self.thread
            && let Some(decoded) = id(&decoded)
        {
            found.push((environment, decoded));
        }
        found
    }
}

/// What `pullRequests.preview` says.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preview {
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub author: Option<Author>,
    pub state: String,
    pub is_draft: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Author {
    pub login: String,
    pub name: Option<String>,
}

/// A thread link in Markdown: where it stands, its address and what was written for it.
struct Found {
    range: Range<usize>,
    address: String,
    link: ThreadLink,
    written: Option<String>,
}

/// The thread links of a message's words: Markdown links, `<…>` and bare addresses, outside code.
fn found(words: &str, origins: &[&str]) -> Vec<Found> {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut all = Vec::new();
    // The link or picture that is open, and the text in it.
    let mut open: Option<(Range<usize>, String, String, bool)> = None;
    let mut code = false;
    for (event, range) in Parser::new_ext(words, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Link {
                dest_url,
                link_type,
                ..
            }) => {
                let angle = matches!(link_type, LinkType::Autolink);
                open = Some((range, dest_url.to_string(), String::new(), angle));
            }
            Event::End(TagEnd::Link) => {
                if let Some((range, address, text, angle)) = open.take()
                    && let Some(link) = thread_link(&address, origins)
                {
                    let own = angle || thread_link(&text, origins).is_some();
                    let written = (!own && !text.trim().is_empty()).then_some(text);
                    all.push(Found {
                        range,
                        address,
                        link,
                        written,
                    });
                }
            }
            Event::Start(Tag::CodeBlock(_) | Tag::Image { .. }) => code = true,
            Event::End(TagEnd::CodeBlock | TagEnd::Image) => code = false,
            Event::Text(text) | Event::Code(text) if open.is_some() => {
                if let Some((.., label, _)) = &mut open {
                    label.push_str(&text);
                }
            }
            // A title that was written over two lines.
            Event::SoftBreak | Event::HardBreak if open.is_some() => {
                if let Some((.., label, _)) = &mut open {
                    label.push(' ');
                }
            }
            Event::Text(_) if !code => bare(words, range, origins, &mut all),
            _ => {}
        }
    }
    all
}

/// Addresses standing in the words on their own, which the screen makes links of.
fn bare(words: &str, range: Range<usize>, origins: &[&str], all: &mut Vec<Found>) {
    let text = &words[range.clone()];
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|at| at + from) {
        let rest = &text[at..];
        let end = rest
            .find(|c: char| c.is_whitespace() || "<>\"`".contains(c))
            .unwrap_or(rest.len());
        let address =
            rest[..end].trim_end_matches(['.', ',', ':', ';', '!', '?', ')', ']', '*', '_', '~']);
        from = at + end.max(4).min(rest.len());
        while !text.is_char_boundary(from) {
            from += 1;
        }
        let glued = text[..at].ends_with(|c: char| c.is_alphanumeric());
        if !glued && let Some(link) = thread_link(address, origins) {
            all.push(Found {
                range: range.start + at..range.start + at + address.len(),
                address: address.to_owned(),
                link,
                written: None,
            });
        }
    }
}

/// The threads a message's words link to.
#[must_use]
pub fn thread_links(words: &str, origins: &[&str]) -> Vec<ThreadLink> {
    found(words, origins)
        .into_iter()
        .map(|one| one.link)
        .collect()
}

/// For each thread link: what its chip says, and what the words as written have there. A
/// selection of an answer is made on the screen, and is quoted in the words as written.
#[must_use]
pub fn chip_words(
    words: &str,
    origins: &[&str],
    mut label: impl FnMut(&ThreadLink, Option<&str>) -> String,
) -> Vec<(String, String)> {
    let all = found(words, origins).into_iter();
    all.map(|one| {
        let shown = label(&one.link, one.written.as_deref());
        (shown, one.written.unwrap_or(one.address))
    })
    .filter(|(shown, written)| shown != written)
    .collect()
}

/// A letter of plain text, such as a title, as Markdown that shows it as it is. A bracket is a
/// reference: the app's Markdown takes `\[Fix\]` and `\(again\)` for formulas, which show their
/// backslashes unless they are typeset.
pub(crate) fn literal(out: &mut String, c: char) {
    let bracket = match c {
        '[' => "&#91;",
        ']' => "&#93;",
        '(' => "&#40;",
        ')' => "&#41;",
        _ => {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
            return;
        }
    };
    out.push_str(bracket);
}

/// The words with each thread link's label replaced by what `label` says of it.
#[must_use]
pub fn relabel<'a>(
    words: &'a str,
    origins: &[&str],
    mut label: impl FnMut(&ThreadLink, Option<&str>) -> String,
) -> Cow<'a, str> {
    if !words.contains("t3-thread:")
        && !words.contains("/threads/")
        && !origins.iter().any(|origin| words.contains(origin))
    {
        return Cow::Borrowed(words);
    }
    let found = found(words, origins);
    if found.is_empty() {
        return Cow::Borrowed(words);
    }
    let mut out = String::with_capacity(words.len());
    let mut at = 0;
    for one in found {
        if one.range.start < at {
            continue;
        }
        out.push_str(&words[at..one.range.start]);
        let label = label(&one.link, one.written.as_deref());
        out.push('[');
        for c in label.chars() {
            literal(&mut out, if c.is_control() { ' ' } else { c });
        }
        out.push_str("](<");
        out.push_str(&one.address);
        out.push_str(">)");
        at = one.range.end;
    }
    out.push_str(&words[at..]);
    Cow::Owned(out)
}

/// A project as far as a link is matched against it.
#[derive(Clone, Copy, Debug)]
pub struct Project<'a> {
    pub id: &'a str,
    pub identity: Option<&'a Identity>,
}

/// Where a change request's link opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pull {
    pub project: String,
    pub host: String,
    pub repository: String,
    pub number: u64,
}

fn http(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// `URL.host`: with the port where it is not the scheme's own.
fn authority(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// The first segment of the project's key, or else the forge's name.
fn key_host(key: &str, kind: &str) -> String {
    match key.split('/').next().unwrap_or_default().trim() {
        "" => kind.to_owned(),
        host => host.to_lowercase(),
    }
}

/// `canonicalRepositoryKey` of the hosts that spell a repository in more than one way.
fn one_key(key: &str) -> String {
    url::forge_key(key).unwrap_or_else(|| key.to_owned())
}

struct Named<'a> {
    host: &'a str,
    authority: Option<&'a str>,
    repository: &'a str,
}

/// `isChangeRequestAuthorityOfProject`.
fn authority_of(identity: &Identity, link: &Named) -> bool {
    let Some(wanted) = link.authority else {
        return true;
    };
    // An SSH remote does not name the server's port.
    let Some(remote) = http(&identity.locator.remote_url) else {
        return true;
    };
    authority(&remote).as_deref() == Some(wanted)
}

fn on_host(host: &str, identity: &Identity, link: &Named) -> bool {
    authority_of(identity, link)
        && (host == link.host.to_lowercase() || Some(host) == link.authority)
}

fn in_repository_of(host: &str, identity: &Identity, link: &Named) -> bool {
    let path = identity
        .display_name
        .clone()
        .or_else(|| match (&identity.owner, &identity.name) {
            (Some(owner), Some(name)) if !owner.is_empty() && !name.is_empty() => {
                Some(format!("{owner}/{name}"))
            }
            _ => None,
        });
    path.is_some_and(|path| canonical_path(&path) == canonical_path(link.repository))
        && on_host(host, identity, link)
}

fn web_url(identity: &Identity) -> Option<Url> {
    identity.web_url.as_deref().and_then(http)
}

/// The host the forge lists and keys change requests under (`changeRequestHost`).
fn change_host(identity: &Identity, kind: &str) -> String {
    if kind == "forgejo" {
        let named = web_url(identity).or_else(|| http(&identity.locator.remote_url));
        if let Some(host) = named.as_ref().and_then(authority) {
            return host;
        }
    }
    key_host(&identity.canonical_key, kind)
}

fn holds(identity: &Identity, link: &Named) -> bool {
    let Some(kind) = identity.provider.as_deref() else {
        return false;
    };
    let linked = || canonical_path(&format!("{}/{}", link.host, link.repository));
    match kind {
        "forgejo" => {
            if !authority_of(identity, link) {
                return false;
            }
            let Some(web) = web_url(identity) else {
                return in_repository_of(&change_host(identity, kind), identity, link);
            };
            authority(&web).as_deref() == Some(&link.authority.unwrap_or(link.host).to_lowercase())
                && canonical_path(web.path().trim_matches('/')) == canonical_path(link.repository)
        }
        "azure-devops" => {
            authority_of(identity, link)
                && one_key(&canonical_path(&identity.canonical_key)) == one_key(&linked())
        }
        "tanstack-source" => {
            on_host(&key_host(&identity.canonical_key, kind), identity, link)
                && one_key(&canonical_path(&identity.canonical_key)) == one_key(&linked())
        }
        "gitlab" | "bitbucket" => {
            let mut identity = identity.clone();
            identity.canonical_key = one_key(&identity.canonical_key);
            let host = key_host(&identity.canonical_key, kind);
            in_repository_of(&host, &identity, link)
        }
        _ => in_repository_of(&key_host(&identity.canonical_key, kind), identity, link),
    }
}

/// `canReadChangeRequestOnHost`: whether this project can lend itself to read it.
fn lends(identity: &Identity, link: &Named) -> bool {
    let Some(kind) = identity.provider.as_deref() else {
        return false;
    };
    match kind {
        "azure-devops" => false,
        "forgejo" => {
            let Some(web) = web_url(identity) else {
                return on_host(&change_host(identity, kind), identity, link);
            };
            let parts: Vec<&str> = web.path().trim_matches('/').split('/').collect();
            let mount = parts[..parts.len().saturating_sub(2)].join("/");
            authority(&web).as_deref() == Some(&link.authority.unwrap_or(link.host).to_lowercase())
                && (mount.is_empty()
                    || link
                        .repository
                        .to_lowercase()
                        .starts_with(&format!("{}/", mount.to_lowercase())))
        }
        "gitlab" | "bitbucket" => {
            let mut identity = identity.clone();
            identity.canonical_key = one_key(&identity.canonical_key);
            on_host(&key_host(&identity.canonical_key, kind), &identity, link)
        }
        _ => on_host(&key_host(&identity.canonical_key, kind), identity, link),
    }
}

/// `repositorySelector`: how the forge's own API names the project's repository.
pub(crate) fn selector(identity: &Identity) -> Option<String> {
    let owned = match (&identity.owner, &identity.name) {
        (Some(owner), Some(name)) if !owner.is_empty() && !name.is_empty() => {
            Some(format!("{owner}/{name}"))
        }
        _ => None,
    };
    let shown = identity
        .display_name
        .clone()
        .filter(|name| !name.is_empty());
    match identity.provider.as_deref() {
        Some("azure-devops") => {
            let name = identity
                .name
                .clone()
                .filter(|name| !name.is_empty())
                .or_else(|| {
                    let mut segments = shown.as_deref()?.split('/');
                    let last = segments.rfind(|part| *part != "_git");
                    last.map(str::to_owned)
                });
            name.map(|name| decode(&name).unwrap_or(name))
        }
        Some("gitcafe") => {
            let path = gitcafe_path(&shown.or(owned)?)?;
            let path = path.strip_suffix(".git").unwrap_or(&path);
            (!path.is_empty()).then(|| path.to_owned())
        }
        _ => shown.or(owned),
    }
}

fn gitcafe_path(path: &str) -> Option<String> {
    let segments: Option<Vec<String>> = path.split('/').map(decode).collect();
    let segments = segments?;
    let bad = |part: &String| part.contains(|c: char| c == '/' || c.is_whitespace());
    (!segments.iter().any(bad)).then(|| segments.join("/"))
}

/// Where a click on a change request's link opens it in the app
/// (`resolveChangeRequestLinkTarget`); `None` for the browser. `current` is the project the link
/// came from; `lend` allows a sibling repository on the same host.
#[must_use]
pub fn pull_target(
    address: &str,
    projects: &[Project],
    current: Option<&str>,
    lend: bool,
) -> Option<Pull> {
    let parsed = url::parse(address)?;
    let link = Named {
        host: &parsed.host,
        authority: parsed.authority.as_deref(),
        repository: &parsed.repository,
    };
    let mut candidates: Vec<&Project> = projects.iter().collect();
    candidates.sort_by_key(|project| Some(project.id) != current);
    let own = candidates
        .iter()
        .find(|one| one.identity.is_some_and(|identity| holds(identity, &link)));
    let project = own.copied().or_else(|| {
        if !lend {
            return None;
        }
        let same_host = candidates
            .iter()
            .find(|one| one.identity.is_some_and(|identity| lends(identity, &link)));
        same_host
            .or_else(|| {
                // A folder of several repositories has no remote of its own.
                candidates
                    .iter()
                    .find(|one| Some(one.id) == current && one.identity.is_none())
            })
            .copied()
    })?;
    Some(Pull {
        project: project.id.to_owned(),
        host: parsed
            .authority
            .clone()
            .unwrap_or_else(|| parsed.host.clone()),
        repository: parsed.repository.clone(),
        number: parsed.number,
    })
}

/// What the hover card of a change request's link reads (`resolvePullRequestPreviewTarget`).
#[must_use]
pub fn preview_target(address: &str, projects: &[Project], current: Option<&str>) -> Option<Pull> {
    let parsed = url::parse(address)?;
    let link = Named {
        host: &parsed.host,
        authority: parsed.authority.as_deref(),
        repository: &parsed.repository,
    };
    let project = projects
        .iter()
        .find(|one| one.identity.is_some_and(|identity| holds(identity, &link)))
        .or_else(|| {
            projects
                .iter()
                .find(|one| Some(one.id) == current && one.identity.is_none())
        })?;
    Some(Pull {
        project: project.id.to_owned(),
        host: parsed
            .authority
            .clone()
            .unwrap_or_else(|| parsed.host.clone()),
        repository: project
            .identity
            .and_then(selector)
            .unwrap_or_else(|| parsed.repository.clone()),
        number: parsed.number,
    })
}

#[derive(Clone, Debug)]
struct Issue {
    kind: &'static str,
    host: String,
    scope: String,
    alias: Option<String>,
    key: String,
}

/// `parseIssuePath`: the scope of as many segments as `route` allows, then the number.
fn issue_path(url: &Url, route: &[&str], scope: Scope) -> Option<(String, String)> {
    let segments: Vec<&str> = url.path().split('/').skip(1).collect();
    let width = route.len() + 1;
    let at = match scope {
        Scope::Two => 2,
        Scope::One => 1,
        // As many as there are: a greedy pattern takes the last place the route stands.
        Scope::Deep => (2..=segments.len().saturating_sub(width))
            .rev()
            .find(|&at| segments[at..at + width - 1] == *route)?,
    };
    let rest = segments.get(at..)?;
    if rest.len() < width || rest[..width - 1] != *route {
        return None;
    }
    if segments[..at].iter().any(|part| part.is_empty()) {
        return None;
    }
    let number = url::positive(rest[width - 1])?;
    Some((segments[..at].join("/").to_lowercase(), number.to_string()))
}

#[derive(Clone, Copy)]
enum Scope {
    One,
    Two,
    Deep,
}

const KINDS: [&str; 5] = ["gitcafe", "azure-devops", "gitlab", "github", "forgejo"];

fn is_github(host: &str) -> bool {
    host == "github.com" || host.ends_with(".ghe.com") || host.split('.').any(|l| l == "github")
}

fn is_forgejo(host: &str) -> bool {
    host == "codeberg.org" || host.split('.').any(|l| l == "forgejo" || l == "gitea")
}

/// One forge's reading of an issue's address; `known` when a project here says the host is its.
fn issue_of(kind: &'static str, url: &Url, known: bool) -> Option<Issue> {
    let host = url.host_str()?.to_lowercase();
    let mut alias = None;
    let (scope, key) = match kind {
        "github" if known || is_github(&host) => issue_path(url, &["issues"], Scope::Two)?,
        "forgejo" if known || is_forgejo(&host) => issue_path(url, &["issues"], Scope::Deep)?,
        "gitlab" => {
            if url.path().starts_with("/groups/") {
                return None;
            }
            issue_path(url, &["-", "issues"], Scope::Deep)
                .or_else(|| issue_path(url, &["-", "issues", "incident"], Scope::Deep))
                .or_else(|| issue_path(url, &["-", "work_items"], Scope::Deep))?
        }
        "azure-devops" => {
            let legacy = host.ends_with(".visualstudio.com");
            let route = ["_workitems", "edit"];
            let (scope, key) = issue_path(url, &route, Scope::Two).or_else(|| {
                legacy
                    .then(|| issue_path(url, &route, Scope::One))
                    .flatten()
            })?;
            let scope = scope
                .split('/')
                .map(|part| decode(part).unwrap_or_else(|| part.to_owned()))
                .collect::<Vec<_>>()
                .join("/")
                .to_lowercase();
            if legacy {
                alias = match scope.strip_prefix("defaultcollection/") {
                    Some(rest) if !rest.contains('/') => Some(rest.to_owned()),
                    _ if !scope.contains('/') => Some(format!("defaultcollection/{scope}")),
                    _ => None,
                };
            }
            (scope, key)
        }
        "gitcafe" if matches!(host.as_str(), "git.cafe" | "staging.git.cafe") => {
            let (scope, key) = issue_path(url, &["issues"], Scope::Two)?;
            (gitcafe_path(&scope)?.to_lowercase(), key)
        }
        _ => return None,
    };
    Some(Issue {
        kind,
        host,
        scope,
        alias,
        key,
    })
}

/// Where a project's issues live on its git host.
fn issue_scope(identity: &Identity) -> Option<String> {
    if identity.provider.as_deref() != Some("azure-devops") {
        return selector(identity);
    }
    let segments: Vec<String> = identity
        .display_name
        .as_deref()
        .unwrap_or_default()
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| decode(part).unwrap_or_else(|| part.to_owned()))
        .collect();
    let at = segments.iter().position(|part| part == "_git");
    if at == Some(2) {
        return Some(segments[..2].join("/"));
    }
    let (repository, first) = match at {
        Some(at @ (0 | 1)) => (segments.get(at + 1)?, segments.first()?),
        // `indexOf` gives -1, which is neither.
        _ => return None,
    };
    let host = identity
        .canonical_key
        .split('/')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let legacy = host.ends_with(".visualstudio.com");
    if at == Some(0) {
        return legacy.then(|| repository.clone());
    }
    if host == "dev.azure.com" {
        return Some(format!("{first}/{repository}"));
    }
    if !legacy {
        return None;
    }
    Some(if first.eq_ignore_ascii_case("defaultcollection") {
        repository.clone()
    } else {
        first.clone()
    })
}

/// The trackers, hosts and scopes a project's git host binds it to (`issueBindings`).
fn bindings(identity: &Identity) -> Vec<(&str, String, String)> {
    let Some(kind) = identity
        .provider
        .as_deref()
        .filter(|kind| *kind != "unknown")
    else {
        return Vec::new();
    };
    let Some(scope) = issue_scope(identity) else {
        return Vec::new();
    };
    let host = change_host(identity, kind);
    let mut found = vec![(kind, host.clone(), scope.to_lowercase())];
    let Some(origin) = &identity.origin else {
        return found;
    };
    let origin_url = http(&origin.remote_url);
    let primary = http(&identity.locator.remote_url).or_else(|| web_url(identity));
    let same_host = key_host(&origin.canonical_key, "") == key_host(&identity.canonical_key, "");
    let elsewhere = origin_url.as_ref().is_some_and(|url| match &primary {
        Some(primary) => url.origin() != primary.origin(),
        None => authority(url).as_deref() != Some(host.as_str()),
    });
    if !same_host || elsewhere {
        return found;
    }
    let display = origin.display_name.clone().unwrap_or_else(|| {
        let mut parts = origin.canonical_key.split('/');
        parts.next();
        parts.collect::<Vec<_>>().join("/")
    });
    let forked = Identity {
        provider: Some(kind.to_owned()),
        canonical_key: origin.canonical_key.clone(),
        display_name: Some(display),
        ..Identity::default()
    };
    if let Some(other) = issue_scope(&forked)
        && other.to_lowercase() != scope.to_lowercase()
    {
        found.push((kind, host, other.to_lowercase()));
    }
    found
}

/// The issue an address names, and the project it is read through (`resolveIssueLinkTarget`
/// for a git host's tracker; [`linear_target`] is the rest of it).
#[must_use]
pub fn issue_target(
    address: &str,
    projects: &[Project],
    preferred: Option<&str>,
) -> Option<Reference> {
    let url = http(address)?;
    let authority = authority(&url)?;
    let hostname = url.host_str()?.to_lowercase();
    let parsed = KINDS
        .iter()
        .find_map(|kind| issue_of(kind, &url, false))
        .or_else(|| {
            projects
                .iter()
                .filter_map(|one| one.identity)
                .filter(|identity| {
                    bindings(identity)
                        .iter()
                        .any(|(_, host, _)| *host == hostname || *host == authority)
                })
                .find_map(|identity| {
                    let kind = identity.provider.as_deref()?;
                    let kind = KINDS.iter().find(|one| **one == kind)?;
                    issue_of(kind, &url, true)
                })
        })?;
    let mut on_host: Vec<(&str, String, String, &str)> = Vec::new();
    for project in projects {
        for (kind, host, scope) in project.identity.map(bindings).unwrap_or_default() {
            if kind == parsed.kind && (host == parsed.host || host == authority) {
                on_host.push((kind, host, scope, project.id));
            }
        }
    }
    if on_host.iter().any(|(_, host, ..)| *host == authority) {
        on_host.retain(|(_, host, ..)| *host == authority);
    }
    let first = |scope: &str| {
        let matching = || on_host.iter().filter(move |(.., s, _)| s.as_str() == scope);
        matching()
            .find(|(.., id)| Some(*id) == preferred)
            .or_else(|| matching().next())
    };
    let own = first(&parsed.scope).or_else(|| parsed.alias.as_deref().and_then(first));
    let lender = own.or_else(|| {
        on_host
            .iter()
            .find(|(.., id)| Some(*id) == preferred)
            .or_else(|| on_host.first())
    })?;
    let (kind, host, bound, project) = lender;
    Some(Reference {
        project_id: (*project).to_owned(),
        tracker: (*kind).to_owned(),
        host: host.clone(),
        scope: if own.is_some() {
            bound.clone()
        } else {
            parsed.scope.clone()
        },
        key: parsed.key,
    })
}

/// The host of Linear's issues.
const LINEAR: &str = "linear.app";

/// Whether the words may hold a Linear link (`mayContainStandaloneIssueLink`), which only the
/// server's trackers can resolve.
#[must_use]
pub fn may_link_linear(words: &str) -> bool {
    let words = words.to_ascii_lowercase();
    words.match_indices(LINEAR).any(|(at, host)| {
        let rest = &words[at + host.len()..];
        let rest = rest.strip_prefix(':').map_or(rest, |port| {
            port.trim_start_matches(|c: char| c.is_ascii_digit())
        });
        rest.starts_with('/')
    })
}

/// The Linear issue an address names, and the project it is read through
/// (`resolveStandaloneIssueLink`). `trackers` is the server's `issueTrackers.list`: a link is one
/// only when an account that signs in reaches the workspace it names.
#[must_use]
pub fn linear_target(
    address: &str,
    projects: &[Project],
    preferred: Option<&str>,
    trackers: &Value,
) -> Option<Reference> {
    let url = http(address)?;
    if url.scheme() != "https" || authority(&url)? != LINEAR {
        return None;
    }
    let mut path = url.path_segments()?;
    let workspace = path.next().filter(|workspace| !workspace.is_empty())?;
    path.next().filter(|resource| *resource == "issue")?;
    let key = path.next()?;
    let (team, number) = key.split_once('-')?;
    let a_team = team.starts_with(|c: char| c.is_ascii_uppercase())
        && team
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    let a_number = number.starts_with(|c: char| matches!(c, '1'..='9'))
        && number.chars().all(|c| c.is_ascii_digit());
    if !a_team || !a_number {
        return None;
    }
    let linear = |of: &Value| of["tracker"].as_str() == Some("linear");
    let accounts: Vec<Option<&str>> = ["trackers", "accounts"]
        .iter()
        .filter_map(|list| trackers[*list].as_array())
        .flatten()
        .filter(|connection| {
            linear(connection)
                && connection["account"].is_string()
                && connection["workspace"]
                    .as_str()
                    .is_some_and(|one| one.to_lowercase() == workspace.to_lowercase())
        })
        .map(|connection| connection["accountId"].as_str())
        .collect();
    // A project bound with an added account is in the second list.
    let binding = |id: &str| {
        ["accountBindings", "bindings"]
            .iter()
            .find_map(|list| trackers[*list].get(id))
    };
    let on_tracker: Vec<(&str, &Value)> = projects
        .iter()
        .filter_map(|project| Some((project.id, binding(project.id)?)))
        .filter(|(_, binding)| linear(binding) && accounts.contains(&binding["accountId"].as_str()))
        .collect();
    let bound_scope = |binding: &Value| {
        let added = binding["additionalScopes"].as_array();
        std::iter::once(&binding["scope"])
            .chain(added.into_iter().flatten())
            .filter_map(Value::as_str)
            .find(|one| one.to_lowercase() == team.to_lowercase())
            .map(str::to_owned)
    };
    let preferred_first = |own: bool| {
        let matching = || {
            on_tracker
                .iter()
                .filter(move |(_, binding)| !own || bound_scope(binding).is_some())
        };
        matching()
            .find(|(id, _)| Some(*id) == preferred)
            .or_else(|| matching().next())
    };
    let own = preferred_first(true);
    let (project, _) = own.or_else(|| preferred_first(false))?;
    Some(Reference {
        project_id: (*project).to_owned(),
        tracker: "linear".to_owned(),
        host: LINEAR.to_owned(),
        scope: own
            .and_then(|(_, binding)| bound_scope(binding))
            .unwrap_or_else(|| team.to_owned()),
        key: key.to_owned(),
    })
}

#[cfg(test)]
mod tests;
