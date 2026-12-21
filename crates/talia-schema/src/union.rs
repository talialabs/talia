//! Which members of a union an input can match: `getCandidateIndex` of
//! Effect's `SchemaAST.ts`, for the decoding direction. A member that is left
//! out is neither tried nor reported.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

use indexmap::IndexMap;

use crate::ast::{Declaration, Kind, Node, NodeId};
use crate::js;
use crate::transform::Transform;
use crate::value::Value;

/// Runtime types as `typeof` tells them apart, with `null` and `array`.
const NULL: usize = 0;
const UNDEFINED: usize = 1;
const STRING: usize = 2;
const NUMBER: usize = 3;
const BOOLEAN: usize = 4;
const OBJECT: usize = 5;
const ARRAY: usize = 6;
const TYPES: usize = 7;

/// A literal as a `Map` key.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Bool(bool),
    Number(String),
    String(String),
}

impl Key {
    fn of(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(flag) => Some(Self::Bool(*flag)),
            Value::Number(number) => Some(Self::Number(js::number_to_string(*number))),
            Value::String(text) => Some(Self::String(text.clone())),
            _ => None,
        }
    }
}

type ByType = [Vec<usize>; TYPES];

pub(crate) struct Sentinel {
    by_value: HashMap<Key, BTreeSet<usize>>,
    all: BTreeSet<usize>,
}

pub(crate) enum CandidateIndex {
    Literals(HashMap<Key, Vec<usize>>),
    OneSentinel {
        key: String,
        by_value: HashMap<Key, BTreeSet<usize>>,
    },
    Sentinels {
        sentinels: IndexMap<String, Sentinel>,
        common: Option<usize>,
        otherwise: ByType,
    },
    Types {
        otherwise: ByType,
        literals: HashMap<usize, Key>,
    },
}

/// The node `toCandidate` puts in place of `id`; `None` for `unknown`.
fn candidate(nodes: &[Node], mut id: NodeId) -> Option<NodeId> {
    loop {
        let node = &nodes[id];
        if matches!(node.kind, Kind::Suspend { .. }) {
            return None;
        }
        let Some((_, last)) = node.links.last() else {
            return Some(id);
        };
        let middleware = node.links.iter().any(|(getter, _)| {
            matches!(
                getter.as_ref().map(|g| &g.transform),
                Some(Transform::Catch { .. })
            )
        });
        if middleware {
            return None;
        }
        id = *last;
    }
}

fn candidate_types(nodes: &[Node], id: Option<NodeId>, out: &mut BTreeSet<usize>) {
    let Some(id) = id else {
        out.extend(0..TYPES);
        return;
    };
    match &nodes[id].kind {
        Kind::Null => out.extend([NULL]),
        Kind::Undefined => out.extend([UNDEFINED]),
        Kind::String | Kind::Template { .. } => out.extend([STRING]),
        Kind::Number => out.extend([NUMBER]),
        Kind::Boolean => out.extend([BOOLEAN]),
        Kind::Arrays { .. } => out.extend([ARRAY]),
        Kind::Objects { p, x } => {
            if p.is_empty() && x.is_empty() {
                out.extend([STRING, NUMBER, BOOLEAN, OBJECT, ARRAY]);
            } else {
                out.insert(OBJECT);
            }
        }
        Kind::Literal { v } => match v.0 {
            Value::String(_) => out.extend([STRING]),
            Value::Number(_) => out.extend([NUMBER]),
            Value::Bool(_) => out.extend([BOOLEAN]),
            _ => out.extend([OBJECT]),
        },
        Kind::Union { u, .. } => {
            for member in u {
                candidate_types(nodes, candidate(nodes, *member), out);
            }
        }
        _ => out.extend(0..TYPES),
    }
}

/// The literal a required member of this type always holds.
fn required_literal(nodes: &[Node], id: NodeId) -> Option<Key> {
    let node = &nodes[candidate(nodes, id)?];
    match &node.kind {
        Kind::Literal { v } if node.optional == 0 => Key::of(&v.0),
        _ => None,
    }
}

fn sentinels_of(nodes: &[Node], id: Option<NodeId>) -> Vec<(String, Key)> {
    let Some(id) = id else {
        return Vec::new();
    };
    match &nodes[id].kind {
        Kind::Declaration(Declaration::Class { s }) => s
            .iter()
            .filter_map(|(key, literal)| Some((key.clone(), Key::of(&literal.0)?)))
            .collect(),
        Kind::Objects { p, .. } => p
            .iter()
            .filter_map(|(name, member)| Some((name.clone(), required_literal(nodes, *member)?)))
            .collect(),
        Kind::Arrays { el, .. } => el
            .iter()
            .enumerate()
            .filter_map(|(i, member)| Some((i.to_string(), required_literal(nodes, *member)?)))
            .collect(),
        Kind::Union { u, .. } => {
            let mut members = u
                .iter()
                .map(|member| sentinels_of(nodes, candidate(nodes, *member)));
            let Some(mut shared) = members.next() else {
                return Vec::new();
            };
            for other in members {
                shared.retain(|sentinel| other.contains(sentinel));
            }
            shared
        }
        _ => Vec::new(),
    }
}

/// `input[key]`, when the input has such a property.
fn property<'a>(input: &'a Value, key: &str) -> Option<Cow<'a, Value>> {
    match input {
        Value::Object(entries) => entries.get(key).map(Cow::Borrowed),
        Value::Array(items) => {
            let index: usize = key.parse().ok()?;
            items.get(index).map(Cow::Borrowed)
        }
        Value::Option(option) if key == "_tag" => {
            Some(Cow::Owned(Value::text(if option.is_some() {
                "Some"
            } else {
                "None"
            })))
        }
        _ => None,
    }
}

