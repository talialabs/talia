//! The hosts the person's `ssh` settings name, to suggest (upstream's `packages/ssh/src/
//! config.ts`): the names of `~/.ssh/config` and of what it includes, and those of
//! `known_hosts` that none of them covers. Only read; `ssh` itself decides what a name means.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use talia_prims::collate::locale_compare;

/// Where a suggestion comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    Config,
    Known,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub alias: String,
    pub hostname: String,
    pub port: Option<u16>,
    pub from: From,
}

/// The arguments of one line, or none when its quoting is broken.
fn line(text: &str) -> Option<(String, Option<Vec<String>>)> {
    let text = text.trim_end_matches([' ', '\t', '\r', '\x0c']);
    let text = text.trim_start_matches([' ', '\t', '\r']);
    let word = text.find([' ', '\t', '\r', '=']).unwrap_or(text.len());
    if word == 0 {
        return None;
    }
    let directive = text[..word].to_lowercase();
    let rest = text[word..].trim_start_matches([' ', '\t', '\r']);
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let rest = rest.trim_start_matches([' ', '\t', '\r']);
    let mut args = Vec::new();
    let mut token: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        let escaped = next
            .filter(|next| matches!(next, '"' | '\'' | '\\') || (quote.is_none() && *next == ' '));
        if c == '\\'
            && let Some(escaped) = escaped
        {
            token.get_or_insert_default().push(escaped);
            chars.next();
        } else if let Some(open) = quote {
            if c == open {
                quote = None;
            } else {
                token.get_or_insert_default().push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            token.get_or_insert_default();
        } else if c == ' ' || c == '\t' {
            args.extend(token.take());
        } else if c == '#' && token.is_none() {
            break;
        } else {
            token.get_or_insert_default().push(c);
        }
    }
    if quote.is_some() {
        return Some((directive, None));
    }
    args.extend(token);
    Some((directive, Some(args)))
}

/// `*` and `?` over UTF-8 bytes, as OpenSSH matches them.
fn glob(pattern: &[u8], value: &[u8]) -> bool {
    let (mut at, mut against) = (0, 0);
    let mut back: Option<(usize, usize)> = None;
    while against < value.len() {
        match pattern.get(at) {
            Some(b'*') => {
                back = Some((at, against));
                at += 1;
            }
            Some(&byte) if byte == b'?' || byte == value[against] => {
                at += 1;
                against += 1;
            }
            _ => {
                let Some((star, from)) = back else {
                    return false;
                };
                back = Some((star, from + 1));
                at = star + 1;
                against = from + 1;
            }
        }
    }
    pattern[at..].iter().all(|byte| *byte == b'*')
}

fn is_pattern(value: &str) -> bool {
    value.contains(['*', '?']) || value.starts_with('!')
}

fn has_wildcard(value: &str) -> bool {
    value.contains(['*', '?'])
}

fn matches_host(alias: &str, patterns: &[String]) -> bool {
    let mut matched = false;
    for pattern in patterns {
        let negated = pattern.strip_prefix('!');
        let pattern = negated.unwrap_or(pattern);
        let matches = pattern == "*"
            || if is_pattern(pattern) {
                glob(pattern.as_bytes(), alias.as_bytes())
            } else {
                pattern == alias
            };
        if !matches {
            continue;
        }
        if negated.is_some() {
            return false;
        }
        matched = true;
    }
    matched
}

/// The hosts of a block; none when it cannot be told.
type Condition = Option<Vec<String>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sets {
    Hostname,
    Port,
    /// An Include that could not be followed may set anything.
    Anything,
}

struct Rule {
    conditions: Vec<Condition>,
    sets: Sets,
    value: Option<String>,
}

