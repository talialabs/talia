//! The two JavaScript behaviours the SDK leans on: `JSON.parse` of a line the
//! CLI wrote, and `JSON.stringify` of a line written to it.
//!
//! `talia-json` owns this for the rest of talia; it did not exist when this
//! crate was built, so the small part needed here is kept private and can be
//! swapped for it.

use serde_json::Value;

/// Writes a value as `JSON.stringify` does: integer-like keys first, numbers as
/// JavaScript prints them.
pub(crate) fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => write_number(out, number),
        Value::String(text) => write_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut indices: Vec<(u32, &String)> = map
                .keys()
                .filter_map(|key| array_index(key).map(|index| (index, key)))
                .collect();
            indices.sort_unstable_by_key(|(index, _)| *index);
            let ordered = indices
                .iter()
                .map(|(_, key)| *key)
                .chain(map.keys().filter(|key| array_index(key).is_none()));
            for (position, key) in ordered.enumerate() {
                if position > 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                if let Some(item) = map.get(key) {
                    write_value(out, item);
                }
            }
            out.push('}');
        }
    }
}

/// A canonical array index, which JavaScript lists before other keys.
fn array_index(key: &str) -> Option<u32> {
    let canonical = key == "0"
        || (!key.starts_with('0') && !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()));
    if !canonical {
        return None;
    }
    key.parse::<u32>().ok().filter(|index| *index != u32::MAX)
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let code = c as usize;
                out.push_str("\\u00");
                out.push(HEX[code >> 4] as char);
                out.push(HEX[code & 15] as char);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_number(out: &mut String, number: &serde_json::Number) {
    const SAFE: u64 = 1 << 53;
    if let Some(value) = number.as_u64()
        && value <= SAFE
    {
        out.push_str(&value.to_string());
    } else if let Some(value) = number.as_i64()
        && value.unsigned_abs() <= SAFE
    {
        out.push_str(&value.to_string());
    } else {
        out.push_str(&format_double(number.as_f64().unwrap_or(f64::NAN)));
    }
}

/// `Number::toString` of ECMAScript.
fn format_double(value: f64) -> String {
    if !value.is_finite() {
        return "null".to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let shortest = format!("{:e}", value.abs());
    let Some((mantissa, exponent)) = shortest.split_once('e') else {
        return shortest;
    };
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k = digits.len() as i32;
    let n = exponent.parse::<i32>().unwrap_or(0) + 1;
    let mut out = String::new();
    if value < 0.0 {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        if n > 0 {
            out.push('+');
        }
        out.push_str(&(n - 1).to_string());
    }
    out
}

/// Parses a line as `JSON.parse` would. JavaScript strings may hold half of a
/// surrogate pair (the CLI cuts long text in UTF-16), which Rust strings
/// cannot; such halves become U+FFFD.
pub(crate) fn parse(text: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(text).or_else(|error| match repair_surrogates(text) {
        Some(repaired) => serde_json::from_str(&repaired),
        None => Err(error),
    })
}

/// Replaces unpaired `\uD800`-`\uDFFF` escapes, or `None` when there are none.
fn repair_surrogates(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let escape_at = |at: usize| -> Option<u16> {
        if bytes.get(at) != Some(&b'\\') || bytes.get(at + 1) != Some(&b'u') {
            return None;
        }
        u16::from_str_radix(text.get(at + 2..at + 6)?, 16).ok()
    };
    let mut lone = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        match escape_at(at) {
            Some(0xD800..=0xDBFF) if matches!(escape_at(at + 6), Some(0xDC00..=0xDFFF)) => {
                at += 12;
            }
            Some(0xD800..=0xDFFF) => {
                lone.push(at);
                at += 6;
            }
            // Any other escape, `\\` included, takes the next byte with it.
            _ => at += 2,
        }
    }
    if lone.is_empty() {
        return None;
    }
    let mut repaired = text.to_owned();
    for at in lone {
        repaired.replace_range(at..at + 6, "\\ufffd");
    }
    Some(repaired)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn numbers_print_as_javascript_prints_them() {
        let cases = [
            (1.0, "1"),
            (-0.0, "0"),
            (0.1, "0.1"),
            (100.0, "100"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (-1.5e-7, "-1.5e-7"),
            (123456.789, "123456.789"),
            (0.0123, "0.0123"),
        ];
        for (value, expected) in cases {
            assert_eq!(format_double(value), expected);
        }
        assert_eq!(stringify(&json!(9007199254740993u64)), "9007199254740992");
    }

    #[test]
    fn integer_keys_come_first() {
        let value = json!({"b": 1, "10": 2, "a": 3, "2": 4, "01": 5});
        assert_eq!(stringify(&value), r#"{"2":4,"10":2,"b":1,"a":3,"01":5}"#);
    }

    #[test]
    fn half_a_surrogate_pair_is_replaced() {
        let value = parse(r#"{"a":"x\ud83d","b":"\ud83d\ude00","c":"\\ud800"}"#).unwrap();
        assert_eq!(
            value,
            json!({"a": "x\u{fffd}", "b": "\u{1f600}", "c": "\\ud800"})
        );
    }
}
