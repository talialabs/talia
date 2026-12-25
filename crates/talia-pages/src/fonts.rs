//! The fonts pages are set in: as in the native app, Inter for what is read, and the system's for
//! what a page names. A server often has none at all, so there is one for code too.

use std::io::Read as _;
use std::sync::Arc;

use flate2::read::DeflateDecoder;
use talia_native_page::Fonts;

const PACKED: [&[u8]; 4] = [
    include_bytes!("../data/fonts/Inter-Regular.ttf.deflate"),
    include_bytes!("../data/fonts/Inter-Medium.ttf.deflate"),
    include_bytes!("../data/fonts/Inter-SemiBold.ttf.deflate"),
    include_bytes!("../data/fonts/IBMPlexMono-Regular.ttf.deflate"),
];

pub(crate) fn fonts() -> Fonts {
    // A Mac's own are what the app takes there.
    if cfg!(target_os = "macos") {
        return Fonts::new([]);
    }
    let files = PACKED.into_iter().filter_map(|packed| {
        let mut file = Vec::new();
        DeflateDecoder::new(packed).read_to_end(&mut file).ok()?;
        Some(Arc::<[u8]>::from(file))
    });
    let mono = [
        "Liberation Mono",
        "DejaVu Sans Mono",
        "Noto Sans Mono",
        "IBM Plex Mono",
    ];
    Fonts::new(files).with_generic(&["Inter"], &mono)
}
