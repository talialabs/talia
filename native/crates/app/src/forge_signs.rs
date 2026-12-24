//! The mark of a source-control host before a link to it (`MarkdownLinkFavicon`). Rune draws the
//! globe, and GitHub's mark for github.com itself; the others are pictures here, drawn from the
//! web app's artwork by `assets/forges/make.mjs`.

use std::sync::OnceLock;

use rune::{Color, Pixels};
use talia_native_client::starts::pull::forge_of_domain;

/// A picture, and whether it is drawn in the colour of the link.
struct Mark {
    kind: &'static str,
    png: &'static [u8],
    painted: bool,
}

const MARKS: [Mark; 7] = [
    mark(
        "github",
        include_bytes!("../assets/forges/github.png"),
        true,
    ),
    mark(
        "cursor-origin",
        include_bytes!("../assets/forges/cursor-origin.png"),
        true,
    ),
    mark(
        "gitlab",
        include_bytes!("../assets/forges/gitlab.png"),
        false,
    ),
    mark(
        "gitcafe",
        include_bytes!("../assets/forges/gitcafe.png"),
        false,
    ),
    mark(
        "tanstack-source",
        include_bytes!("../assets/forges/tanstack-source.png"),
        true,
    ),
    mark(
        "forgejo",
        include_bytes!("../assets/forges/forgejo.png"),
        false,
    ),
    mark(
        "bitbucket",
        include_bytes!("../assets/forges/bitbucket.png"),
        false,
    ),
];

const fn mark(kind: &'static str, png: &'static [u8], painted: bool) -> Mark {
    Mark { kind, png, painted }
}

pub(crate) fn decoded(png: &[u8], paint: Option<[u8; 3]>) -> Option<Pixels> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut rgba).ok()?;
    if frame.color_type != png::ColorType::Rgba {
        return None;
    }
    rgba.truncate(frame.buffer_size());
    if let Some(paint) = paint {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[..3].copy_from_slice(&paint);
        }
    }
    Some(Pixels::from_rgba(frame.width, frame.height, rgba))
}

/// The mark before a link to `url`; `None` where Rune's globe stands. `link` is the colour of the
/// links of the theme that is `dark` or not. Each picture is decoded once, so that it keeps one
/// identity.
pub fn sign(url: &str, dark: bool, link: Color) -> Option<Pixels> {
    static DECODED: [OnceLock<[Option<Pixels>; 7]>; 2] = [OnceLock::new(), OnceLock::new()];
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host.split(':').next()?;
    let kind = forge_of_domain(host)?;
    let at = MARKS.iter().position(|mark| mark.kind == kind)?;
    // `#rrggbbaa`, in the sRGB a picture is in.
    let hex = link.hex();
    let part = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
    let paint = [part(1)?, part(3)?, part(5)?];
    let all = DECODED[usize::from(dark)].get_or_init(|| {
        MARKS
            .each_ref()
            .map(|mark| decoded(mark.png, mark.painted.then_some(paint)))
    });
    all[at].clone()
}
