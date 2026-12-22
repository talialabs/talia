//! The first complete PNG in what a screenshot command printed
//! (`@t3tools/shared/png`): `adb exec-out screencap -p` can put warnings around
//! the image.

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

pub fn extract(bytes: &[u8]) -> Option<&[u8]> {
    let start = bytes.windows(8).position(|window| window == SIGNATURE)?;
    let mut chunk = start + 8;
    while chunk + 12 <= bytes.len() {
        let length = u32::from_be_bytes(bytes.get(chunk..chunk + 4)?.try_into().ok()?);
        let end = chunk.checked_add(12 + usize::try_from(length).ok()?)?;
        if end > bytes.len() {
            return None;
        }
        if bytes.get(chunk + 4..chunk + 8) == Some(b"IEND") {
            return bytes.get(start..end);
        }
        chunk = end;
    }
    None
}
