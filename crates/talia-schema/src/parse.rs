//! The interpreter: `internal/schema/interpreter.ts` and the parsers of
//! `SchemaAST.ts`, for the node kinds upstream's schemas use.

use std::collections::HashSet;

use crate::ast::{Check, CheckKind, Declaration, IndexSignature, Kind, Node, NodeId, TemplatePart};
use crate::check::{self, Verdict};
use crate::issue::{Issue, PathKey};
use crate::transform::{Decoder, Getter, Transform};
use crate::union::CandidateIndex;
use crate::value::{Map, Value};
use crate::{base64, date};

/// How deep recursive schemas may nest. Upstream has no limit of its own and
/// dies of a stack overflow somewhere beyond; this is more than `talia-json`'s
/// parser lets through.
const MAX_DEPTH: usize = 512;

/// The value a node parses to, `None` when it is missing.
pub(crate) type Outcome = Result<Option<Value>, Issue>;

#[derive(Clone, Copy, Default)]
pub(crate) struct Options {
    /// Report every failure rather than the first.
    pub(crate) errors_all: bool,
    /// Refuse excess properties rather than drop them.
    pub(crate) excess_error: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Parser<'a> {
    pub(crate) nodes: &'a [Node],
    pub(crate) options: Options,
    /// Encoding: the input is talia's plain form of a decoded value, so the
    /// declarations accept it in place of an instance.
    pub(crate) encoding: bool,
}

/// The parser at a depth, as transformations see it.
struct At<'a> {
    parser: Parser<'a>,
    depth: usize,
}

impl Decoder for At<'_> {
    fn accepts(&self, node: NodeId, value: &Value) -> bool {
        let parser = Parser {
            options: Options::default(),
            ..self.parser
        };
        parser.parse(node, Some(value.clone()), self.depth).is_ok()
    }
}

/// The failures of one struct or array, ended by the first unless all are
/// asked for.
struct Issues {
    all: bool,
    found: Vec<Issue>,
}

impl Issues {
    fn add(&mut self, key: PathKey, issue: Issue) -> Result<(), Issue> {
        self.found.push(Issue::at(key, issue));
        if self.all {
            Ok(())
        } else {
            Err(Issue::Composite(std::mem::take(&mut self.found)))
        }
    }

    fn finish(self) -> Result<(), Issue> {
        if self.found.is_empty() {
            Ok(())
        } else {
            Err(Issue::Composite(self.found))
        }
    }
}

/// talia's own failure, for a value it will not follow further down.
pub(crate) fn too_deep() -> Issue {
    Issue::InvalidValue {
        expected: None,
        message: Some("Maximum schema depth exceeded".to_owned()),
    }
}

fn invalid_type(node: &Node) -> Issue {
    Issue::InvalidType {
        expected: node.expected.clone(),
        message: node.message.clone(),
    }
}

