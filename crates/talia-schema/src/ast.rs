//! The descriptions `tools/schema-ast` writes; `tools/schema-ast/README.md`
//! documents the format.

use std::sync::OnceLock;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use serde_json::Value as Json;

use crate::check::Predicate;
use crate::transform::Transform;
use crate::union::CandidateIndex;
use crate::value::{Map, Value};

pub(crate) type NodeId = usize;

#[derive(Deserialize)]
pub(crate) struct Data {
    pub(crate) nodes: Vec<Node>,
    pub(crate) roots: IndexMap<String, Root>,
}

/// A named schema: the nodes it decodes and encodes with, and its parse options.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Root {
    Plain(NodeId, NodeId),
    WithOptions(NodeId, NodeId, RootOptions),
}

#[derive(Clone, Copy, Default, Deserialize)]
pub(crate) struct RootOptions {
    /// Report every failure rather than the first.
    #[serde(default)]
    pub(crate) a: u8,
    /// Refuse excess properties.
    #[serde(default)]
    pub(crate) x: u8,
}

#[derive(Deserialize)]
pub(crate) struct Node {
    /// `getExpected(ast)`.
    #[serde(rename = "e")]
    pub(crate) expected: String,
    #[serde(rename = "m")]
    pub(crate) message: Option<String>,
    /// Whether a property or element of this type may be absent.
    #[serde(rename = "o", default)]
    pub(crate) optional: u8,
    #[serde(rename = "mk")]
    pub(crate) missing_message: Option<String>,
    #[serde(rename = "c", default)]
    pub(crate) checks: Vec<Check>,
    /// Checks on the input rather than the output.
    #[serde(rename = "ec", default)]
    pub(crate) input_checks: Vec<Check>,
    /// The transformations from the encoded form, outermost first.
    #[serde(rename = "n", default)]
    pub(crate) links: Vec<(Option<Getter>, NodeId)>,
    #[serde(flatten)]
    pub(crate) kind: Kind,
    /// For unions: which members an input can match.
    #[serde(skip)]
    pub(crate) candidates: OnceLock<CandidateIndex>,
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub(crate) enum Kind {
    String,
    Number,
    Boolean,
    Null,
    Undefined,
    Void,
    Never,
    Unknown,
    Any,
    Literal {
        v: Literal,
    },
    Objects {
        p: Vec<(String, NodeId)>,
        x: Vec<IndexSignature>,
    },
    Arrays {
        el: Vec<NodeId>,
        r: Vec<NodeId>,
    },
    Union {
        u: Vec<NodeId>,
        #[serde(default)]
        one: u8,
    },
    Suspend {
        to: NodeId,
    },
    Template {
        parts: Vec<TemplatePart>,
    },
    Declaration(Declaration),
}

#[derive(Deserialize)]
#[serde(tag = "d", rename_all = "camelCase")]
pub(crate) enum Declaration {
    Class {
        #[serde(default)]
        s: Vec<(String, Literal)>,
    },
    Json,
    Option {
        tp: Vec<NodeId>,
    },
    Redacted {
        tp: Vec<NodeId>,
    },
    DateTime,
    Duration,
    Bytes,
    UnknownMember,
    Anything,
}

#[derive(Deserialize)]
pub(crate) struct IndexSignature {
    /// Decodes a key; `None` for a plain string.
    pub(crate) k: Option<NodeId>,
    /// Which keys the signature takes.
    pub(crate) f: Option<NodeId>,
    pub(crate) v: NodeId,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum TemplatePart {
    Literal { l: String },
    Node { n: NodeId },
}

#[derive(Deserialize)]
pub(crate) struct Getter {
    /// Whether the transformation is run for a missing value.
    #[serde(default)]
    pub(crate) m: u8,
    #[serde(flatten)]
    pub(crate) transform: Transform,
}

#[derive(Deserialize)]
pub(crate) struct Check {
    /// What the check describes itself as.
    #[serde(rename = "e")]
    pub(crate) expected: String,
    #[serde(rename = "m")]
    pub(crate) message: Option<String>,
    /// Whether a failure stops the checks after it.
    #[serde(rename = "a", default)]
    pub(crate) aborted: u8,
    #[serde(flatten)]
    pub(crate) kind: CheckKind,
}

#[derive(Deserialize)]
#[serde(tag = "k", rename_all = "camelCase")]
pub(crate) enum CheckKind {
    MaxLength {
        n: f64,
    },
    MinLength {
        n: f64,
    },
    MaxCodePoints {
        n: f64,
    },
    MinCodePoints {
        n: f64,
    },
    MaxProperties {
        n: f64,
    },
    Int,
    Finite,
    Trimmed,
    Pattern(Pattern),
    Between {
        min: f64,
        max: f64,
        #[serde(default)]
        xmin: bool,
        #[serde(default)]
        xmax: bool,
    },
    GreaterThan {
        n: f64,
    },
    AtLeast {
        n: f64,
    },
    LessThan {
        n: f64,
    },
    AtMost {
        n: f64,
    },
    Group {
        of: Vec<Check>,
    },
    Custom(Predicate),
}

/// A JavaScript regular expression, compiled on first use.
#[derive(Deserialize)]
pub(crate) struct Pattern {
    pub(crate) source: String,
    pub(crate) flags: String,
    #[serde(skip)]
    regex: OnceLock<Option<regress::Regex>>,
}

impl Pattern {
    pub(crate) fn regex(&self) -> Option<&regress::Regex> {
        self.regex
            .get_or_init(|| {
                regress::Regex::with_flags(&self.source, self.flags.as_str()).ok()
            })
            .as_ref()
    }

    pub(crate) fn matches(&self, text: &str) -> bool {
        self.regex().is_some_and(|regex| regex.find(text).is_some())
    }
}

/// A constant of the descriptions: JSON, with `{"$": ...}` for what JSON cannot
/// say.
#[derive(Clone, Debug)]
pub(crate) struct Literal(pub(crate) Value);

impl<'de> Deserialize<'de> for Literal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        literal(&Json::deserialize(deserializer)?)
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("unknown constant"))
    }
}

fn literal(json: &Json) -> Option<Value> {
    Some(match json {
        Json::Array(items) => Value::Array(items.iter().map(literal).collect::<Option<_>>()?),
        Json::Object(entries) => match entries.get("$").and_then(Json::as_str) {
            Some(tag) => {
                let v = entries.get("v");
                match tag {
                    "undefined" => Value::Undefined,
                    "number" => Value::Number(match v?.as_str()? {
                        "NaN" => f64::NAN,
                        "Infinity" => f64::INFINITY,
                        "-Infinity" => f64::NEG_INFINITY,
                        "-0" => -0.0,
                        _ => return None,
                    }),
                    "some" => Value::Option(Some(Box::new(literal(v?)?))),
                    "none" => Value::Option(None),
                    "dateTime" => Value::DateTime(v?.as_f64()?),
                    "duration" => Value::Duration(v?.as_f64()?),
                    _ => return None,
                }
            }
            None => Value::Object(
                entries
                    .iter()
                    .map(|(key, entry)| Some((key.clone(), literal(entry)?)))
                    .collect::<Option<Map>>()?,
            ),
        },
        plain => Value::from_json(plain),
    })
}
