use std::io::Cursor;

use png::{BitDepth, ColorType, Decoder, Encoder, Transformations};
use serde_json::json;

use super::{Fit, shrink};

const FIT: Fit = Fit {
    width: 960,
    height: 960,
};

/// A picture of what `pixel` says of each place.
fn png<const N: usize>(
    (width, height): (u32, u32),
    more: impl FnOnce(&mut Encoder<'_, &mut Vec<u8>>),
    pixel: impl Fn(u32, u32) -> [u8; N],
) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = Encoder::new(&mut file, width, height);
    encoder.set_color(match N {
        1 => ColorType::Grayscale,
        2 => ColorType::GrayscaleAlpha,
        3 => ColorType::Rgb,
        _ => ColorType::Rgba,
    });
    encoder.set_depth(BitDepth::Eight);
    more(&mut encoder);
    let data: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| pixel(x, y))
        .collect();
    let mut writer = encoder.write_header().expect("a header");
    writer.write_image_data(&data).expect("its pixels");
    writer.finish().expect("its end");
    file
}

/// Its size, its kind and its pixels.
fn read(file: &[u8]) -> ((u32, u32), ColorType, Vec<u8>) {
    let mut decoder = Decoder::new(Cursor::new(file));
    decoder.set_transformations(Transformations::IDENTITY);
    let mut reader = decoder.read_info().expect("a PNG");
    let mut pixels = vec![0; reader.output_buffer_size().expect("its size")];
    let info = reader.next_frame(&mut pixels).expect("its pixels");
    ((info.width, info.height), info.color_type, pixels)
}

fn small(file: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    shrink(Cursor::new(file), Fit { width, height })
}

#[test]
fn a_room_is_two_sides_of_a_sensible_size() {
    let fit = Fit::of(&json!({ "width": 1200, "height": 768 }));
    let there = Fit {
        width: 1200,
        height: 768,
    };
    assert_eq!(fit, Some(there));
    for wrong in [
        json!(null),
        json!("960"),
        json!({ "width": 960 }),
        json!({ "width": 960, "height": 0 }),
        json!({ "width": 960, "height": 5000 }),
        json!({ "width": -1, "height": 960 }),
        json!({ "width": 96.5, "height": 960 }),
    ] {
        assert_eq!(Fit::of(&wrong), None, "{wrong}");
    }
}

#[test]
fn the_shape_stays_and_nothing_grows() {
    assert_eq!(FIT.size_of(2878, 1799), Some((960, 600)));
    assert_eq!(FIT.size_of(1000, 4000), Some((240, 960)));
    assert_eq!(FIT.size_of(32_000, 3), Some((960, 1)));
    assert_eq!(FIT.size_of(960, 960), None);
    assert_eq!(FIT.size_of(961, 400), Some((960, 400)));
    assert_eq!(FIT.size_of(300, 200), None);
}

#[test]
fn a_colour_stays_what_it_is() {
    let file = png((301, 199), |_| (), |_, _| [10, 128, 251]);
    let (size, color, pixels) = read(&small(&file, 100, 100).expect("a copy"));
    assert_eq!((size, color), ((100, 66), ColorType::Rgb));
    assert!(
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .all(|pixel| *pixel == [10, 128, 251])
    );
}

#[test]
fn each_pixel_is_the_light_of_what_it_covers() {
    // Half of the light of white is 188 and not 128.
    let board = png(
        (128, 128),
        |_| (),
        |x, y| [if (x + y) % 2 == 0 { 255 } else { 0 }],
    );
    let (size, color, pixels) = read(&small(&board, 64, 64).expect("a copy"));
    assert_eq!((size, color), ((64, 64), ColorType::Grayscale));
    assert!(pixels.iter().all(|value| *value == 188), "{pixels:?}");
    // Three as two: the one in the middle is shared.
    let bars = png((48, 48), |_| (), |x, _| [if x % 3 == 1 { 255 } else { 0 }]);
    let (_, _, pixels) = read(&small(&bars, 32, 32).expect("a copy"));
    assert!(pixels.iter().all(|value| *value == 156), "{pixels:?}");
}

#[test]
fn what_is_not_seen_gives_no_colour_to_what_is() {
    // Red beside what is clear, which is green under it.
    let file = png(
        (64, 64),
        |_| (),
        |x, _| {
            if x % 2 == 0 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 0]
            }
        },
    );
    let (_, color, pixels) = read(&small(&file, 32, 32).expect("a copy"));
    assert_eq!(color, ColorType::Rgba);
    assert_eq!(pixels[..4], [255, 0, 0, 128]);
    // One that is seen everywhere needs no word on that.
    let file = png((64, 64), |_| (), |_, _| [1, 2, 3, 255]);
    let (_, color, pixels) = read(&small(&file, 32, 32).expect("a copy"));
    assert_eq!((color, &pixels[..3]), (ColorType::Rgb, &[1, 2, 3][..]));
}

