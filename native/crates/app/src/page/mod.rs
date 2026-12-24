//! The pages agents show, laid out, run and painted beside the app: the process that does it, and
//! what is said with it. The work itself is `talia-native-page`'s.

pub mod host;
pub mod wire;
pub mod worker;

use std::sync::Arc;

use talia_native_page::Fonts;

/// The fonts pages are set in: the app's own, and those of the system a page may name.
fn fonts() -> Fonts {
    if cfg!(target_os = "macos") {
        return Fonts::new([]);
    }
    let inter = (0..3).map(|weight| {
        let bytes: &[u8] = rune_text_fonts::fonts::default_fonts::native_inter_bytes(weight);
        Arc::from(bytes)
    });
    let mono = ["Liberation Mono", "DejaVu Sans Mono", "Noto Sans Mono"];
    Fonts::new(inter).with_generic(&["Inter"], &mono)
}
