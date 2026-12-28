use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use talia_native_client::file_tools::font::{MAX_BYTES, Refused, is_font, sfnt, without_names};

/// A WOFF of the tables given, each with the length it says it unpacks to.
fn woff(tables: &[(&[u8; 4], &[u8], usize)]) -> Vec<u8> {
    let mut head = b"wOFF\x00\x01\x00\x00".to_vec();
    head.extend_from_slice(&[0; 4]);
    head.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    head.resize(44, 0);
    let mut data = Vec::new();
    let start = 44 + tables.len() * 20;
    for &(tag, content, said) in tables {
        let mut packer = ZlibEncoder::new(Vec::new(), Compression::default());
        packer.write_all(content).expect("packed");
        let packed = packer.finish().expect("packed");
        let packed = if packed.len() < content.len() {
            packed
        } else {
            content.to_vec()
        };
        head.extend_from_slice(tag);
        for four in [start + data.len(), packed.len(), said, 7] {
            head.extend_from_slice(&(four as u32).to_be_bytes());
        }
        data.extend_from_slice(&packed);
    }
    head.extend(data);
    head
}

#[test]
fn a_woff_is_unpacked_into_the_tables_of_a_font() {
    let long = vec![b'a'; 500];
    let font = sfnt(woff(&[(b"cmap", b"xyz", 3), (b"glyf", &long, 500)])).expect("a font");
    assert_eq!(
        &font[..12],
        b"\x00\x01\x00\x00\x00\x02\x00\x20\x00\x01\x00\x00"
    );
    // Each record: tag, checksum, where, how long.
    assert_eq!(&font[12..28], b"cmap\0\0\0\x07\0\0\0\x2c\0\0\0\x03");
    assert_eq!(&font[28..44], b"glyf\0\0\0\x07\0\0\0\x30\0\0\x01\xf4");
    assert_eq!(&font[44..48], b"xyz\0");
    assert_eq!(&font[48..], &long[..]);
}

#[test]
fn a_length_that_lies_is_refused() {
    let long = vec![0; 1 << 20];
    for said in [10, (1 << 20) + 1, usize::from(u16::MAX) << 16] {
        let refused = sfnt(woff(&[(b"glyf", &long, said)]));
        assert_eq!(refused, Err(Refused::Damaged), "{said}");
    }
    assert_eq!(sfnt(b"wOFF".to_vec()), Err(Refused::Damaged));
    assert_eq!(sfnt(vec![0; MAX_BYTES + 1]), Err(Refused::TooLarge));
}

#[test]
fn a_font_is_known_by_its_ending() {
    for name in ["a.ttf", "a.OTF", "a.woff", "a.woff2"] {
        assert!(is_font(name), "{name}");
    }
    for name in ["a.ttc", "ttf", "a.txt"] {
        assert!(!is_font(name), "{name}");
    }
}

#[test]
fn the_drawer_gets_no_collection_and_no_names() {
    let mut font = b"\x00\x01\x00\x00\x00\x02\x00\x20\x00\x01\x00\x00".to_vec();
    font.extend_from_slice(b"cmap\0\0\0\x07\0\0\0\x2c\0\0\0\x04");
    font.extend_from_slice(b"name\0\0\0\x07\0\0\0\x30\0\0\0\x04");
    font.extend_from_slice(b"mapsName");
    let tamed = without_names(font.clone()).expect("a font");
    // Only the length of the table of names is nothing: it stays where it is looked for.
    assert_eq!(&tamed[28..40], &font[28..40]);
    assert_eq!(&tamed[40..44], &[0; 4]);
    assert_eq!(&tamed[..28], &font[..28]);
    assert_eq!(&tamed[44..], &font[44..]);
    let collection = b"ttcf\x00\x01\x00\x00\x00\x00\x00\x01\x00\x00\x00\x10".to_vec();
    assert_eq!(without_names(collection), Err(Refused::Damaged));
    assert_eq!(without_names(b"OTTO".to_vec()), Err(Refused::Damaged));
}
