use serde_json::Value;

use crate::utf16::utf16_units;

fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by(|(left, _), (right, _)| utf16_units(left).cmp(utf16_units(right)));
            out.push('{');
            for (index, (key, item)) in fields.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&crate::stringify(&Value::from(key.as_str())));
                out.push(':');
                canonical(item, out);
            }
            out.push('}');
        }
        plain => out.push_str(&crate::stringify(plain)),
    }
}

/// The JSON of `value` with every object's keys sorted by their UTF-16.
pub fn canonical_json(value: &Value) -> String {
    let mut text = String::new();
    canonical(value, &mut text);
    text
}

/// `canonicalJsonDigest`: 64-bit FNV-1a, in hex, over the UTF-16 of the JSON
/// with every object's keys sorted. Two servers compare such digests.
pub fn canonical_digest(value: &Value) -> String {
    let text = canonical_json(value);
    let bytes = text.encode_utf16().flat_map(u16::to_le_bytes);
    let digest = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |digest, byte| {
        (digest ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{digest:016x}")
}
