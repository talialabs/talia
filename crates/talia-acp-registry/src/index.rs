//! What the ACP Registry's index says (`AcpRegistrySupport.ts`): reading it,
//! which of an agent's downloads this computer takes, and the search.
//!
//! The index is someone else's text. An entry that does not hold to upstream's
//! schema is left out whole, so what is here can be used without another look:
//! ids and versions are safe as folder names, package names carry an exact
//! version, and addresses are HTTPS without a password.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value};
use talia_prims::js;

/// The most agents an index may name.
const MAX_AGENTS: usize = 512;

/// Variables a download sets for its agent.
pub type Vars = IndexMap<String, String>;

/// An npm or PyPI package.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    /// With its exact version.
    pub spec: String,
    pub args: Vec<String>,
    pub env: Vars,
}

/// An archive for one platform.
#[derive(Debug, Clone, PartialEq)]
pub struct Binary {
    pub archive: String,
    /// The program inside, as the index writes it: not yet known to be safe.
    pub command: String,
    pub sha256: Option<String>,
    pub args: Vec<String>,
    pub env: Vars,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    pub license: Option<String>,
    pub website: Option<String>,
    pub repository: Option<String>,
    pub icon: Option<String>,
    pub binary: IndexMap<String, Binary>,
    pub npx: Option<Package>,
    pub uvx: Option<Package>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Index {
    pub agents: Vec<Agent>,
}

/// Why a text is no index, in the words of upstream's decoder.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Unreadable {
    #[error("Expected a valid JSON string")]
    Json,
    #[error("{0}")]
    Shape(String),
}

// Upstream's patterns. Versions become folder names, so "." and ".." must not
// pass.
const ID: &str = "^[a-z0-9][a-z0-9._-]*$";
const VERSION: &str = "^[A-Za-z0-9][A-Za-z0-9._+-]*$";
const EXACT: &str = r"v?[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?";

struct Patterns {
    id: Regex,
    version: Regex,
    npx: Regex,
    uvx: Regex,
    sha256: Regex,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    #[allow(clippy::expect_used, reason = "the patterns are written here")]
    let pattern = |text: &str| Regex::new(text).expect("the pattern is well formed");
    Patterns {
        id: pattern(ID),
        version: pattern(VERSION),
        npx: pattern(&format!(
            r"(?i)^(?:@[^/@\s]+/[^@\s]+|[a-z0-9][a-z0-9._-]*)@{EXACT}$"
        )),
        uvx: pattern(&format!(r"(?i)^[a-z0-9][a-z0-9._-]*(?:@|==){EXACT}$")),
        sha256: pattern("(?i)^[a-f0-9]{64}$"),
    }
});

/// A length as JavaScript counts it.
fn fits(text: &str, most: usize) -> bool {
    text.encode_utf16().count() <= most
}

fn string(value: &Value, most: usize) -> Option<String> {
    let text = value.as_str()?;
    fits(text, most).then(|| text.to_owned())
}

fn trimmed(value: &Value, most: usize) -> Option<String> {
    let text = js::trim(value.as_str()?);
    (!text.is_empty() && fits(text, most)).then(|| text.to_owned())
}

/// A key that may be absent. `None` when it is there and does not hold.
fn optional<T>(
    object: &Map<String, Value>,
    key: &str,
    read: impl FnOnce(&Value) -> Option<T>,
) -> Option<Option<T>> {
    match object.get(key) {
        None => Some(None),
        Some(value) => read(value).map(Some),
    }
}

fn https(value: &Value) -> Option<String> {
    let text = string(value, 2_048)?;
    is_https(&text).then_some(text)
}

/// Whether upstream takes this as an address it may ask.
#[must_use]
pub fn is_https(text: &str) -> bool {
    url::Url::parse(text).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none_or(str::is_empty)
    })
}

fn list(value: &Value, most: usize, each: usize) -> Option<Vec<String>> {
    let items = value.as_array().filter(|items| items.len() <= most)?;
    items.iter().map(|item| string(item, each)).collect()
}

fn arguments(object: &Map<String, Value>) -> Option<Vec<String>> {
    Some(optional(object, "args", |value| list(value, 64, 1_024))?.unwrap_or_default())
}

fn variables(object: &Map<String, Value>) -> Option<Vars> {
    let read = |value: &Value| {
        let entries = value.as_object()?.iter();
        entries
            .map(|(name, value)| {
                fits(name, 256)
                    .then(|| Some((name.clone(), string(value, 1_024)?)))
                    .flatten()
            })
            .collect::<Option<Vars>>()
    };
    Some(optional(object, "env", read)?.unwrap_or_default())
}

