//! A Forgejo commit's statuses as checks, and which of them the branch's
//! protection asks for (`forgejoChecks`, `markRequiredForgejoChecks`).

use std::collections::{BTreeSet, HashSet};

use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;
use url::Url;

/// `forgejoCheckStatus`: only `pending` and states we do not know may hold a
/// watch open.
fn status(state: &str) -> &'static str {
    match state {
        "success" => "success",
        "failure" | "error" => "failure",
        "skipped" => "skipped",
        "warning" => "neutral",
        _ => "pending",
    }
}

fn newer_or_equal(candidate: &str, kept: &str) -> bool {
    match (DateTimeUtc::parse(candidate), DateTimeUtc::parse(kept)) {
        (Some(candidate), Some(kept)) => candidate.millis() >= kept.millis(),
        _ => candidate >= kept,
    }
}

struct Seen<'a> {
    name: &'a str,
    at: &'a str,
    sequence: Option<u64>,
    check: Value,
}

/// The newest status of each name, failures first.
pub(crate) fn checks(statuses: &[Value], pull_request_url: &str) -> Vec<Value> {
    let base = Url::parse(pull_request_url).ok();
    let mut newest: Vec<Seen<'_>> = Vec::new();
    for raw in statuses {
        let name = raw["context"].as_str().filter(|name| !name.is_empty());
        let name = name.unwrap_or("check");
        let target = raw["target_url"].as_str().filter(|url| !url.is_empty());
        let url = target.and_then(|target| match &base {
            Some(base) => base.join(target).ok(),
            None => Url::parse(target).ok(),
        });
        let description = raw["description"].as_str().filter(|text| !text.is_empty());
        let entry = Seen {
            name,
            at: raw["updated_at"].as_str().unwrap_or_default(),
            sequence: raw["id"].as_u64(),
            check: json!({
                "name": name,
                "description": description,
                "url": url.map(String::from),
                "status": status(raw["status"].as_str().unwrap_or_default()),
            }),
        };
        match newest.iter_mut().find(|kept| kept.name == name) {
            None => newest.push(entry),
            Some(kept) => {
                if !newer_or_equal(entry.at, kept.at) {
                    continue;
                }
                // A host with one-second timestamps dates two statuses alike.
                if let (Some(sequence), Some(held)) = (entry.sequence, kept.sequence)
                    && sequence < held
                    && newer_or_equal(kept.at, entry.at)
                {
                    continue;
                }
                *kept = entry;
            }
        }
    }
    let mut checks: Vec<Value> = newest.into_iter().map(|seen| seen.check).collect();
    checks.sort_by_key(|check| check["status"] != "failure");
    checks
}

#[derive(Debug)]
enum Node {
    Literal(char),
    Any,
    Class {
        members: BTreeSet<char>,
        range: Option<(char, char)>,
        negated: bool,
    },
    Star,
    Alternatives(Vec<Vec<Node>>),
}

enum Glob {
    Compiled(Vec<Node>),
    /// One Forgejo itself skips.
    Invalid,
    /// One this cannot evaluate as Forgejo does.
    Unsupported,
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    supported: bool,
    nested: bool,
}

impl Parser {
    fn next(&mut self) -> Option<char> {
        let next = self.chars.get(self.at).copied();
        self.at += 1;
        next
    }

    fn class(&mut self) -> Option<Node> {
        let negated = self.chars.get(self.at) == Some(&'!');
        if negated {
            self.at += 1;
        }
        if self.chars.get(self.at + 1) == Some(&'-') {
            let low = *self.chars.get(self.at)?;
            let high = *self.chars.get(self.at + 2)?;
            if self.chars.get(self.at + 3) != Some(&']') || high < low {
                return None;
            }
            self.at += 4;
            return Some(Node::Class {
                members: BTreeSet::new(),
                range: Some((low, high)),
                negated,
            });
        }
        let mut members = BTreeSet::new();
        loop {
            let mut next = self.next();
            if next == Some('\\') {
                next = self.next();
            } else if next == Some(']') {
                break;
            }
            members.insert(next?);
        }
        (!members.is_empty()).then_some(Node::Class {
            members,
            range: None,
            negated,
        })
    }

    fn sequence(&mut self, in_braces: bool) -> Option<Vec<Node>> {
        let mut nodes = Vec::new();
        while let Some(&next) = self.chars.get(self.at) {
            if in_braces && (next == ',' || next == '}') {
                break;
            }
            self.at += 1;
            match next {
                '*' => nodes.push(Node::Star),
                '?' => nodes.push(Node::Any),
                '[' => nodes.push(self.class()?),
                '{' => {
                    if in_braces {
                        self.nested = true;
                        return None;
                    }
                    let mut options = Vec::new();
                    loop {
                        let option = self.sequence(true)?;
                        // gobwas v0.2.3 mismatches these.
                        if option.is_empty() || option.iter().any(|n| matches!(n, Node::Star)) {
                            self.supported = false;
                        }
                        options.push(option);
                        // Braces still open at the end are closed there.
                        if self.next() != Some(',') {
                            break;
                        }
                    }
                    nodes.push(Node::Alternatives(options));
                }
                '\\' => {
                    if let Some(escaped) = self.next() {
                        nodes.push(Node::Literal(escaped));
                    }
                }
                other => nodes.push(Node::Literal(other)),
            }
        }
        Some(nodes)
    }
}