fn runtime_type(value: &Value) -> usize {
    match value {
        Value::Null => NULL,
        Value::Undefined => UNDEFINED,
        Value::String(_) => STRING,
        Value::Number(_) => NUMBER,
        Value::Bool(_) => BOOLEAN,
        Value::Array(_) => ARRAY,
        _ => OBJECT,
    }
}

impl CandidateIndex {
    pub(crate) fn new(nodes: &[Node], members: &[NodeId]) -> Self {
        let mut sentinels: IndexMap<String, Sentinel> = IndexMap::new();
        let mut discriminated = 0;
        let mut otherwise: ByType = Default::default();
        let mut undiscriminated = false;
        let mut literal_members: HashMap<Key, Vec<usize>> = HashMap::new();
        let mut literals: HashMap<usize, Key> = HashMap::new();
        let mut only_literals = true;
        for (i, member) in members.iter().enumerate() {
            let encoded = candidate(nodes, *member);
            let kind = encoded.map(|id| &nodes[id].kind);
            if matches!(kind, Some(Kind::Never)) {
                continue;
            }
            match kind {
                Some(Kind::Literal { v }) => {
                    if let Some(key) = Key::of(&v.0) {
                        literals.insert(i, key.clone());
                        literal_members.entry(key).or_default().push(i);
                    }
                }
                _ => only_literals = false,
            }
            let found = sentinels_of(nodes, encoded);
            if found.is_empty() {
                undiscriminated = true;
                let mut types = BTreeSet::new();
                candidate_types(nodes, encoded, &mut types);
                for t in types {
                    otherwise[t].push(i);
                }
            } else {
                discriminated += 1;
                for (key, literal) in found {
                    let sentinel = sentinels.entry(key).or_insert_with(|| Sentinel {
                        by_value: HashMap::new(),
                        all: BTreeSet::new(),
                    });
                    sentinel.all.insert(i);
                    sentinel.by_value.entry(literal).or_default().insert(i);
                }
            }
        }

        if only_literals && !literal_members.is_empty() {
            return Self::Literals(literal_members);
        }
        if sentinels.len() == 1
            && !undiscriminated
            && let Some((key, sentinel)) = sentinels.pop()
        {
            return Self::OneSentinel {
                key,
                by_value: sentinel.by_value,
            };
        }
        if sentinels.is_empty() {
            return Self::Types {
                otherwise,
                literals,
            };
        }
        // A key every discriminated member has, with the most distinct values.
        let mut common: Option<usize> = None;
        for (position, sentinel) in sentinels.values().enumerate() {
            let larger = common.is_none_or(|best| {
                sentinels
                    .get_index(best)
                    .is_none_or(|(_, best)| sentinel.by_value.len() > best.by_value.len())
            });
            if larger && sentinel.all.len() == discriminated {
                common = Some(position);
            }
        }
        Self::Sentinels {
            sentinels,
            common,
            otherwise,
        }
    }

    /// The positions of the members to try, in order.
    pub(crate) fn select(&self, input: &Value) -> Vec<usize> {
        match self {
            Self::Literals(members) => Key::of(input)
                .and_then(|key| members.get(&key))
                .cloned()
                .unwrap_or_default(),
            Self::OneSentinel { key, by_value } => property(input, key)
                .and_then(|value| Key::of(&value))
                .and_then(|value| by_value.get(&value))
                .map(|members| members.iter().copied().collect())
                .unwrap_or_default(),
            Self::Sentinels {
                sentinels,
                common,
                otherwise,
            } => {
                let fallback = &otherwise[runtime_type(input)];
                if !matches!(runtime_type(input), OBJECT | ARRAY) {
                    return fallback.clone();
                }
                // What the sentinel's value selects, when the input has it.
                let matched = |key: &str, sentinel: &Sentinel| {
                    property(input, key).map(|value| {
                        Key::of(&value).and_then(|value| sentinel.by_value.get(&value).cloned())
                    })
                };
                let mut selected: BTreeSet<usize> = fallback.iter().copied().collect();
                let mut direct = None;
                if let Some((key, sentinel)) = common.and_then(|i| sentinels.get_index(i))
                    && let Some(found) = matched(key, sentinel)
                {
                    let Some(members) = found else {
                        return fallback.clone();
                    };
                    selected.extend(members);
                    direct = Some(key);
                }
                if direct.is_none() {
                    for (key, sentinel) in sentinels {
                        if let Some(Some(members)) = matched(key, sentinel) {
                            selected.extend(members);
                        }
                    }
                }
                for (key, sentinel) in sentinels {
                    if direct == Some(key) {
                        continue;
                    }
                    if let Some(found) = matched(key, sentinel) {
                        selected.retain(|i| {
                            !sentinel.all.contains(i)
                                || found.as_ref().is_some_and(|members| members.contains(i))
                        });
                    }
                }
                selected.into_iter().collect()
            }
            Self::Types {
                otherwise,
                literals,
            } => otherwise[runtime_type(input)]
                .iter()
                .copied()
                .filter(|i| {
                    literals
                        .get(i)
                        .is_none_or(|literal| Key::of(input).as_ref() == Some(literal))
                })
                .collect(),
        }
    }
}