/// What a rule says for a name. None: nothing does. Some(None): it cannot be told.
fn configured<'a>(alias: &str, sets: Sets, rules: &'a [Rule]) -> Option<Option<&'a str>> {
    for rule in rules {
        let applies = rule.sets == Sets::Anything || rule.sets == sets;
        let elsewhere = rule
            .conditions
            .iter()
            .flatten()
            .any(|patterns| !matches_host(alias, patterns));
        if !applies || elsewhere {
            continue;
        }
        // SSH takes the first value: one that cannot be told hides the ones after it.
        if rule.conditions.iter().any(Option::is_none) {
            return Some(None);
        }
        return Some(rule.value.as_deref());
    }
    None
}

#[derive(Default)]
struct Config {
    visited: HashSet<PathBuf>,
    aliases: Vec<String>,
    rules: Vec<Rule>,
}

/// `path.resolve`: without `.` and `..`, links as they are.
fn plain(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The files a pattern of an Include names, in OpenSSH's order.
fn expand(pattern: &str) -> Vec<String> {
    if !has_wildcard(pattern) {
        return vec![pattern.to_owned()];
    }
    let (folder, name) = pattern.rsplit_once('/').unwrap_or((".", pattern));
    let folder = if folder.is_empty() { "/" } else { folder };
    let mut found = Vec::new();
    for folder in expand(folder) {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(entry) = entry.file_name().into_string() else {
                continue;
            };
            let hidden = entry.starts_with('.') && !name.starts_with('.');
            if !hidden && glob(name.as_bytes(), entry.as_bytes()) {
                found.push(format!("{}/{entry}", folder.trim_end_matches('/')));
            }
        }
    }
    found.sort();
    found
}

