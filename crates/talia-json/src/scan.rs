//! Finding the next byte of a string that needs attention, eight at a time.

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGH: u64 = 0x8080_8080_8080_8080;

/// Non-zero when a byte of `word` is below `limit` (at most 128).
const fn has_less(word: u64, limit: u8) -> u64 {
    word.wrapping_sub(ONES * limit as u64) & !word & HIGH
}

const fn has_byte(word: u64, byte: u8) -> u64 {
    has_less(word ^ (ONES * byte as u64), 1)
}

/// The position of the first `"`, `\`, control byte or `extra` byte at or
/// after `from`, or the length.
pub(crate) fn find_special(bytes: &[u8], from: usize, extra: u8) -> usize {
    let mut at = from;
    while let Some(chunk) = bytes.get(at..at + 8) {
        let mut word = [0u8; 8];
        word.copy_from_slice(chunk);
        let word = u64::from_le_bytes(word);
        if has_less(word, 0x20)
            | has_byte(word, b'"')
            | has_byte(word, b'\\')
            | has_byte(word, extra)
            != 0
        {
            break;
        }
        at += 8;
    }
    while let Some(&byte) = bytes.get(at) {
        if byte < 0x20 || byte == b'"' || byte == b'\\' || byte == extra {
            break;
        }
        at += 1;
    }
    at.min(bytes.len())
}