fn parse(glob: &str) -> Glob {
    let mut parser = Parser {
        chars: glob.chars().collect(),
        at: 0,
        supported: true,
        nested: false,
    };
    let nodes = parser.sequence(false);
    if parser.nested {
        return Glob::Unsupported;
    }
    match nodes {
        None => Glob::Invalid,
        Some(_) if !parser.supported => Glob::Unsupported,
        Some(nodes) => Glob::Compiled(nodes),
    }
}

/// Where in `name` a match of `nodes` can end, from each place in `from`. A set
/// of places rather than backtracking, so many `*` cannot stall the server.
fn ends(nodes: &[Node], name: &[char], from: BTreeSet<usize>) -> BTreeSet<usize> {
    nodes.iter().fold(from, |from, node| {
        let one = |fits: &dyn Fn(char) -> bool| {
            let at = from.iter().copied();
            at.filter(|at| name.get(*at).is_some_and(|c| fits(*c)))
                .map(|at| at + 1)
                .collect()
        };
        match node {
            Node::Literal(wanted) => one(&|c| c == *wanted),
            Node::Any => one(&|_| true),
            Node::Class {
                members,
                range,
                negated,
            } => one(&|c| {
                let held = match range {
                    Some((low, high)) => (*low..=*high).contains(&c),
                    None => members.contains(&c),
                };
                held != *negated
            }),
            Node::Star => match from.first() {
                Some(&first) => (first..=name.len()).collect(),
                None => from,
            },
            Node::Alternatives(options) => options
                .iter()
                .flat_map(|option| ends(option, name, from.clone()))
                .collect(),
        }
    })
}

fn matches(nodes: &[Node], name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    ends(nodes, &name, BTreeSet::from([0])).contains(&name.len())
}

/// `markRequiredForgejoChecks` over a branch's protection.
pub(crate) fn mark_required(checks: Vec<Value>, branch: &Value) -> Vec<Value> {
    let contexts = (branch["enable_status_check"] == true)
        .then(|| branch["status_check_contexts"].as_array())
        .flatten();
    let mut said = HashSet::new();
    let patterns: Vec<(&str, Glob)> = contexts
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|pattern| said.insert(*pattern))
        .map(|pattern| (pattern, parse(pattern)))
        .collect();
    let added = |name: &str, description: Option<&str>| {
        let mut check = Map::new();
        check.insert("name".to_owned(), json!(name));
        check.insert("status".to_owned(), json!("pending"));
        check.insert("description".to_owned(), json!(description));
        check.insert("url".to_owned(), Value::Null);
        check
    };
    let unsupported: Vec<Value> = patterns
        .iter()
        .filter(|(_, glob)| matches!(glob, Glob::Unsupported))
        .map(|(pattern, _)| {
            let why = "Required check pattern cannot be evaluated.";
            Value::Object(added(pattern, Some(why)))
        })
        .collect();
    // All that was seen still gates, and a policy we cannot read never passes.
    if !unsupported.is_empty() {
        return checks.into_iter().chain(unsupported).collect();
    }
    let globs: Vec<(&str, &[Node])> = patterns
        .iter()
        .filter_map(|(pattern, glob)| match glob {
            Glob::Compiled(nodes) => Some((*pattern, nodes.as_slice())),
            _ => None,
        })
        .collect();
    let name_of = |check: &Value| check["name"].as_str().unwrap_or_default().to_owned();
    // Forgejo keeps a required pattern that nothing matched pending.
    let missing: Vec<Value> = globs
        .iter()
        .filter(|(pattern, nodes)| {
            !talia_prims::js::trim(pattern).is_empty()
                && !checks.iter().any(|check| matches(nodes, &name_of(check)))
        })
        .map(|(pattern, _)| {
            let mut check = added(pattern, None);
            check.insert("required".to_owned(), json!(true));
            Value::Object(check)
        })
        .collect();
    let marked = checks.into_iter().map(|mut check| {
        let name = name_of(&check);
        if globs.iter().any(|(_, nodes)| matches(nodes, &name)) {
            check["required"] = json!(true);
        }
        check
    });
    marked.chain(missing).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream's cases for the patterns it evaluates.
    #[test]
    fn a_required_pattern_matches_as_forgejo_matches_it() {
        let fits = |pattern: &str, name: &str| match parse(pattern) {
            Glob::Compiled(nodes) => matches(&nodes, name),
            _ => false,
        };
        assert!(fits("ci/*", "ci/build/linux"));
        assert!(fits("*", ""));
        assert!(fits("a?c", "abc") && !fits("a?c", "ac"));
        assert!(fits("v[0-9]", "v7") && !fits("v[!0-9]", "v7"));
        assert!(fits("{lint,test}-x", "test-x") && !fits("{lint,test}-x", "build-x"));
        assert!(fits("a\\*b", "a*b") && !fits("a\\*b", "axb"));
        assert!(fits("a,b}", "a,b}"));
        assert!(matches!(parse("[a"), Glob::Invalid));
        assert!(matches!(parse("{a*,b}"), Glob::Unsupported));
        assert!(matches!(parse("{a,{b}}"), Glob::Unsupported));
        let many = "*a*a*a*a*a*a*a*a*a*a*a*a*b";
        assert!(!fits(many, &"a".repeat(200)));
    }
}
