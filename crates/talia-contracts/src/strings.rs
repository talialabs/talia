//! Upstream's checked strings (`baseSchemas.ts`), which its ids are built on.
//!
//! Upstream trims when it decodes and again when it encodes, so that a value
//! made by hand is sent trimmed too. Here every way of making one trims, so
//! what is held is what is written.

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use talia_prims::js;

/// `String.prototype.trim`.
pub use talia_prims::js::trim as js_trim;

/// The string has nothing but blanks where the type needs something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Expected a non-blank string")]
pub struct BlankStringError;

/// `trimAsciiWhitespace`: space and `\t` to `\r`. Git allows Unicode white
/// space in a ref name, which `trim` would take off.
#[must_use]
pub fn trim_ascii_whitespace(value: &str) -> &str {
    value.trim_matches(|ch| matches!(ch, ' ' | '\t'..='\r'))
}

/// `trimUnescapedCliArgEdges`: trims, but a blank right after a trailing
/// backslash is part of the last argument and stays.
#[must_use]
pub fn trim_unescaped_cli_arg_edges(value: &str) -> &str {
    let start = js::trim_start(value);
    let trimmed = js::trim_end(start);
    let escaped = start[trimmed.len()..].chars().next();
    match escaped {
        Some(blank) if trimmed.ends_with('\\') => &start[..trimmed.len() + blank.len_utf8()],
        _ => trimmed,
    }
}

/// The part of a text that a string type holds, `None` when it refuses it.
type Rule = fn(&str) -> Option<&str>;

fn trimmed(text: &str) -> Option<&str> {
    Some(js::trim(text))
}

fn trimmed_non_empty(text: &str) -> Option<&str> {
    Some(js::trim(text)).filter(|held| !held.is_empty())
}

fn non_blank(text: &str) -> Option<&str> {
    trimmed_non_empty(text).map(|_| text)
}

fn git_ref_name(text: &str) -> Option<&str> {
    Some(trim_ascii_whitespace(text)).filter(|held| !held.is_empty())
}

fn cli_args(text: &str) -> Option<&str> {
    Some(trim_unescaped_cli_arg_edges(text))
}

/// Applies a rule, keeping the allocation when nothing is cut off.
fn hold(rule: Rule, text: String) -> Result<String, BlankStringError> {
    let held = rule(&text).ok_or(BlankStringError)?;
    if held.len() == text.len() {
        return Ok(text);
    }
    Ok(held.to_owned())
}

