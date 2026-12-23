//! The bounds of a picture taken on Linux (`resizeLinuxCapture`).

use crate::snapshot::Failure;

/// A larger file is not read.
pub const MAX_PNG_BYTES: u64 = 32 * 1024 * 1024;

/// The picture, no larger than the web app keeps one.
///
/// # Errors
/// What is not a PNG, or is too large a file.
pub fn fit(png: Vec<u8>) -> Result<Vec<u8>, Failure> {
    if png.len() as u64 > MAX_PNG_BYTES || crate::snapshot::png_size(&png).is_none() {
        return Err(Failure::Failed("not a picture that can be kept".to_owned()));
    }
    Ok(png)
}
