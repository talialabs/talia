//! Effect's issue tree and its default formatter (`SchemaIssue.ts`). The
//! formatted text is what upstream sends to the client.

use std::fmt;

use crate::js;

/// One step of the path to a failed value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathKey {
    Key(String),
    Index(usize),
}

/// Why a value was refused. The variants carry what Effect's formatter reads:
/// `expected` is what the schema describes itself as, `message` a message the
/// schema was annotated with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    /// The value has the wrong type.
    InvalidType {
        expected: String,
        message: Option<String>,
    },
    /// The value has the right type and a wrong content.
    InvalidValue {
        expected: Option<String>,
        message: Option<String>,
    },
    MissingKey {
        message: Option<String>,
    },
    /// An excess property or tuple element.
    UnexpectedKey,
    /// A value that must not be decoded or encoded.
    Forbidden {
        message: String,
    },
    /// Several members of a `oneOf` union matched.
    OneOf {
        message: Option<String>,
    },
    /// A check failed; `expected` names the check.
    Filter {
        expected: String,
        message: Option<String>,
        issue: Box<Issue>,
    },
    /// A failure on the encoded side of a transformation.
    Encoding(Box<Issue>),
    Pointer {
        key: PathKey,
        issue: Box<Issue>,
    },
    /// The failures of one struct, array or set of checks.
    Composite(Vec<Issue>),
    /// No member of a union matched. Without `issues`, none was tried.
    AnyOf {
        issues: Vec<Issue>,
        expected: String,
        message: Option<String>,
    },
}

impl Issue {
    pub(crate) fn at(key: PathKey, issue: Self) -> Self {
        Self::Pointer {
            key,
            issue: Box::new(issue),
        }
    }

    fn message(&self) -> Option<&str> {
        match self {
            Self::InvalidType { message, .. }
            | Self::InvalidValue { message, .. }
            | Self::MissingKey { message }
            | Self::OneOf { message }
            | Self::AnyOf { message, .. }
            | Self::Filter { message, .. } => message.as_deref(),
            Self::Forbidden { message } => Some(message),
            Self::Encoding(issue) => issue.message(),
            Self::UnexpectedKey | Self::Pointer { .. } | Self::Composite(_) => None,
        }
    }

    fn write(&self, lines: &mut Vec<String>, path: &str, replacement: Option<&str>) {
        let message = match self {
            Self::Filter {
                expected, issue, ..
            } => {
                let own = self
                    .message()
                    .or_else(|| issue.message())
                    .map(str::to_owned);
                let of_check = own.or_else(|| match &**issue {
                    Self::InvalidValue {
                        expected: inner, ..
                    } => Some(format!("Expected {}", inner.as_deref().unwrap_or(expected))),
                    _ => None,
                });
                return issue.write(lines, path, replacement.or(of_check.as_deref()));
            }
            Self::Encoding(issue) => return issue.write(lines, path, replacement),
            Self::Pointer { key, issue } => {
                let step = match key {
                    PathKey::Key(key) => js::quote(key),
                    PathKey::Index(index) => index.to_string(),
                };
                return issue.write(lines, &format!("{path}[{step}]"), replacement);
            }
            Self::Composite(issues) => {
                for issue in issues {
                    issue.write(lines, path, replacement);
                }
                return;
            }
            Self::AnyOf {
                issues, expected, ..
            } => {
                if !issues.is_empty() {
                    for issue in issues {
                        issue.write(lines, path, replacement);
                    }
                    return;
                }
                replacement
                    .or_else(|| self.message())
                    .map_or_else(|| format!("Expected {expected}"), str::to_owned)
            }
            leaf => replacement
                .or_else(|| leaf.message())
                .map_or_else(|| leaf.default_message(), str::to_owned),
        };
        lines.push(if path.is_empty() {
            message
        } else {
            format!("{message}\n  at {path}")
        });
    }

    fn default_message(&self) -> String {
        match self {
            Self::InvalidType { expected, .. } => format!("Expected {expected}"),
            Self::InvalidValue {
                expected: Some(expected),
                ..
            } => format!("Expected {expected}"),
            Self::InvalidValue { .. } => "Expected a valid value".to_owned(),
            Self::MissingKey { .. } => "Missing key".to_owned(),
            Self::UnexpectedKey => "Expected no excess property".to_owned(),
            Self::Forbidden { .. } => "Forbidden operation".to_owned(),
            Self::OneOf { .. } => "Expected exactly one member to match".to_owned(),
            _ => String::new(),
        }
    }
}

/// The text of `SchemaIssue.defaultFormatter`.
impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut lines = Vec::new();
        self.write(&mut lines, "", None);
        f.write_str(&lines.join("\n"))
    }
}

/// A payload a schema refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{issue}")]
pub struct SchemaError {
    issue: Issue,
}

impl SchemaError {
    pub(crate) fn new(issue: Issue) -> Self {
        Self { issue }
    }

    /// The issue tree.
    pub fn issue(&self) -> &Issue {
        &self.issue
    }

    /// The text upstream puts on the wire, as `Display` writes it.
    pub fn message(&self) -> String {
        self.issue.to_string()
    }
}
