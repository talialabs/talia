//! Upstream's trimmed strings and the ids built on them.
//!
//! These are `packages/contracts/src/baseSchemas.ts`, lines 1 to 94 at the
//! pinned commit. Upstream trims on decode and on encode. Here a value is
//! trimmed when it is built or decoded, and written as held.

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A string that must not be blank was empty or all whitespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("expected a non-blank string")]
pub struct BlankStringError;

/// What `String.prototype.trim` removes: ECMAScript `WhiteSpace` and
/// `LineTerminator`. This is not Rust's `char::is_whitespace`, which includes
/// U+0085 and leaves out U+FEFF.
const fn is_js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// Upstream's `isAsciiWhitespace`: space and U+0009 to U+000D.
const fn is_ascii_whitespace(character: char) -> bool {
    matches!(character, '\u{0020}' | '\u{0009}'..='\u{000D}')
}

/// `String.prototype.trim`.
#[must_use]
pub fn js_trim(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

/// Upstream's `trimAsciiWhitespace`, used for git ref names.
#[must_use]
pub fn trim_ascii_whitespace(value: &str) -> &str {
    value.trim_matches(is_ascii_whitespace)
}

/// Upstream's `trimUnescapedCliArgEdges`: trims, but keeps one trailing
/// whitespace character when a backslash escapes it.
#[must_use]
pub fn trim_unescaped_cli_arg_edges(value: &str) -> &str {
    let start = value.trim_start_matches(is_js_whitespace);
    let trimmed = start.trim_end_matches(is_js_whitespace);
    if trimmed.len() < start.len() && trimmed.ends_with('\\') {
        let kept = start[trimmed.len()..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
        &start[..trimmed.len() + kept]
    } else {
        trimmed
    }
}

macro_rules! string_type {
    (
        $(#[$meta:meta])*
        $name:ident, trim = $trim:expr, non_blank = $non_blank:expr, blank_check = $blank:expr
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Builds the value the way upstream's decoder would.
            ///
            /// # Errors
            ///
            /// Fails when the type does not allow a blank string and the input is one.
            pub fn new(value: impl Into<String>) -> Result<Self, BlankStringError> {
                let value: String = value.into();
                let trim: fn(&str) -> &str = $trim;
                let blank: fn(&str) -> &str = $blank;
                let trimmed = trim(&value);
                let value = if trimmed.len() == value.len() { value } else { trimmed.to_owned() };
                if $non_blank && blank(&value).is_empty() {
                    return Err(BlankStringError);
                }
                Ok(Self(value))
            }

            /// The string.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// The string, owned.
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
                Self::new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
            }
        }
    };
}

fn keep(value: &str) -> &str {
    value
}

string_type!(
    /// Upstream `TrimmedString`: trimmed as `String.prototype.trim` does. May be empty.
    #[derive(Default)]
    TrimmedString,
    trim = js_trim,
    non_blank = false,
    blank_check = keep
);
string_type!(
    /// Upstream `TrimmedNonEmptyString`: trimmed, and not blank. Every id is one of these.
    TrimmedNonEmptyString,
    trim = js_trim,
    non_blank = true,
    blank_check = keep
);
string_type!(
    /// Upstream `NonBlankString`: keeps its edge whitespace, but must not be all whitespace.
    NonBlankString,
    trim = keep,
    non_blank = true,
    blank_check = js_trim
);
string_type!(
    /// Upstream `GitRefName`: a branch, ref or remote name. Only ASCII whitespace
    /// is trimmed, because git allows Unicode whitespace in ref names.
    GitRefName,
    trim = trim_ascii_whitespace,
    non_blank = true,
    blank_check = keep
);
string_type!(
    /// Upstream `CliArgsString`: trimmed at its edges, keeping a trailing escaped space.
    #[derive(Default)]
    CliArgsString,
    trim = trim_unescaped_cli_arg_edges,
    non_blank = false,
    blank_check = keep
);

/// Defines a branded string: a distinct type over one of the string types.
///
/// Upstream brands exist only in TypeScript; on the wire a `ThreadId` is the
/// string it wraps. The generated code calls this once per brand.
#[doc(hidden)]
#[macro_export]
macro_rules! branded_string {
    ($(#[$meta:meta])* $name:ident, String) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Wraps a string.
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

        $crate::branded_string!(@common $name);
    };
    ($(#[$meta:meta])* $name:ident, $base:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
        pub struct $name($crate::strings::$base);

        impl $name {
            /// Builds the value the way upstream's decoder would.
            ///
            /// # Errors
            ///
            /// Fails when the underlying string type rejects the input.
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

        $crate::branded_string!(@common $name);
    };
    (@common $name:ident) => {
        impl $name {
            /// The string.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// The string, owned.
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
                value.0.into()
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
