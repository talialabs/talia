//! The pieces of JavaScript the schemas rely on. All but `Number()` are
//! `talia-json`'s and `talia-prims`'.

use crate::value::Value;

pub(crate) use talia_json::number_to_string;
pub(crate) use talia_prims::js::{
    is_js_whitespace as is_whitespace, trim, trim_end, trim_start, utf16_len as length,
};

/// `Number(string)`.
pub(crate) fn to_number(text: &str) -> f64 {
    let text = trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let radix = match text.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let digits = &text[2..];
        if digits.is_empty() {
            return f64::NAN;
        }
        return digits
            .chars()
            .try_fold(0.0, |total, c| {
                c.to_digit(radix)
                    .map(|digit| total * f64::from(radix) + f64::from(digit))
            })
            .unwrap_or(f64::NAN);
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned == "Infinity" {
        return if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    // Rust also reads "inf" and "nan"; JavaScript does not.
    let decimal = !unsigned.is_empty()
        && unsigned
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
        && unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.');
    if decimal {
        text.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// `JSON.stringify(string)`.
pub(crate) fn quote(text: &str) -> String {
    talia_json::stringify(&serde_json::Value::String(text.to_owned()))
}

/// `JSON.stringify(value)`; `None` where JavaScript answers `undefined`.
pub(crate) fn stringify(value: &Value) -> Option<String> {
    value
        .is_defined()
        .then(|| talia_json::stringify(&value.to_json()))
}
