//! The serde shapes a [`serde_json::Value`] does not exercise.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
enum Shape {
    Unit,
    Newtype(u64),
    Tuple(i64, f32),
    Struct {
        #[serde(skip_serializing_if = "Option::is_none")]
        absent: Option<u8>,
        null: Option<u8>,
    },
}

#[derive(Serialize)]
struct Row {
    at: f64,
    big: u64,
    huge: i128,
    keyed: BTreeMap<String, u32>,
    shapes: Vec<Shape>,
    pair: (char, ()),
    #[serde(flatten)]
    rest: BTreeMap<String, Value>,
}

fn row() -> Row {
    Row {
        at: 1e-7,
        big: u64::MAX,
        huge: -170_141_183_460_469_231_731_687_303_715_884_105_728,
        keyed: ["b", "10", "9", "a"]
            .into_iter()
            .zip(0..)
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        shapes: vec![
            Shape::Unit,
            Shape::Newtype(9_007_199_254_740_993),
            Shape::Tuple(-1, 0.5),
            Shape::Struct {
                absent: None,
                null: None,
            },
        ],
        pair: ('"', ()),
        rest: BTreeMap::from([("7".to_owned(), json!({"z": [], "1": {}}))]),
    }
}

#[test]
fn typed_values() {
    // `JSON.stringify` of the same object, its properties set in this order.
    assert_eq!(
        talia_json::to_string(&row()).unwrap(),
        concat!(
            r#"{"7":{"1":{},"z":[]},"at":1e-7,"big":18446744073709552000,"#,
            r#""huge":-1.7014118346046923e+38,"keyed":{"9":2,"10":1,"a":3,"b":0},"#,
            r#""shapes":["Unit",{"Newtype":9007199254740992},{"Tuple":[-1,0.5]},"#,
            r#"{"Struct":{"null":null}}],"pair":["\"",null]}"#
        )
    );
}

#[test]
fn typed_values_indented() {
    let value = talia_json::parse(&talia_json::to_string(&row()).unwrap()).unwrap();
    assert_eq!(
        talia_json::to_string_pretty(&row()).unwrap(),
        talia_json::stringify_pretty(&value)
    );
}

#[test]
fn map_keys() {
    assert_eq!(
        talia_json::to_string(&BTreeMap::from([(10u32, true), (2, false)])).unwrap(),
        r#"{"2":false,"10":true}"#
    );
    assert_eq!(
        talia_json::to_string(&BTreeMap::from([(-1i64, 0), (1, 0)])).unwrap(),
        r#"{"1":0,"-1":0}"#
    );
    assert!(talia_json::to_string(&BTreeMap::from([((1, 2), 0)])).is_err());
}

#[test]
fn append_keeps_what_is_there() {
    let mut out = b"data: ".to_vec();
    talia_json::append(&mut out, &json!({"b": 1, "1": 2})).unwrap();
    assert_eq!(out, br#"data: {"1":2,"b":1}"#);
}

#[test]
fn reading_into_types_as_javascript_reads() {
    #[derive(Deserialize, Debug, PartialEq)]
    struct Args {
        limit: u32,
        name: String,
    }
    // A duplicate field, and a whole number written with a fraction.
    let args: Args = talia_json::from_str(r#"{"limit":1,"limit":2.0,"name":"\ud800"}"#).unwrap();
    assert_eq!(
        args,
        Args {
            limit: 2,
            name: talia_json::utf16::string_from_utf16(&[0xd800])
        }
    );
    let syntax = talia_json::from_str::<Args>("{").unwrap_err();
    assert!(matches!(syntax, talia_json::Error::Syntax(_)));
    let data = talia_json::from_str::<Args>("{}").unwrap_err();
    assert!(matches!(data, talia_json::Error::Data(_)));
}

#[test]
fn nesting_up_to_the_limit() {
    let depth = talia_json::MAX_DEPTH;
    let text = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let value = talia_json::parse(&text).unwrap();
    assert_eq!(talia_json::stringify(&value), text);
    assert!(talia_json::parse(&format!("[[{text}]]")).is_err());
}
