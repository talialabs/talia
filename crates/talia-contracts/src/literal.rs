//! Types for fields that a schema fixes to one value (`Schema.Literal`). Such a
//! field holds no data: its type has one value, writes the literal and reads
//! nothing else.

/// Declares the type of one literal:
/// `literal!(Name, str | bool | int | float, value)`, or
/// `literal!(Name, null, ())`.
#[macro_export]
macro_rules! literal {
    ($name:ident, str, $value:literal) => {
        $crate::literal!(@type $name);
        $crate::literal!(@value $name, &'static str, $value);
        $crate::literal!(@serde $name,
            |serializer| serializer.serialize_str($value),
            |deserializer| $crate::serde_util::str_literal(deserializer, $value)
        );
    };
    ($name:ident, bool, $value:literal) => {
        $crate::literal!(@type $name);
        $crate::literal!(@value $name, bool, $value);
        $crate::literal!(@serde $name,
            |serializer| serializer.serialize_bool($value),
            |deserializer| $crate::serde_util::bool_literal(deserializer, $value)
        );
    };
    ($name:ident, int, $value:literal) => {
        $crate::literal!(@type $name);
        $crate::literal!(@value $name, i64, $value);
        $crate::literal!(@serde $name,
            |serializer| serializer.serialize_i64($value),
            |deserializer| $crate::serde_util::number_literal(deserializer, $value as f64)
        );
    };
    ($name:ident, float, $value:literal) => {
        $crate::literal!(@type $name);
        $crate::literal!(@value $name, f64, $value);
        $crate::literal!(@serde $name,
            |serializer| serde::Serialize::serialize(&$crate::Number::new($value), serializer),
            |deserializer| $crate::serde_util::number_literal(deserializer, $value)
        );
    };
    ($name:ident, null, ()) => {
        $crate::literal!(@type $name);
        $crate::literal!(@serde $name,
            |serializer| serializer.serialize_unit(),
            |deserializer| <() as serde::Deserialize>::deserialize(deserializer)
        );
    };
    (@type $name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name;
    };
    (@value $name:ident, $kind:ty, $value:literal) => {
        impl $name {
            pub const VALUE: $kind = $value;
        }
    };
    (@serde $name:ident,
        |$serializer:ident| $write:expr,
        |$deserializer:ident| $read:expr
    ) => {
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, $serializer: S) -> Result<S::Ok, S::Error> {
                $write
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>($deserializer: D) -> Result<Self, D::Error> {
                $read.map(|()| Self)
            }
        }
    };
}
