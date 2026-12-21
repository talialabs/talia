//! Settings are held as the decoded JSON of upstream's schema, so that unknown
//! keys of an override and the order of record entries survive as they do in
//! upstream. These are the few JavaScript object operations the ports need.

use serde_json::{Map, Value};

pub(crate) type Object = Map<String, Value>;

/// The object under `key`, when there is one.
pub(crate) fn object<'a>(value: &'a Value, key: &str) -> Option<&'a Object> {
    value.get(key).and_then(Value::as_object)
}

pub(crate) fn object_mut<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Object> {
    value.get_mut(key).and_then(Value::as_object_mut)
}

pub(crate) fn str_at<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub(crate) fn bool_at(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

/// `{ ...value, [key]: entry }`: an existing key keeps its place.
pub(crate) fn set(value: &mut Value, key: &str, entry: Value) {
    if let Some(object) = value.as_object_mut() {
        object.insert(key.to_owned(), entry);
    }
}

/// `delete value[key]`, keeping the order of the other keys.
pub(crate) fn remove(value: &mut Value, key: &str) -> Option<Value> {
    value.as_object_mut()?.shift_remove(key)
}
