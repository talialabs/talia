//! Types for fields that a schema fixes to one literal value.

/// Defines a unit type that encodes as one literal and decodes only from it.
///
/// Upstream writes these as `Schema.Literal("thread.create")`. Keeping the
/// field in the struct, with a type that has one value, means a struct encodes
/// its own tag whether or not it is reached through a union.
#[doc(hidden)]
#[macro_export]
macro_rules! literal {
    ($name:ident, str, $value:literal) => {
        $crate::literal!(@define $name, $value, &'static str);
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str($value)
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let found = <std::borrow::Cow<'de, str> as serde::Deserialize>::deserialize(deserializer)?;
                if found == $value { Ok(Self) } else { Err($crate::serde_util::wrong_literal(&format_args!("{:?}", $value))) }
            }
        }
    };
    ($name:ident, bool, $value:literal) => {
        $crate::literal!(@define $name, $value, bool);
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_bool($value)
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let found = <bool as serde::Deserialize>::deserialize(deserializer)?;
                if found == $value { Ok(Self) } else { Err($crate::serde_util::wrong_literal(&$value)) }
            }
        }
    };
    ($name:ident, int, $value:literal) => {
        $crate::literal!(@define $name, $value, i64);
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_i64($value)
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                // JavaScript has one number type, so `1` and `1.0` are the same literal.
                let found = <$crate::Number as serde::Deserialize>::deserialize(deserializer)?;
                #[allow(clippy::cast_precision_loss, clippy::float_cmp)]
                if found.get() == $value as f64 { Ok(Self) } else { Err($crate::serde_util::wrong_literal(&$value)) }
            }
        }
    };
    ($name:ident, float, $value:literal) => {
        $crate::literal!(@define $name, $value, f64);
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serde::Serialize::serialize(&$crate::Number::new($value), serializer)
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let found = <$crate::Number as serde::Deserialize>::deserialize(deserializer)?;
                #[allow(clippy::float_cmp)]
                if found.get() == $value { Ok(Self) } else { Err($crate::serde_util::wrong_literal(&$value)) }
            }
        }
    };
    ($name:ident, null, ()) => {
        #[doc = "The literal `null`."]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
        pub struct $name;
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_unit()
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                <() as serde::Deserialize>::deserialize(deserializer).map(|()| Self)
            }
        }
    };
    (@define $name:ident, $value:literal, $kind:ty) => {
        #[doc = concat!("The literal `", stringify!($value), "`.")]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name;
        impl $name {
            /// The value this type stands for.
            pub const VALUE: $kind = $value;
        }
    };
}
