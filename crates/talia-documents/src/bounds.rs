//! What a small hostile file can make a parse hold.

use std::fmt::Write as _;
use std::sync::Arc;

use crate::parse::{Context, WordStyles, xml};
use crate::stop::{Cancel, Stop};
use crate::word::{self, NotePart, Visibility};
use crate::xml::tree::{Child, ROOT, Tree};
use crate::{Error, Format, extract};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

fn parse(format: Format, source: &str) -> Result<Tree, Stop> {
    let cancel = Cancel::default();
    xml(source, &mut Context::new(format, &cancel))
}

fn descriptions(tree: &Tree) -> Vec<&Arc<str>> {
    tree.nodes()
        .iter()
        .filter_map(|node| node.image_description.as_ref())
        .collect()
}

#[test]
fn a_description_is_stored_once_however_many_pictures_show_it() {
    let long = "a".repeat(100_000);
    let pictures = "<pic:pic/>".repeat(1_000);
    let source = format!(
        r#"<w:p xmlns:w="{W}" xmlns:wp="{WP}" xmlns:pic="{PIC}"><w:drawing><wp:inline><wp:docPr descr="{long}"/><graphic><graphicData>{pictures}</graphicData></graphic></wp:inline></w:drawing></w:p>"#
    );
    let tree = parse(Format::Docx, &source).expect("parsed");
    let shown = descriptions(&tree);
    assert_eq!(shown.len(), 1_000);
    assert!(shown.iter().all(|it| Arc::ptr_eq(it, shown[0])));
}

#[test]
fn the_default_style_is_named_once_however_many_paragraphs_take_it() {
    let long = "s".repeat(100_000);
    let styles = format!(
        r#"<w:styles xmlns:w="{W}"><w:style w:type="paragraph" w:default="1" w:styleId="{long}"><w:rPr><w:vanish/></w:rPr></w:style></w:styles>"#
    );
    let cancel = Cancel::default();
    let mut context = Context {
        word_styles: WordStyles::Definitions,
        ..Context::new(Format::Docx, &cancel)
    };
    let styles = xml(&styles, &mut context).expect("parsed");
    let mut visibility = Visibility::new(&styles)
        .expect("read")
        .expect("a style hides");
    let paragraphs = "<w:p><w:r/></w:p>".repeat(1_000);
    let document = format!(r#"<w:body xmlns:w="{W}">{paragraphs}</w:body>"#);
    let mut context = Context {
        word_styles: WordStyles::Visibility(&mut visibility),
        ..Context::new(Format::Docx, &cancel)
    };
    xml(&document, &mut context).expect("parsed");
    let names = visibility.named_paragraphs();
    assert_eq!(names.len(), 1_000);
    assert!(names.iter().all(|it| Arc::ptr_eq(it, names[0])));
}

#[test]
fn a_note_of_repeated_cells_stops_at_the_budget() {
    // A paragraph holding a table of ten thousand rows of 512 cells, each
    // with a picture: a few hundred bytes of input.
    let source = r#"<footnote><p><tbl><tr number-rows-repeated="10000"><tc number-columns-repeated="512"><p><pic/></p></tc></tr></tbl></p></footnote>"#;
    let mut tree = parse(Format::Docx, source).expect("parsed");
    // The table is what a floating box holds, so the paragraph walks into it.
    let outer = tree.all(ROOT, &["p"], &[]).expect("searched")[0];
    let table = tree.all(ROOT, &["tbl"], &[]).expect("searched")[0];
    let holder = tree.push(crate::xml::tree::Node {
        name: "txbxContent".to_owned(),
        children: vec![Child::Node(table)],
        ..Default::default()
    });
    tree.node_mut(outer).children = vec![Child::Node(holder)];
    let picture = tree.all(table, &["pic"], &[]).expect("searched")[0];
    tree.node_mut(picture).image_description = Some("x".repeat(1_000).into());
    let note = tree.all(ROOT, &["footnote"], &[]).expect("searched")[0];

    let mut budget = word::NOTES_BUDGET;
    let mut body = Vec::new();
    let result = word::note_body(&tree, note, &mut budget, &mut body);
    assert_eq!(result, Err(Stop::Truncated));
    let held: usize = body
        .iter()
        .map(|part| match part {
            NotePart::Text(text) => text.len(),
            NotePart::Picture(_) => 512,
        })
        .sum();
    assert!(body.len() > 1_000, "{}", body.len());
    assert!(held <= word::NOTES_BUDGET, "{held}");
}

fn stored(tree: &Tree) -> usize {
    tree.nodes()
        .iter()
        .map(|node| {
            node.attrs.len()
                + node
                    .children
                    .iter()
                    .filter(|child| matches!(child, Child::Text(_)))
                    .count()
        })
        .sum()
}

#[test]
fn attributes_and_runs_of_text_are_bounded() {
    let attributes = (0..23).fold(String::new(), |mut all, n| {
        let _ = write!(all, r#" a:x{n}="1""#);
        all
    });
    let many = format!("<r>{}</r>", format!("<e{attributes}/>").repeat(30_000));
    let pieces = format!("<r>{}</r>", "<![CDATA[x]]>".repeat(1_100_000));
    for source in [&many, &pieces] {
        assert_eq!(parse(Format::Xlsx, source).err(), Some(Stop::NodeLimit));
        let cancel = Cancel::default();
        let mut context = Context {
            partial: true,
            ..Context::new(Format::Xlsx, &cancel)
        };
        let tree = xml(source, &mut context).expect("what was read stays");
        assert!(tree.node(ROOT).truncated);
        assert!(stored(&tree) <= 1_000_000, "{}", stored(&tree));
    }
    let one = (0..100_001).fold(String::from("<r"), |mut all, n| {
        let _ = write!(all, r#" x{n}="""#);
        all
    }) + "/>";
    assert_eq!(parse(Format::Xlsx, &one).err(), Some(Stop::NodeLimit));
}

#[test]
fn columns_share_a_style_and_slides_a_title() {
    let long = "s".repeat(100_000);
    let source =
        format!(r#"<worksheet><cols><col min="1" max="512" style="{long}"/></cols></worksheet>"#);
    let sheet = parse(Format::Xlsx, &source).expect("parsed");
    let styles = crate::xlsx::column_styles(&sheet).expect("read");
    let first = styles[0].as_ref().expect("styled");
    assert!(styles.iter().flatten().all(|it| Arc::ptr_eq(it, first)));
    assert_eq!(styles.iter().flatten().count(), 512);
}

#[test]
fn what_rich_text_defines_is_bounded() {
    let styles = (0..100_001).fold(String::from(r"{\rtf1{\stylesheet"), |mut all, n| {
        let _ = write!(all, r"\cs{n}");
        all
    }) + "}kept}";
    let fonts = (0..100_001).fold(String::from(r"{\rtf1{\fonttbl"), |mut all, n| {
        let _ = write!(all, r"\f{n}\fcharset2");
        all
    }) + "}kept}";
    for source in [styles, fonts] {
        let found = extract(source.as_bytes(), Format::Rtf, &Cancel::default());
        let text = found.expect("a notice");
        assert!(text.contains("truncated"), "{text}");
    }
    let nothing = extract(b"{\\rtf1 }", Format::Rtf, &Cancel::default());
    assert_eq!(nothing, Err(Error::NoText));
}