fn package(value: &Value, pattern: &Regex) -> Option<Package> {
    let object = value.as_object()?;
    let spec = string(object.get("package")?, 256)?;
    Some(Package {
        spec: Some(spec).filter(|spec| pattern.is_match(spec))?,
        args: arguments(object)?,
        env: variables(object)?,
    })
}

fn binary(value: &Value) -> Option<Binary> {
    let object = value.as_object()?;
    Some(Binary {
        archive: https(object.get("archive")?)?,
        command: string(object.get("cmd")?, 1_024)?,
        sha256: optional(object, "sha256", |value| {
            let text = value.as_str()?;
            PATTERNS.sha256.is_match(text).then(|| text.to_owned())
        })?,
        args: arguments(object)?,
        env: variables(object)?,
    })
}

fn agent(value: &Value) -> Option<Agent> {
    let object = value.as_object()?;
    let distribution = object.get("distribution")?.as_object()?;
    let binaries = |value: &Value| {
        let targets = value.as_object()?.iter();
        targets
            .map(|(target, value)| Some((target.clone(), binary(value)?)))
            .collect::<Option<IndexMap<_, _>>>()
    };
    let matching = |pattern: &Regex, text: String| pattern.is_match(&text).then_some(text);
    Some(Agent {
        id: matching(&PATTERNS.id, string(object.get("id")?, 128)?)?,
        name: trimmed(object.get("name")?, 160)?,
        version: matching(&PATTERNS.version, trimmed(object.get("version")?, 128)?)?,
        description: string(object.get("description")?, 1_024)?,
        authors: optional(object, "authors", |value| list(value, 16, 256))?.unwrap_or_default(),
        license: optional(object, "license", |value| string(value, 128))?,
        website: optional(object, "website", https)?,
        repository: optional(object, "repository", https)?,
        icon: optional(object, "icon", https)?,
        binary: optional(distribution, "binary", binaries)?.unwrap_or_default(),
        npx: optional(distribution, "npx", |value| package(value, &PATTERNS.npx))?,
        uvx: optional(distribution, "uvx", |value| package(value, &PATTERNS.uvx))?,
    })
}

fn shape(message: &str, key: &str) -> Unreadable {
    Unreadable::Shape(format!("{message}\n  at [\"{key}\"]"))
}

/// The index in `text`, without the entries that do not hold.
pub fn decode(text: &str) -> Result<Index, Unreadable> {
    let value: Value = serde_json::from_str(text).map_err(|_| Unreadable::Json)?;
    let Some(object) = value.as_object() else {
        return Err(Unreadable::Shape("Expected object".to_owned()));
    };
    let version = object
        .get("version")
        .ok_or_else(|| shape("Missing key", "version"))?
        .as_str()
        .ok_or_else(|| shape("Expected string", "version"))?;
    if !PATTERNS.version.is_match(js::trim(version)) {
        return Err(shape(
            &format!("Expected a string matching the RegExp {VERSION}"),
            "version",
        ));
    }
    if !fits(js::trim(version), 128) {
        return Err(shape(
            "Expected a value with a length of at most 128",
            "version",
        ));
    }
    let agents = object
        .get("agents")
        .ok_or_else(|| shape("Missing key", "agents"))?
        .as_array()
        .ok_or_else(|| shape("Expected array", "agents"))?;
    if agents.len() > MAX_AGENTS {
        return Err(shape(
            "Expected a value with a length of at most 512",
            "agents",
        ));
    }
    let held: Vec<Agent> = agents.iter().filter_map(agent).collect();
    if held.len() < agents.len() {
        let discarded = agents.len() - held.len();
        tracing::warn!(discarded, "ignored invalid ACP Registry entries");
    }
    Ok(Index { agents: held })
}

/// How an agent can be installed, in the order upstream tries them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Binary,
    Npx,
    Uvx,
}

impl Kind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::Npx => "npx",
            Self::Uvx => "uvx",
        }
    }

    /// What installs a package of this kind.
    #[must_use]
    pub fn manager(self) -> Option<&'static str> {
        match self {
            Self::Binary => None,
            Self::Npx => Some("npm"),
            Self::Uvx => Some("uv"),
        }
    }
}

/// The one download of an agent that this computer takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Distribution<'a> {
    Binary(&'a Binary),
    Npx(&'a Package),
    Uvx(&'a Package),
}

impl<'a> Distribution<'a> {
    #[must_use]
    pub fn kind(&self) -> Kind {
        match self {
            Self::Binary(_) => Kind::Binary,
            Self::Npx(_) => Kind::Npx,
            Self::Uvx(_) => Kind::Uvx,
        }
    }

    #[must_use]
    pub fn args(&self) -> &'a [String] {
        match self {
            Self::Binary(binary) => &binary.args,
            Self::Npx(package) | Self::Uvx(package) => &package.args,
        }
    }

    #[must_use]
    pub fn env(&self) -> &'a Vars {
        match self {
            Self::Binary(binary) => &binary.env,
            Self::Npx(package) | Self::Uvx(package) => &package.env,
        }
    }
}

