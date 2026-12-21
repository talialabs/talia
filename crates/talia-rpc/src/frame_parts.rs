//! Upstream's frame parts (`packages/shared/src/socketFrameParts.ts`): a
//! client that asks for them gets a long message as several, so that each
//! arrives within its liveness timeout on a slow link.

/// The most UTF-8 bytes of one part, its prefix included.
pub const PART_BYTES: usize = 48 * 1024;

/// Starts every part but the last. No JSON text starts with it.
pub const PART_PREFIX: char = '\u{1e}';

/// Splits as upstream's `splitSocketFrame` does, never inside a character.
#[must_use]
pub fn split_frame(frame: String, part_bytes: usize) -> Vec<String> {
    // Upstream's shortcut counts UTF-16 units, three bytes at most each.
    if frame.len() <= part_bytes && frame.encode_utf16().count() * 3 <= part_bytes {
        return vec![frame];
    }
    let prefix = PART_PREFIX.len_utf8();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut bytes = prefix;
    for (index, character) in frame.char_indices() {
        let size = character.len_utf8();
        if bytes + size > part_bytes {
            parts.push(format!("{PART_PREFIX}{}", &frame[start..index]));
            start = index;
            bytes = prefix;
        }
        bytes += size;
    }
    if start == 0 {
        parts.push(frame);
    } else {
        parts.push(frame[start..].to_owned());
    }
    parts
}