impl Config {
    /// Reads one file and what it includes. What cannot be read says nothing, but that a rule
    /// may be in it.
    fn read(&mut self, file: &Path, home: &str, inherited: &[Condition]) {
        let unknown = |rules: &mut Vec<Rule>, conditions: Vec<Condition>| {
            rules.push(Rule {
                conditions,
                sets: Sets::Anything,
                value: None,
            });
        };
        let file = plain(file);
        if self.visited.contains(&file) {
            // Each file is read once, and never under another Include's conditions.
            unknown(&mut self.rules, inherited.to_vec());
            return;
        }
        let raw = match std::fs::metadata(&file) {
            Ok(about) if about.is_dir() => return,
            // Nothing is waited for: a pipe would never end.
            Ok(about) if about.is_file() => std::fs::read(&file),
            Ok(_) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => Err(error),
        };
        self.visited.insert(file);
        let Ok(raw) = raw else {
            unknown(&mut self.rules, inherited.to_vec());
            return;
        };
        let raw = String::from_utf8_lossy(&raw);
        let mut condition: Condition = Some(vec!["*".to_owned()]);
        for text in raw.split('\n') {
            let Some((directive, args)) = line(text) else {
                continue;
            };
            let mut conditions = inherited.to_vec();
            conditions.push(condition.clone());
            let only = args.as_deref().and_then(|args| match args {
                [only] => Some(only.as_str()),
                _ => None,
            });
            match directive.as_str() {
                "host" => {
                    for alias in args.iter().flatten() {
                        let new = !alias.is_empty() && !is_pattern(alias);
                        if new && !self.aliases.contains(alias) {
                            self.aliases.push(alias.clone());
                        }
                    }
                    condition = args;
                }
                "match" => condition = None,
                "hostname" => self.rules.push(Rule {
                    conditions,
                    sets: Sets::Hostname,
                    value: only.map(str::to_owned),
                }),
                "port" => {
                    let port = only.and_then(|port| port.parse::<u16>().ok());
                    let port = port.filter(|port| *port > 0);
                    self.rules.push(Rule {
                        conditions,
                        sets: Sets::Port,
                        value: port.map(|port| port.to_string()),
                    });
                }
                "include" => {
                    let Some(patterns) = args else {
                        unknown(&mut self.rules, conditions);
                        continue;
                    };
                    for pattern in patterns {
                        let tilde = pattern.strip_prefix('~');
                        let own =
                            tilde.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
                        if pattern.contains('%')
                            || pattern.contains("${")
                            || pattern.contains('[')
                            || (tilde.is_some() && !own)
                        {
                            unknown(&mut self.rules, conditions.clone());
                            continue;
                        }
                        let pattern = match tilde {
                            Some(rest) => format!("{home}{rest}"),
                            None if pattern.starts_with('/') => pattern,
                            None => format!("{home}/.ssh/{pattern}"),
                        };
                        for included in expand(&pattern) {
                            self.read(Path::new(&included), home, &conditions);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// The names of `known_hosts` that are written in clear, without patterns.
#[must_use]
pub fn parse_known_hosts(raw: &str) -> Vec<(String, Option<u16>)> {
    let mut hosts = BTreeSet::new();
    for text in raw.split('\n') {
        let text = text.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        let text = text
            .strip_prefix("@cert-authority")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map_or(text, str::trim_start);
        let field = text.split_whitespace().next().unwrap_or("");
        if field.is_empty() || field.starts_with('|') || field.starts_with('@') {
            continue;
        }
        for raw in field.split(',') {
            let Some((host, port)) = known(raw.trim()) else {
                continue;
            };
            let host = host.trim();
            if !host.is_empty() && !is_pattern(host) {
                hosts.insert((host.to_owned(), port));
            }
        }
    }
    let mut hosts: Vec<_> = hosts.into_iter().collect();
    hosts.sort_by(|left, right| locale_compare(&left.0, &right.0).then(left.1.cmp(&right.1)));
    hosts
}

/// `host`, `[host]:port` or an address of the sixth version.
fn known(raw: &str) -> Option<(&str, Option<u16>)> {
    if let Some((inside, port)) = super::bracketed(raw)
        && let Some(port) = port
        && !inside.contains('[')
    {
        let port = port.parse::<u16>().ok().filter(|port| *port > 0)?;
        return Some((inside, Some(port)));
    }
    match (raw.find(':'), raw.rfind(':')) {
        (Some(first), Some(last)) if first == last => Some((&raw[..last], None)),
        _ => Some((raw, None)),
    }
}

/// The hosts to suggest, from the `.ssh` folder of `home`.
#[must_use]
pub fn discover(home: &Path) -> Vec<Found> {
    let Some(home) = home.to_str().filter(|home| !home.trim().is_empty()) else {
        return Vec::new();
    };
    let folder = Path::new(home).join(".ssh");
    let mut config = Config::default();
    config.read(&folder.join("config"), home, &[]);
    let known = std::fs::read(folder.join("known_hosts")).unwrap_or_default();
    let known = parse_known_hosts(&String::from_utf8_lossy(&known));

    let mut found = Vec::new();
    let mut names = HashSet::new();
    let mut destinations = HashSet::new();
    for alias in &config.aliases {
        let hostname = configured(alias, Sets::Hostname, &config.rules)
            .flatten()
            .filter(|name| {
                let tokens = name.split('%').skip(1).any(|after| !after.starts_with('h'));
                !tokens && !name.contains('$')
            })
            .map(|name| name.replace("%h", alias));
        // "*" when the port cannot be told: the name then covers every known port.
        let port = match configured(alias, Sets::Port, &config.rules) {
            None => "22",
            Some(port) => port.unwrap_or("*"),
        };
        for name in std::iter::once(alias).chain(hostname.as_ref()) {
            names.insert(name.to_lowercase());
            destinations.insert((name.to_lowercase(), port.to_owned()));
        }
        found.push(Found {
            alias: alias.clone(),
            hostname: hostname.unwrap_or_else(|| alias.clone()),
            port: None,
            from: From::Config,
        });
    }
    for (hostname, port) in known {
        let name = hostname.to_lowercase();
        // One without a port is connected to as `ssh <host>`, where the name's port applies.
        let covered = match port {
            None => names.contains(&name),
            Some(port) => {
                destinations.contains(&(name.clone(), port.to_string()))
                    || destinations.contains(&(name, "*".to_owned()))
            }
        };
        if covered {
            continue;
        }
        found.push(Found {
            alias: hostname.clone(),
            hostname,
            port,
            from: From::Known,
        });
    }
    found.sort_by(|left, right| locale_compare(&left.alias, &right.alias));
    found
}