impl Parser<'_> {
    pub(crate) fn parse(&self, id: NodeId, input: Option<Value>, depth: usize) -> Outcome {
        let node = &self.nodes[id];
        let Some(last) = node.links.len().checked_sub(1) else {
            return self.local(node, input, depth);
        };
        let mut result = self.parse(node.links[last].1, input, depth);
        for i in (0..=last).rev() {
            result = self.transform(node.links[i].0.as_ref(), result, depth);
            if i != 0 {
                result = result.and_then(|value| self.parse(node.links[i - 1].1, value, depth));
            }
        }
        match result {
            Ok(value) => self.local(node, value, depth),
            Err(issue) => Err(Issue::Encoding(Box::new(issue))),
        }
    }

    fn transform(&self, getter: Option<&Getter>, result: Outcome, depth: usize) -> Outcome {
        let Some(getter) = getter else {
            return result;
        };
        if let Transform::Catch { v } = &getter.transform {
            return result.or_else(|_| Ok(v.as_ref().map(|v| v.0.clone())));
        }
        let value = result?;
        if value.is_none() && getter.m == 0 {
            return Ok(None);
        }
        let at = At {
            parser: *self,
            depth,
        };
        getter.transform.apply(&at, value)
    }

    /// The node's own parser and its checks.
    fn local(&self, node: &Node, input: Option<Value>, depth: usize) -> Outcome {
        let kept = (!node.input_checks.is_empty())
            .then(|| input.clone())
            .flatten();
        let output = self.kind(node, input, depth)?;
        if let Some(value) = &output {
            if let Some(input) = &kept {
                self.check(&node.input_checks, input)?;
            }
            self.check(&node.checks, value)?;
        }
        Ok(output)
    }

    fn check(&self, checks: &[Check], value: &Value) -> Result<(), Issue> {
        let mut issues = Vec::new();
        self.collect(checks, value, &mut issues, &mut false);
        if issues.is_empty() {
            Ok(())
        } else {
            Err(Issue::Composite(issues))
        }
    }

    /// `collectIssues`; whether it stopped early.
    fn collect(
        &self,
        checks: &[Check],
        value: &Value,
        issues: &mut Vec<Issue>,
        aborted: &mut bool,
    ) -> bool {
        for check in checks {
            if let CheckKind::Group { of } = &check.kind {
                self.collect(of, value, issues, aborted);
                if !issues.is_empty() && (!self.options.errors_all || *aborted) {
                    return true;
                }
                continue;
            }
            let message = match check::run(&check.kind, value) {
                Verdict::Pass => continue,
                Verdict::Fail => None,
                Verdict::Message(message) => Some(message),
            };
            issues.push(Issue::Filter {
                expected: check.expected.clone(),
                message: check.message.clone(),
                issue: Box::new(Issue::InvalidValue {
                    expected: None,
                    message,
                }),
            });
            *aborted = check.aborted != 0;
            if !self.options.errors_all || *aborted {
                return true;
            }
        }
        false
    }

    fn kind(&self, node: &Node, input: Option<Value>, depth: usize) -> Outcome {
        match &node.kind {
            Kind::Suspend { to } => {
                if depth >= MAX_DEPTH {
                    return Err(too_deep());
                }
                self.parse(*to, input, depth + 1)
            }
            _ => match input {
                None => Ok(None),
                Some(value) => self.present(node, value, depth).map(Some),
            },
        }
    }

    fn present(&self, node: &Node, value: Value, depth: usize) -> Result<Value, Issue> {
        let accept = |accepted: bool, value: Value| {
            if accepted {
                Ok(value)
            } else {
                Err(invalid_type(node))
            }
        };
        match &node.kind {
            Kind::String => accept(matches!(value, Value::String(_)), value),
            Kind::Number => {
                let value = if self.encoding {
                    lift_number(value)
                } else {
                    value
                };
                accept(matches!(value, Value::Number(_)), value)
            }
            Kind::Boolean => accept(matches!(value, Value::Bool(_)), value),
            Kind::Null => accept(value == Value::Null, value),
            Kind::Undefined => accept(value == Value::Undefined, value),
            Kind::Literal { v } => accept(value == v.0, value),
            Kind::Never => accept(false, value),
            Kind::Unknown | Kind::Any => Ok(value),
            Kind::Void => Ok(Value::Undefined),
            Kind::Objects { p, x } => self.objects(node, p, x, value, depth),
            Kind::Arrays { el, r } => self.arrays(node, el, r, value, depth),
            Kind::Union { u, one } => self.union(node, u, *one != 0, value, depth),
            Kind::Template { parts } => self.template(parts, value, depth),
            Kind::Declaration(declaration) => self.declaration(node, declaration, value, depth),
            // Handled by `kind`, which follows it even for a missing value.
            Kind::Suspend { .. } => Ok(value),
        }
    }

    /// The keys an index signature takes.
    fn index_keys(&self, signature: &IndexSignature, entries: &Map, depth: usize) -> Vec<String> {
        entries
            .keys()
            .filter(|key| {
                signature
                    .f
                    .is_none_or(|node| self.matches_key(node, key, depth))
            })
            .cloned()
            .collect()
    }

    fn matches_key(&self, id: NodeId, key: &str, depth: usize) -> bool {
        match &self.nodes[id].kind {
            Kind::Union { u, .. } => u.iter().any(|member| self.matches_key(*member, key, depth)),
            _ => self.parse(id, Some(Value::text(key)), depth).is_ok(),
        }
    }

    fn objects(
        &self,
        node: &Node,
        properties: &[(String, NodeId)],
        signatures: &[IndexSignature],
        value: Value,
        depth: usize,
    ) -> Result<Value, Issue> {
        if properties.is_empty() && signatures.is_empty() {
            return match value {
                Value::Null | Value::Undefined => Err(invalid_type(node)),
                other => Ok(other),
            };
        }
        let Value::Object(mut entries) = value else {
            return Err(invalid_type(node));
        };
        let mut issues = Issues {
            all: self.options.errors_all,
            found: Vec::new(),
        };
        let declared: HashSet<&str> = if signatures.is_empty() && !self.options.excess_error {
            HashSet::new()
        } else {
            properties.iter().map(|(name, _)| name.as_str()).collect()
        };
        let mut index_keys = Vec::new();
        if self.options.excess_error {
            index_keys = signatures
                .iter()
                .map(|signature| self.index_keys(signature, &entries, depth))
                .collect();
            let covered: HashSet<&String> = index_keys.iter().flatten().collect();
            for key in entries.keys() {
                if !declared.contains(key.as_str()) && !covered.contains(key) {
                    issues.add(PathKey::Key(key.clone()), Issue::UnexpectedKey)?;
                }
            }
        }
        let mut out = Map::new();
        for (name, member) in properties {
            // Index signatures read the input again; without them, move.
            let found = if signatures.is_empty() {
                entries.swap_remove(name)
            } else {
                entries.get(name).cloned()
            };
            match self.parse(*member, found, depth) {
                Ok(Some(value)) => {
                    out.insert(name.clone(), value);
                }
                Ok(None) => {
                    if let Some(value) = self.unwritten(*member, depth) {
                        out.insert(name.clone(), value);
                        continue;
                    }
                    let member = &self.nodes[*member];
                    if member.optional == 0 {
                        let missing = Issue::MissingKey {
                            message: member.missing_message.clone(),
                        };
                        issues.add(PathKey::Key(name.clone()), missing)?;
                    }
                }
                Err(issue) => issues.add(PathKey::Key(name.clone()), issue)?,
            }
        }
        for (i, signature) in signatures.iter().enumerate() {
            let keys = match index_keys.get(i) {
                Some(keys) => keys.clone(),
                None => self.index_keys(signature, &entries, depth),
            };
            for key in keys {
                let renamed = match signature.k {
                    None => Some(key.clone()),
                    Some(node) => match self.parse(node, Some(Value::text(&key)), depth) {
                        Ok(Some(Value::String(renamed))) => Some(renamed),
                        Ok(_) => None,
                        Err(issue) => {
                            issues.add(PathKey::Key(key), issue)?;
                            continue;
                        }
                    },
                };
                match self.parse(signature.v, entries.get(&key).cloned(), depth) {
                    Ok(value) => {
                        if let (Some(renamed), Some(value)) = (renamed, value) {
                            let taken = !properties.is_empty()
                                && (declared.contains(key.as_str())
                                    || declared.contains(renamed.as_str()));
                            if !taken {
                                out.insert(renamed, value);
                            }
                        }
                    }
                    Err(issue) => issues.add(PathKey::Key(key), issue)?,
                }
            }
        }
        issues.finish()?;
        Ok(Value::object(out))
    }

    /// Encoding, a required property that may be `undefined` is one the plain
    /// form leaves out.
    fn unwritten(&self, member: NodeId, depth: usize) -> Option<Value> {
        if !self.encoding || self.nodes[member].optional != 0 {
            return None;
        }
        self.parse(member, Some(Value::Undefined), depth)
            .ok()
            .flatten()
    }

    fn arrays(
        &self,
        node: &Node,
        elements: &[NodeId],
        rest: &[NodeId],
        value: Value,
        depth: usize,
    ) -> Result<Value, Issue> {
        let Value::Array(items) = value else {
            return Err(invalid_type(node));
        };
        let length = items.len();
        let tail = rest.len().saturating_sub(1);
        let end = if rest.is_empty() {
            elements.len()
        } else {
            length.max(elements.len() + tail)
        };
        let threshold = elements.len().max(length.saturating_sub(tail));
        let mut issues = Issues {
            all: self.options.errors_all,
            found: Vec::new(),
        };
        let mut out = Vec::with_capacity(end.min(length));
        let mut items = items.into_iter();
        for i in 0..end {
            let member = if i < elements.len() {
                elements[i]
            } else if i >= threshold {
                rest[i - threshold + 1]
            } else {
                rest[0]
            };
            match self.parse(member, items.next(), depth) {
                Ok(Some(value)) => {
                    out.resize(i, Value::Undefined);
                    out.push(value);
                }
                Ok(None) => {
                    let member = &self.nodes[member];
                    if member.optional == 0 {
                        let missing = Issue::MissingKey {
                            message: member.missing_message.clone(),
                        };
                        issues.add(PathKey::Index(i), missing)?;
                    }
                }
                Err(issue) => issues.add(PathKey::Index(i), issue)?,
            }
        }
        if rest.is_empty() {
            for i in elements.len()..length {
                issues.add(PathKey::Index(i), Issue::UnexpectedKey)?;
            }
        }
        issues.finish()?;
        Ok(Value::Array(out))
    }

    fn union(
        &self,
        node: &Node,
        members: &[NodeId],
        one_of: bool,
        value: Value,
        depth: usize,
    ) -> Result<Value, Issue> {
        let index = node
            .candidates
            .get_or_init(|| CandidateIndex::new(self.nodes, members));
        let mut value = value;
        let mut candidates = index.select(&value);
        // Encoding `number | null`, the text of a non-finite number has to
        // become the number again before a member is chosen.
        if candidates.is_empty() && self.encoding {
            value = lift_number(value);
            candidates = index.select(&value);
        }
        let any_of = |issues| Issue::AnyOf {
            issues,
            expected: node.expected.clone(),
            message: node.message.clone(),
        };
        let mut issues = Vec::new();
        let mut matched = None;
        let mut input = Some(value);
        let count = candidates.len();
        for (n, position) in candidates.into_iter().enumerate() {
            // The last candidate takes the input; earlier ones a copy.
            let value = if n + 1 == count {
                input.take()
            } else {
                input.clone()
            };
            match self.parse(members[position], value, depth) {
                Ok(value) => {
                    let value = value.unwrap_or(Value::Undefined);
                    if !one_of {
                        return Ok(value);
                    }
                    if matched.replace(value).is_some() {
                        return Err(Issue::OneOf {
                            message: node.message.clone(),
                        });
                    }
                }
                Err(issue) => issues.push(issue),
            }
        }
        matched.ok_or_else(|| any_of(issues))
    }

    fn template(&self, parts: &[TemplatePart], value: Value, depth: usize) -> Result<Value, Issue> {
        let failed = |issue| Issue::Composite(vec![Issue::Encoding(Box::new(issue))]);
        let Value::String(text) = value else {
            return Err(failed(Issue::InvalidType {
                expected: "string".to_owned(),
                message: None,
            }));
        };
        if self.segments(parts, &text, depth) {
            Ok(Value::String(text))
        } else {
            Err(failed(Issue::InvalidValue {
                expected: Some("a string matching template literal parts".to_owned()),
                message: None,
            }))
        }
    }

    /// Whether the text splits into the template's parts.
    fn segments(&self, parts: &[TemplatePart], text: &str, depth: usize) -> bool {
        let fits = |node: NodeId, piece: &str| self.matches_key(node, piece, depth);
        match parts {
            [] => text.is_empty(),
            [TemplatePart::Literal { l }, others @ ..] => text
                .strip_prefix(l.as_str())
                .is_some_and(|rest| self.segments(others, rest, depth)),
            [TemplatePart::Node { n }] => fits(*n, text),
            [TemplatePart::Node { n }, others @ ..] => (0..=text.len())
                .rev()
                .filter(|&end| text.is_char_boundary(end))
                .any(|end| self.segments(others, &text[end..], depth) && fits(*n, &text[..end])),
        }
    }

    fn declaration(
        &self,
        node: &Node,
        declaration: &Declaration,
        value: Value,
        depth: usize,
    ) -> Result<Value, Issue> {
        let value = if self.encoding {
            lift(declaration, value)
        } else {
            value
        };
        let inner = |parameters: &[NodeId], value: Value| match parameters.first() {
            Some(&member) => self
                .parse(member, Some(value), depth)
                .map(|value| value.unwrap_or(Value::Undefined)),
            None => Ok(value),
        };
        let at_value =
            |issue| Issue::Composite(vec![Issue::at(PathKey::Key("value".into()), issue)]);
        let accepted = match declaration {
            Declaration::Class { .. } => matches!(value, Value::Object(_)),
            Declaration::Json => check::is_json(&value),
            Declaration::Option { tp } => {
                return match value {
                    Value::Option(None) => Ok(Value::Option(None)),
                    Value::Option(Some(some)) => inner(tp, *some)
                        .map(|some| Value::Option(Some(Box::new(some))))
                        .map_err(at_value),
                    _ => Err(invalid_type(node)),
                };
            }
            Declaration::Redacted { tp } => {
                return match value {
                    Value::Redacted(secret) => inner(tp, *secret)
                        .map(|secret| Value::Redacted(Box::new(secret)))
                        // The secret must not show in the error.
                        .map_err(|_| {
                            at_value(Issue::InvalidValue {
                                expected: None,
                                message: None,
                            })
                        }),
                    _ => Err(invalid_type(node)),
                };
            }
            Declaration::DateTime => matches!(value, Value::DateTime(_)),
            Declaration::Duration => matches!(value, Value::Duration(_)),
            Declaration::Bytes => matches!(value, Value::Bytes(_)),
            Declaration::UnknownMember => matches!(value, Value::UnknownMember(_)),
            Declaration::Anything => true,
        };
        if accepted {
            Ok(value)
        } else {
            Err(invalid_type(node))
        }
    }
}