#[test]
fn colours_of_a_list_become_colours() {
    let mut file = Vec::new();
    let mut encoder = Encoder::new(&mut file, 64, 64);
    encoder.set_color(ColorType::Indexed);
    encoder.set_depth(BitDepth::One);
    encoder.set_palette(vec![9, 8, 7, 200, 100, 50]);
    let mut writer = encoder.write_header().expect("a header");
    writer.write_image_data(&[0xff; 64 * 8]).expect("pixels");
    writer.finish().expect("its end");
    let (_, color, pixels) = read(&small(&file, 32, 32).expect("a copy"));
    assert_eq!((color, &pixels[..3]), (ColorType::Rgb, &[200, 100, 50][..]));
}

#[test]
fn what_it_says_of_its_colours_and_its_way_up_goes_along() {
    let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let gamma = png::ScaledFloat::new(0.5);
    let mut file = png(
        (64, 32),
        |encoder| encoder.set_source_gamma(gamma),
        |_, _| [7],
    );
    // Before the pixels: after the signature, the header and the gamma.
    let mut chunk = Vec::new();
    chunk.extend(u32::try_from(exif.len()).expect("short").to_be_bytes());
    chunk.extend(b"eXIf");
    chunk.extend(exif);
    let mut sum = flate2::Crc::new();
    sum.update(&chunk[4..]);
    chunk.extend(sum.sum().to_be_bytes());
    file.splice(33..33, chunk);
    let copy = small(&file, 32, 32).expect("a copy");
    let reader = Decoder::new(Cursor::new(&copy)).read_info().expect("a PNG");
    let info = reader.info();
    assert_eq!(info.size(), (32, 16));
    assert_eq!(info.source_gamma, Some(gamma));
    assert_eq!(info.exif_metadata.as_deref(), Some(&exif[..]));
}

#[test]
fn what_cannot_be_shrunk_is_sent_as_it_is() {
    let file = png((200, 200), |_| (), |x, _| [u8::try_from(x).unwrap_or(0)]);
    assert!(small(&file, 100, 100).is_some());
    assert!(small(&file, 200, 200).is_none(), "it is no larger");
    assert!(small(b"\xff\xd8\xff\xe0 no PNG", 100, 100).is_none());
    assert!(small(b"", 100, 100).is_none());
    assert!(
        small(&file[..file.len() / 2], 100, 100).is_none(),
        "half of one"
    );
    assert!(
        small(&file[..file.len() - 12], 100, 100).is_none(),
        "no end"
    );
    let moving = png(
        (200, 200),
        |encoder| encoder.set_animated(1, 0).expect("frames"),
        |_, _| [1],
    );
    assert!(small(&moving, 100, 100).is_none(), "it moves");
    // Its header alone says that it comes in passes.
    let mut passes = file.clone();
    passes[28] = 1;
    let mut sum = flate2::Crc::new();
    sum.update(&passes[12..29]);
    passes.splice(29..33, sum.sum().to_be_bytes());
    assert!(small(&passes, 100, 100).is_none(), "it comes in passes");
}

#[test]
fn a_header_that_promises_too_much_is_believed_and_nothing_else_is_read() {
    for (width, height) in [(20_000_u32, 20_000_u32), (40_000, 10), (u32::MAX >> 1, 1)] {
        let mut file = png((20, 20), |_| (), |_, _| [1]);
        file.splice(16..20, width.to_be_bytes());
        file.splice(20..24, height.to_be_bytes());
        let mut sum = flate2::Crc::new();
        sum.update(&file[12..29]);
        file.splice(29..33, sum.sum().to_be_bytes());
        assert!(small(&file, 100, 100).is_none(), "{width} x {height}");
    }
}

/// `screenshot` of `bench/apps/media.mjs`: lines, and noise as high as makes the file about so large.
fn screenshot(n: u32, bytes: u32) -> Vec<u8> {
    let width = 1600 + (n % 4) * 426;
    let height = (width * 10 + 8) / 16;
    let noisy = height - (height - 200).min((bytes * 10 / width + 13) / 27);
    let mut seed = n;
    let mut made = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let line = if x % 80 < 2 || y % 60 < 2 { 40 } else { 0 };
            made.push([200 - n * 6, 120 + n * 5, 220].map(|base| {
                let mut noise = 0;
                if y >= noisy {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
                    noise = (seed >> 16) % 10;
                }
                u8::try_from(base - line + noise).expect("a colour")
            }));
        }
    }
    let at = |x: u32, y: u32| made[usize::try_from(y * width + x).expect("a place")];
    png((width, height), |_| (), at)
}

/// The app asks for these three when it opens the bench's thread of pictures; T3 Code gets two of them
/// whole, 1.4 MB with what else comes.
#[test]
fn the_pictures_that_a_thread_opens_with_are_small() {
    let sent = Fit {
        width: 1200,
        height: 768,
    };
    let of = [
        (10, 1_000_000, sent),
        (19, 2_120_000, FIT),
        (20, 1_000_000, FIT),
    ];
    let sizes = of.map(|(n, bytes, fit)| {
        let copy = shrink(Cursor::new(screenshot(n, bytes)), fit).expect("a copy");
        copy.len()
    });
    println!("{sizes:?}");
    assert!(sizes.iter().sum::<usize>() < 700_000, "{sizes:?}");
}