macro_rules! string_type {
    ($(#[$meta:meta])* $name:ident, $rule:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// # Errors
            ///
            /// When the type refuses a blank `value`.
            pub fn new(value: impl Into<String>) -> Result<Self, BlankStringError> {
                hold($rule, value.into()).map(Self)
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            #[must_use]
            pub fn into_string(self) -> String {
                self.0
            }
        }

        impl Deref for $name {
            type Target = str;

            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = BlankStringError;

            fn try_from(value: String) -> Result<Self, BlankStringError> {
                Self::new(value)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = BlankStringError;

            fn try_from(value: &str) -> Result<Self, BlankStringError> {
                Self::new(value)
            }
        }

        impl std::str::FromStr for $name {
            type Err = BlankStringError;

            fn from_str(value: &str) -> Result<Self, BlankStringError> {
                Self::new(value)
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.0 == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.0 == *other
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Self::new(String::deserialize(deserializer)?).map_err(D::Error::custom)
            }
        }
    };
}

string_type!(
    /// `TrimmedString`: trimmed, possibly empty.
    #[derive(Default)]
    TrimmedString,
    trimmed
);
string_type!(
    /// `TrimmedNonEmptyString`: trimmed, not empty.
    TrimmedNonEmptyString,
    trimmed_non_empty
);
string_type!(
    /// `NonBlankString`: kept as given, but not all blanks.
    NonBlankString,
    non_blank
);
string_type!(
    /// `GitRefName`: a branch, ref or remote name, trimmed of ASCII white
    /// space only, not empty.
    GitRefName,
    git_ref_name
);
string_type!(
    /// `CliArgsString`: command line arguments, trimmed as
    /// [`trim_unescaped_cli_arg_edges`] does.
    #[derive(Default)]
    CliArgsString,
    cli_args
);

/// Declares an id type, `branded_string!(Name, TrimmedNonEmptyString)` for a
/// brand over one of the checked strings, or `branded_string!(Name, String)`
/// for a brand over any string.
#[macro_export]
macro_rules! branded_string {
    ($(#[$meta:meta])* $name:ident, String) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        $crate::branded_string!(@text $name);

        impl $name {
            #[must_use]
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }
    };
    ($(#[$meta:meta])* $name:ident, $base:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
        pub struct $name($crate::strings::$base);

        $crate::branded_string!(@text $name);

        impl $name {
            /// # Errors
            ///
            /// When the underlying string type refuses `value`.
            pub fn new(value: impl Into<String>) -> Result<Self, $crate::strings::BlankStringError> {
                $crate::strings::$base::new(value).map(Self)
            }
        }

        impl From<$crate::strings::$base> for $name {
            fn from(value: $crate::strings::$base) -> Self {
                Self(value)
            }
        }

        impl From<$name> for $crate::strings::$base {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::strings::BlankStringError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = $crate::strings::BlankStringError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::strings::BlankStringError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }
    };
    // Reading an id as text, whichever string it brands. The inner field
    // derefs to `str` in both cases.
    (@text $name:ident) => {
        impl $name {
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            #[must_use]
            pub fn into_string(self) -> String {
                self.0.into()
            }
        }

        impl std::ops::Deref for $name {
            type Target = str;

            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl std::borrow::Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.into_string()
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn trims_what_javascript_trims() {
        assert_eq!(js_trim("\u{FEFF}\u{00A0} a b \t\n\u{2028}\u{3000}"), "a b");
        // U+0085 is whitespace to Rust but not to JavaScript.
        assert_eq!(js_trim("\u{0085}a\u{0085}"), "\u{0085}a\u{0085}");
    }

    #[test]
    fn trimmed_non_empty_string_rejects_blank() {
        assert_eq!(
            TrimmedNonEmptyString::new("  id-1 \n").unwrap().as_str(),
            "id-1"
        );
        assert!(TrimmedNonEmptyString::new(" \u{00A0}\t").is_err());
        assert!(serde_json::from_value::<TrimmedNonEmptyString>(json!("")).is_err());
        assert_eq!(
            serde_json::from_value::<TrimmedNonEmptyString>(json!(" x ")).unwrap(),
            "x"
        );
        assert_eq!(
            serde_json::to_value(TrimmedNonEmptyString::new(" x ").unwrap()).unwrap(),
            json!("x")
        );
    }

    #[test]
    fn trimmed_string_may_be_empty() {
        assert_eq!(TrimmedString::new("   ").unwrap().as_str(), "");
    }

    #[test]
    fn non_blank_string_keeps_its_edges() {
        assert_eq!(
            NonBlankString::new(" /tmp/a ").unwrap().as_str(),
            " /tmp/a "
        );
        assert!(NonBlankString::new(" \t ").is_err());
    }

    #[test]
    fn git_ref_name_keeps_unicode_whitespace() {
        assert_eq!(
            GitRefName::new(" \u{00A0}main\u{3000}\n").unwrap().as_str(),
            "\u{00A0}main\u{3000}"
        );
        assert!(GitRefName::new(" \t\r\n").is_err());
        // Unicode whitespace alone is a valid ref name to upstream.
        assert!(GitRefName::new("\u{00A0}").is_ok());
    }

    #[test]
    fn cli_args_keep_a_trailing_escaped_space() {
        assert_eq!(
            trim_unescaped_cli_arg_edges("  --flag value  "),
            "--flag value"
        );
        assert_eq!(
            trim_unescaped_cli_arg_edges("  --path a\\   "),
            "--path a\\ "
        );
        assert_eq!(trim_unescaped_cli_arg_edges("a\\"), "a\\");
        assert_eq!(CliArgsString::new(" x\\ \t").unwrap().as_str(), "x\\ ");
    }
}
