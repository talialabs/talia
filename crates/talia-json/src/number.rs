//! `Number.prototype.toString`, as `JSON.stringify` writes numbers.

/// Whole numbers up to this magnitude are exact in a double.
pub(crate) const MAX_EXACT: u64 = 1 << 53;

/// `String(number)`: `1e+21`, `1e-7`, `0` for `-0`, `NaN`, `Infinity`.
#[must_use]
pub fn number_to_string(number: f64) -> String {
    ryu_js::Buffer::new().format(number).to_owned()
}

/// A double as `JSON.stringify` writes it: `null` unless finite.
pub(crate) fn write_f64(out: &mut Vec<u8>, number: f64) {
    if number.is_finite() {
        out.extend_from_slice(ryu_js::Buffer::new().format_finite(number).as_bytes());
    } else {
        out.extend_from_slice(b"null");
    }
}

/// An integer as upstream holds it: beyond 2^53 it is the nearest double.
pub(crate) fn write_i64(out: &mut Vec<u8>, number: i64) {
    if number.unsigned_abs() <= MAX_EXACT {
        out.extend_from_slice(itoa::Buffer::new().format(number).as_bytes());
    } else {
        #[allow(clippy::cast_precision_loss)]
        write_f64(out, number as f64);
    }
}

pub(crate) fn write_u64(out: &mut Vec<u8>, number: u64) {
    if number <= MAX_EXACT {
        out.extend_from_slice(itoa::Buffer::new().format(number).as_bytes());
    } else {
        #[allow(clippy::cast_precision_loss)]
        write_f64(out, number as f64);
    }
}
