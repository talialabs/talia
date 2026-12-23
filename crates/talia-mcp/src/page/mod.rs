//! What `html_render` does to a page before it is stored (`HtmlRender.ts`):
//! the file is read under upstream's rules, viewport heights are refused, the
//! theme bootstrap goes in first and local images are written into the page.
//! [`theme`] is the colours it is then drawn with.

mod files;
mod markup;
pub(crate) mod theme;

pub(crate) use files::Internal;

const MIB: u64 = 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 10 * MIB;
const MAX_PAGE_BYTES: u64 = 25 * MIB;

/// Why a page is not taken. The words are upstream's.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PageError {
    #[error(
        "{0} is not a readable HTML document. Pass an absolute path to a regular .html file that starts with <!doctype html> or <html>, or pass html instead."
    )]
    File(String),
    #[error("{0} does not exist. Write the file first or fix the path, or pass html instead.")]
    FileNotFound(String),
    #[error("{path} is {}; a page must be at most {}.", mib(*.size), mib(MAX_PAGE_BYTES))]
    FileTooLarge { path: String, size: u64 },
    #[error(
        "These local images could not be read: {}. Use absolute paths to existing image files, or remove them.",
        .0.join(", ")
    )]
    ImagesNotFound(Vec<String>),
    #[error(
        "Embed these images as data: URIs instead of local paths: {}. Only full-access threads may pass a local image path.",
        .0.join(", ")
    )]
    LocalImagesDenied(Vec<String>),
    #[error("{path} is {}; each local image must be at most {}.", mib(*.size), mib(MAX_IMAGE_BYTES))]
    ImageTooLarge { path: String, size: u64 },
    #[error(
        "With its images inlined the page is {}; the limit is {}. Use smaller images.",
        mib(*.0), mib(MAX_PAGE_BYTES)
    )]
    PageTooLarge(u64),
    #[error(
        "The page uses a viewport height unit ({0}). The frame grows to fit the page, so a size that follows the viewport makes it grow again and again. Let content set the height, or use fixed pixel heights."
    )]
    ViewportHeight(String),
    #[error("The HTML render could not be saved.")]
    Store,
}

impl PageError {
    /// The code `html_render` answers with (`toFailure`).
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::LocalImagesDenied(_) => "capability_denied",
            Self::Store => "orchestration_error",
            _ => "invalid_request",
        }
    }
}

/// Rounded up, so a size just over a limit never reads as the limit itself.
fn mib(bytes: u64) -> String {
    let tenths = (bytes * 10).div_ceil(MIB);
    format!("{}.{}", tenths / 10, tenths % 10) + " MiB"
}

/// A page with its bootstrap and images.
#[derive(Debug)]
pub(crate) struct Inlined {
    pub html: String,
    /// Local images that could not be read; the page still names them.
    pub missing: Vec<String>,
}

/// The first two steps of showing a page: refuse viewport heights, then put
/// the bootstrap and the local images in. `local_images`: whether the caller
/// may have files read for it. Blocks.
pub(crate) fn inline(html: &str, local_images: bool) -> Result<Inlined, PageError> {
    markup::reject_viewport_height(html)?;
    // The bootstrap goes in first so that looking for the head never runs
    // over inlined image data.
    files::inline_local_images(&markup::inject_bootstrap(html), local_images)
}

/// A page as `html_render` stores it: with every image it names. Blocks.
pub(crate) fn prepare(html: &str, local_images: bool) -> Result<String, PageError> {
    let inlined = inline(html, local_images)?;
    if inlined.missing.is_empty() {
        Ok(inlined.html)
    } else {
        Err(PageError::ImagesNotFound(inlined.missing))
    }
}

/// The page a path names. Blocks.
pub(crate) fn read_file(path: &str, internal: &Internal) -> Result<String, PageError> {
    files::read_page(path, internal)
}

#[cfg(test)]
mod tests;
