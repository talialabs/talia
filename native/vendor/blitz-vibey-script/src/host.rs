//! What the embedder adds to what scripts can do ([`ScriptHost`]).

use blitz_dom::{BaseDocument, NodeId};
use boa_engine::builtins::array_buffer::AlignedVec;
use boa_engine::builtins::typed_array::TypedArrayKind;
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsTypedArray};
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsString, JsValue};

use crate::dom::{dom_ctx, node_id_of_value};

/// What scripts and the embedder hand to each other.
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    /// `undefined` or `null` from a script, `null` to one
    None,
    Bool(bool),
    Number(f64),
    Text(String),
    /// An array of bytes from a script, an `ArrayBuffer` to one
    Bytes(Vec<u8>),
    /// An array of numbers
    Numbers(Vec<f64>),
    /// An element; to a script only as an argument
    Node(NodeId),
}

/// Answers the global function `__blitz_host(name, ...arguments)`.
pub trait ScriptHost {
    /// # Errors
    ///
    /// The words of a `TypeError` the script gets.
    fn call(
        &mut self,
        doc: &mut BaseDocument,
        name: &str,
        arguments: &[HostValue],
    ) -> Result<HostValue, String>;
}

fn numbers(array: &JsArray, context: &mut Context) -> JsResult<Vec<f64>> {
    let length = array.length(context)?;
    (0..length as i64).map(|at| array.at(at, context)?.to_number(context)).collect()
}

fn from_object(object: JsObject, context: &mut Context) -> JsResult<HostValue> {
    if let Ok(array) = JsArray::from_object(object.clone()) {
        return Ok(HostValue::Numbers(numbers(&array, context)?));
    }
    if let Ok(array) = JsTypedArray::from_object(object.clone()) {
        if !matches!(array.kind(), Some(TypedArrayKind::Uint8 | TypedArrayKind::Uint8Clamped)) {
            let all = 0..array.length(context)? as i64;
            let numbers = all.map(|at| array.at(at, context)?.to_number(context));
            return Ok(HostValue::Numbers(numbers.collect::<JsResult<_>>()?));
        }
        let start = array.byte_offset(context)?;
        let end = start + array.byte_length(context)?;
        let buffer = array.buffer(context)?;
        let buffer = buffer.as_object().map(JsArrayBuffer::from_object);
        let bytes = buffer.and_then(Result::ok).and_then(|buffer| buffer.to_vec());
        let bytes = bytes.and_then(|bytes| bytes.get(start..end).map(<[u8]>::to_vec));
        return Ok(HostValue::Bytes(bytes.unwrap_or_default()));
    }
    let given = JsValue::from(object);
    Ok(match node_id_of_value(&given) {
        Some(node_id) => HostValue::Node(node_id),
        None => HostValue::Text(given.to_string(context)?.to_std_string_lossy()),
    })
}

fn from_js(value: &JsValue, context: &mut Context) -> JsResult<HostValue> {
    Ok(if value.is_null_or_undefined() {
        HostValue::None
    } else if let Some(is_true) = value.as_boolean() {
        HostValue::Bool(is_true)
    } else if let Some(number) = value.as_number() {
        HostValue::Number(number)
    } else if let Some(object) = value.as_object() {
        from_object(object, context)?
    } else {
        HostValue::Text(value.to_string(context)?.to_std_string_lossy())
    })
}

fn to_js(value: HostValue, context: &mut Context) -> JsResult<JsValue> {
    Ok(match value {
        HostValue::None | HostValue::Node(_) => JsValue::null(),
        HostValue::Bool(is_true) => is_true.into(),
        HostValue::Number(number) => number.into(),
        HostValue::Text(text) => JsString::from(text).into(),
        HostValue::Bytes(bytes) => {
            JsArrayBuffer::from_byte_block(AlignedVec::from_slice(64, &bytes), context)?.into()
        }
        HostValue::Numbers(numbers) => {
            JsArray::from_iter(numbers.into_iter().map(JsValue::from), context).into()
        }
    })
}

pub(crate) fn call_host(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let name = args.get_or_undefined(0).to_string(context)?.to_std_string_lossy();
    let given = args.iter().skip(1).map(|value| from_js(value, context));
    let given = given.collect::<JsResult<Vec<_>>>()?;
    let missing = || JsNativeError::typ().with_message("nobody answers __blitz_host");
    let mut host = ctx.state.borrow_mut().host.take().ok_or_else(missing)?;
    let answer = host.call(&mut ctx.doc.borrow_mut(), &name, &given);
    ctx.state.borrow_mut().host = Some(host);
    match answer {
        Ok(value) => to_js(value, context),
        Err(why) => Err(JsNativeError::typ().with_message(why).into()),
    }
}
