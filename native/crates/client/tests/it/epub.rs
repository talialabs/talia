//! EPUB books: the invented one of the scenes, and odd and broken ones.

use talia_native_client::file_tools::epub::{Book, MAX_BYTES, Refused, is_book};
use talia_native_client::file_tools::{Viewer, viewer};

use crate::archive::zip;

/// Made by `harbour_book.py` beside it.
const HARBOUR: &[u8] = include_bytes!("../../../app/tests/data/harbour.epub");
const CONTAINER: &str =
    r#"<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>"#;

/// A book with this list, and these files beside it.
fn book(package: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let mut all = vec![
        ("META-INF/container.xml", CONTAINER.as_bytes(), true),
        ("book.opf", package.as_bytes(), true),
    ];
    let files = files
        .iter()
        .map(|&(name, text)| (name, text.as_bytes(), true));
    all.extend(files);
    zip(&all, false)
}

/// The list of a book whose chapters are these files.
fn package(chapters: &[&str], more: &str, spine: &str) -> String {
    let (mut items, mut turns) = (String::new(), String::new());
    for (at, file) in chapters.iter().enumerate() {
        let item =
            format!(r#"<item id="c{at}" href="{file}" media-type="application/xhtml+xml"/>"#);
        items.push_str(&item);
        turns.push_str(&format!(r#"<itemref idref="c{at}"/>"#));
    }
    format!(
        r#"<package unique-identifier="id"><metadata><identifier id="id">urn:uuid:00010203-0405-0607-0809-0a0b0c0d0e0f</identifier></metadata>
<manifest>{items}{more}</manifest><spine {spine}>{turns}</spine></package>"#
    )
}

fn read(bytes: Vec<u8>) -> Result<Book, Refused> {
    Book::read(bytes, MAX_BYTES)
}

fn refused(bytes: Vec<u8>) -> Refused {
    read(bytes).expect_err("it is refused")
}

/// The names of the table of contents, how far in each stands, and where it leads.
fn lines(book: &Book) -> Vec<(&str, usize, usize, Option<&str>)> {
    let lines = book.contents.iter();
    lines
        .map(|line| {
            (
                &*line.name,
                line.depth,
                line.chapter,
                line.anchor.as_deref(),
            )
        })
        .collect()
}

#[test]
fn a_book_has_its_chapters_its_contents_and_its_files() {
    assert!(is_book("Lamp.EPUB") && !is_book("epub"));
    assert_eq!(viewer("a/lamp.epub"), Some(Viewer::Book));
    let book = read(HARBOUR.to_vec()).expect("a book");
    assert_eq!(book.chapters.len(), 3);
    assert_eq!(
        lines(&book),
        [
            ("The Lamp", 0, 0, None),
            ("The Tide", 0, 1, None),
            ("Ebb", 1, 1, Some("ebb")),
            // It is in no table of contents.
            ("Chapter 3", 0, 2, None),
        ]
    );
    let page = book.page(0).expect("a chapter");
    assert_eq!(page.address, "OEBPS/text/one.xhtml");
    assert!(page.is_xml && page.is_plain && page.width.is_none());
    let picture = book.file("OEBPS/pictures/lamp.png").expect("a picture");
    assert!(picture.starts_with(b"\x89PNG"));
    let there = book.leads_to("OEBPS/text/two.xhtml#ebb");
    assert_eq!(there, Some((1, Some("ebb".to_owned()))));
    assert_eq!(book.leads_to("OEBPS/pictures/lamp.png"), None);
    // The next line stands before it: what none names is at its place.
    assert!(book.page(3).is_err());
}

#[test]
fn no_address_leads_out_of_a_book() {
    let files = [("a b.xhtml", "<html/>"), ("100%.xhtml", "<html/>")];
    let chapters = [
        "a%20b.xhtml",
        "100%.xhtml",
        "../../a%20b.xhtml",
        "/etc/passwd",
    ];
    let odd =
        r#"<item id="x" href="https://example.com/a.xhtml" media-type="application/xhtml+xml"/>"#;
    let book = read(book(&package(&chapters, odd, ""), &files)).expect("a book");
    // Above the top there is nothing, so that one is the first again; the last is not there.
    assert_eq!(book.chapters.len(), 3);
    for address in [
        "../../../etc/passwd",
        "/etc/passwd",
        "file:///etc/passwd",
        "https://example.com/a%20b.xhtml",
        "//example.com/a%20b.xhtml",
        "a%20b.xhtml%00",
        "",
    ] {
        assert_eq!(book.file(address), None, "{address}");
    }
    assert!(book.file("a%20b.xhtml").is_some());
}

#[test]
fn an_older_book_says_its_contents_in_an_ncx() {
    let ncx = r#"<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN" "ncx.dtd"><ncx><navMap>
<navPoint><navLabel><text>One &amp;
 all&nbsp;of it</text></navLabel><content src="one.xhtml"/>
<navPoint><navLabel><text>Within</text></navLabel><content src="one.xhtml#a%20b"/></navPoint></navPoint>
<navPoint><navLabel><text>Gone</text></navLabel><content src="gone.xhtml"/></navPoint></navMap></ncx>"#;
    let more = r#"<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#;
    let package = package(&["one.xhtml"], more, r#"toc="ncx""#);
    let book = read(book(
        &package,
        &[("one.xhtml", "<html/>"), ("toc.ncx", ncx)],
    ));
    let book = book.expect("a book");
    let one = "One & all of it";
    assert_eq!(
        lines(&book),
        [(one, 0, 0, None), ("Within", 1, 0, Some("a b"))]
    );
}

#[test]
fn a_book_that_chooses_colours_keeps_them() {
    let is_plain = |css: &str, html: &str| {
        let more = r#"<item id="s" href="a.css" media-type="text/css"/>"#;
        let package = package(&["one.xhtml"], more, "");
        let book = read(book(&package, &[("one.xhtml", html), ("a.css", css)]));
        book.expect("a book").page(0).expect("a chapter").is_plain
    };
    assert!(is_plain(
        "p{border-color:red;color: inherit}.color{margin:0}",
        "<p>x</p>"
    ));
    assert!(!is_plain("p{color:#000}", "<p>x</p>"));
    assert!(!is_plain("p{background : url(a.png)}", "<p>x</p>"));
    assert!(!is_plain("", "<style>p{color:red}</style>"));
    assert!(!is_plain("", "<p style='background-color:red'>x</p>"));
}

#[test]
fn a_picture_book_says_how_wide_its_pages_are() {
    let more = r#"<item id="p" href="p.png" media-type="image/png"/>"#;
    let list = package(&["one.xhtml"], more, "");
    let list = list
        .replace(
            "<metadata>",
            r#"<metadata><meta property="rendition:layout">pre-paginated</meta>"#,
        )
        .replace("</spine>", r#"<itemref idref="p" linear="no"/></spine>"#);
    let html =
        r#"<meta charset="utf-8"/><meta name="viewport" content="width = 1200, height=1600"/>"#;
    let book = read(book(&list, &[("one.xhtml", html), ("p.png", "x")])).expect("a book");
    assert_eq!(book.page(0).expect("a page").width, Some(1200));
    let picture = book.page(1).expect("a page");
    assert!(picture.html.contains("src=\"p.png\""), "{}", picture.html);
    assert!(!book.chapters[1].linear && book.first() == 0);
}

#[test]
fn scrambled_fonts_are_put_right_and_other_locks_are_said() {
    let locked = |way: &str| {
        format!(
            r#"<encryption><EncryptedData><EncryptionMethod Algorithm="{way}"/><CipherData>
<CipherReference URI="font.otf"/></CipherData></EncryptedData></encryption>"#
        )
    };
    let package = package(&["one.xhtml"], "", "");
    let with = |way: &str| {
        let lock = locked(way);
        let files = [
            ("one.xhtml", "<html/>"),
            ("font.otf", "\0\u{1}\u{2}\u{3}\u{4}"),
            ("META-INF/encryption.xml", &lock),
        ];
        read(book(&package, &files))
    };
    // The key is the book's UUID, whose bytes count up as those of this font do.
    let adobe = with("http://ns.adobe.com/pdf/enc#RC").expect("a book");
    assert_eq!(adobe.file("font.otf"), Some(vec![0; 5]));
    let idpf = with("http://www.idpf.org/2008/embedding").expect("a book");
    assert_ne!(idpf.file("font.otf"), adobe.file("font.otf"));
    let other = with("http://www.w3.org/2001/04/xmlenc#aes256-cbc");
    assert_eq!(other.expect_err("it is locked"), Refused::Locked);
    let files = [("one.xhtml", "<html/>"), ("META-INF/license.lcpl", "{}")];
    assert_eq!(refused(book(&package, &files)), Refused::Locked);
}

#[test]
fn a_broken_book_says_what_is_wrong() {
    assert_eq!(refused(b"PK".to_vec()), Refused::Damaged);
    assert_eq!(
        refused(zip(&[("a", b"", false)], false)),
        Refused::NoPackage
    );
    assert_eq!(refused(book("<package>", &[])), Refused::NoPackage);
    assert_eq!(refused(book("<package/>", &[])), Refused::ChapterCount);
    let empty = package(&["gone.xhtml"], "", "");
    assert_eq!(refused(book(&empty, &[])), Refused::NoChapters);
    let many = vec!["one.xhtml"; 4097];
    let many = book(&package(&many, "", ""), &[("one.xhtml", "<html/>")]);
    assert_eq!(refused(many), Refused::ChapterCount);
    let too_large = Book::read(HARBOUR.to_vec(), HARBOUR.len() - 1);
    assert_eq!(too_large.expect_err("it is too large"), Refused::TooLarge);
    // A file that stands for itself, and one that goes round.
    let round = r#"<item id="a" href="a.x" media-type="x/x" fallback="b"/>
<item id="b" href="b.x" media-type="x/x" fallback="a"/>"#;
    let round = package(&[], round, "").replace("</spine>", r#"<itemref idref="a"/></spine>"#);
    assert_eq!(
        refused(book(&round, &[("a.x", ""), ("b.x", "")])),
        Refused::NoChapters
    );
}

#[test]
fn a_list_that_grows_without_end_is_not_read() {
    let mut bomb = "<!DOCTYPE package [<!ENTITY a0 \"aaaaaaaaaa\">".to_owned();
    for at in 1..30 {
        let before = format!("&a{};", at - 1).repeat(10);
        bomb.push_str(&format!("<!ENTITY a{at} \"{before}\">"));
    }
    bomb.push_str("]><package>&a29;</package>");
    assert_eq!(refused(book(&bomb, &[])), Refused::NoPackage);
    let deep = "<a>".repeat(200_000);
    assert_eq!(refused(book(&deep, &[])), Refused::NoPackage);
    // One long text that is named over and over.
    let long = "a".repeat(1000);
    let flat = "&a;".repeat(10);
    let flat = format!("<!DOCTYPE package [<!ENTITY a \"{long}\">]><package a=\"{flat}\"/>");
    assert_eq!(refused(book(&flat, &[])), Refused::NoPackage);
    // Lists within lists, of which each would be gone through again.
    let nested = |depth: usize| {
        let (open, close) = ("<x>".repeat(depth), "</x>".repeat(depth));
        let package = package(&["one.xhtml"], &format!("{open}{close}"), "");
        read(book(&package, &[("one.xhtml", "<html/>")])).map(|_| ())
    };
    assert_eq!(nested(100), Ok(()));
    assert_eq!(nested(1000), Err(Refused::NoPackage));
}

#[test]
fn a_book_with_too_long_styles_keeps_the_colours_it_may_have() {
    let long = " ".repeat(5_000_000);
    let is_plain = |sheets: &[&str]| {
        let items = sheets.iter().enumerate();
        let items = items.map(|(at, sheet)| {
            format!(r#"<item id="s{at}" href="{sheet}" media-type="text/css"/>"#)
        });
        let package = package(&["one.xhtml"], &items.collect::<String>(), "");
        let files = [
            ("one.xhtml", "<p>x</p>"),
            ("a.css", &long),
            ("b.css", &long),
        ];
        let book = read(book(&package, &files)).expect("a book");
        assert_eq!(book.cost("a.css"), long.len());
        book.page(0).expect("a chapter").is_plain
    };
    // The same one counts once, however often it is named.
    assert!(is_plain(&["a.css"; 3]));
    assert!(!is_plain(&["a.css", "b.css"]));
}

#[test]
fn a_file_that_is_longer_than_it_says_is_not_unpacked() {
    let text = "x".repeat(4_000_000);
    let list = package(&["one.xhtml"], "", "");
    let mut bytes = book(&list, &[("one.xhtml", "<html/>"), ("long.css", &text)]);
    let long = (text.len() as u32).to_le_bytes();
    let central = (0..bytes.len() - 4)
        .rev()
        .find(|&at| bytes[at..at + 4] == long);
    let central = central.expect("the list says it");
    bytes[central..central + 4].copy_from_slice(&10u32.to_le_bytes());
    assert_eq!(read(bytes).expect("a book").file("long.css"), None);
}