/// The number a non-finite number's plain form stands for.
fn lift_number(value: Value) -> Value {
    match value.as_str() {
        Some("NaN") => Value::Number(f64::NAN),
        Some("Infinity") => Value::Number(f64::INFINITY),
        Some("-Infinity") => Value::Number(f64::NEG_INFINITY),
        _ => value,
    }
}

/// The instance talia's plain form of a decoded value stands for; the value
/// itself when it stands for none.
fn lift(declaration: &Declaration, value: Value) -> Value {
    match (declaration, value) {
        (Declaration::Option { .. }, value @ Value::Object(_)) => {
            match value.get("_tag").as_str() {
                Some("None") => Value::Option(None),
                Some("Some") => Value::Option(Some(Box::new(value.get("value").clone()))),
                _ => value,
            }
        }
        (Declaration::Redacted { .. }, value @ Value::Redacted(_)) => value,
        (Declaration::Redacted { .. }, value) => Value::Redacted(Box::new(value)),
        (Declaration::DateTime, Value::String(text)) => {
            date::date_time_from_string(&text).map_or(Value::String(text), Value::DateTime)
        }
        (Declaration::Duration, value) => match lift_number(value) {
            Value::Number(millis) => Value::Duration(millis),
            other => other,
        },
        (Declaration::Bytes, Value::String(text)) => {
            base64::decode(&text).map_or(Value::String(text), Value::Bytes)
        }
        (_, value) => value,
    }
}