/// This computer as the index names it, such as `linux-x86_64`.
#[must_use]
pub fn platform() -> Option<String> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        "x86_64" => "x86_64",
        _ => return None,
    };
    let musl = os == "linux" && !has_glibc();
    Some(format!("{os}-{arch}{}", if musl { "-musl" } else { "" }))
}

fn has_glibc() -> bool {
    ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1"]
        .iter()
        .any(|loader| std::path::Path::new(loader).exists())
}

/// The download of `agent` for `platform`: of the kind asked for, else the
/// first it has. `own_command` lets a musl system take the glibc build, as the
/// program inside is not run then.
#[must_use]
pub fn distribution<'a>(
    agent: &'a Agent,
    only: Option<Kind>,
    platform: Option<&str>,
    own_command: bool,
) -> Option<Distribution<'a>> {
    let binary = platform.and_then(|platform| {
        let mut targets = vec![platform.to_owned()];
        // Windows 11 ARM runs x86_64 programs where there is no build of its own.
        if platform == "windows-aarch64" {
            targets.push("windows-x86_64".to_owned());
        }
        targets.iter().find_map(|target| {
            let other = own_command.then(|| target.replacen("-musl", "", 1));
            agent
                .binary
                .get(target)
                .or_else(|| agent.binary.get(&other?))
        })
    });
    [Kind::Binary, Kind::Npx, Kind::Uvx]
        .into_iter()
        .filter(|kind| only.is_none_or(|only| only == *kind))
        .find_map(|kind| match kind {
            Kind::Binary => binary.map(Distribution::Binary),
            Kind::Npx => agent.npx.as_ref().map(Distribution::Npx),
            Kind::Uvx => agent.uvx.as_ref().map(Distribution::Uvx),
        })
}

/// JavaScript's order of two strings.
fn compare(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// How well an agent answers a query: the lower the better.
fn rank(agent: &Agent, query: &str) -> Option<u8> {
    let normalized = js::trim(query).to_lowercase();
    if normalized.is_empty() {
        return Some(100);
    }
    let id = agent.id.to_lowercase();
    let name = agent.name.to_lowercase();
    let authors = agent.authors.join(" ").to_lowercase();
    let description = agent.description.to_lowercase();
    let terms: Vec<&str> = normalized.split_whitespace().collect();
    if id == normalized || name == normalized {
        return Some(0);
    }
    if id.starts_with(&normalized) || name.starts_with(&normalized) {
        return Some(10);
    }
    let both = format!("{id} {name}");
    let tokens: Vec<&str> = both
        .split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit())
        .filter(|token| !token.is_empty())
        .collect();
    let all = |holds: &dyn Fn(&str) -> bool| terms.iter().all(|term| holds(term));
    if all(&|term| tokens.iter().any(|token| token.starts_with(term))) {
        return Some(20);
    }
    if all(&|term| id.contains(term) || name.contains(term)) {
        return Some(30);
    }
    if all(&|term| authors.contains(term)) {
        return Some(40);
    }
    let everything = format!("{id} {name} {authors} {description}");
    all(&|term| everything.contains(term)).then_some(50)
}

/// The agents that answer `query` and can be installed here, the best first.
/// `has` says whether a package manager is on the `PATH`.
pub fn search<'a>(
    index: &'a Index,
    query: &str,
    limit: usize,
    platform: Option<&str>,
    mut has: impl FnMut(&str) -> bool,
) -> Vec<(&'a Agent, Distribution<'a>)> {
    let mut known: IndexMap<&str, bool> = IndexMap::new();
    let mut ranked: Vec<_> = index
        .agents
        .iter()
        .filter_map(|agent| {
            let distribution = distribution(agent, None, platform, false)?;
            let rank = rank(agent, query)?;
            if let Some(manager) = distribution.kind().manager()
                && !*known.entry(manager).or_insert_with(|| has(manager))
            {
                return None;
            }
            Some((rank, agent.name.to_lowercase(), agent, distribution))
        })
        .collect();
    ranked.sort_by(|left, right| {
        (left.0.cmp(&right.0))
            .then_with(|| compare(&left.1, &right.1))
            .then_with(|| compare(&left.2.id, &right.2.id))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, _, agent, distribution)| (agent, distribution))
        .collect()
}
