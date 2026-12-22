//! Upstream's worker against this one over the same files: the cases of
//! `tests/it/cases`, recorded by `tests/upstream/record.sh`.

use std::collections::BTreeMap;

use crate::stop::Cancel;
use crate::zip::Archive;
use crate::{Format, extract};

fn entries(data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = Archive::open(data).expect("the cases are an archive");
    let mut found = BTreeMap::new();
    while let Some(entry) = archive.next_entry().expect("a readable entry") {
        let content = archive
            .content(&entry, &Cancel::default())
            .expect("a readable entry");
        found.insert(entry.name, content);
    }
    found
}

/// Cases that need what is not built: OpenDocument formulas are MathML, which
/// comes with EPUB.
const NOT_YET: [&str; 2] = ["a308105607f035bc", "448c76911036cce3"];

fn check(extension: &str, cases: &[u8]) {
    let format = Format::of(extension).expect("a known format");
    let entries = entries(cases);
    let mut wrong = Vec::new();
    let mut total = 0;
    for (name, data) in &entries {
        let Some(case) = name.strip_suffix(&format!(".{extension}")) else {
            continue;
        };
        if NOT_YET.contains(&case) {
            continue;
        }
        total += 1;
        let expected = entries
            .get(&format!("{case}.txt"))
            .map(|text| String::from_utf8_lossy(text).into_owned());
        assert!(expected.is_some() || entries.contains_key(&format!("{case}.failed")));
        let found = extract(data, format, &Cancel::default()).ok();
        if found != expected {
            let show = |text: &Option<String>| {
                text.as_ref().map(|it| {
                    let at = expected
                        .as_deref()
                        .zip(found.as_deref())
                        .map_or(0, |(a, b)| {
                            a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count()
                        });
                    let from: String = it.chars().skip(at.saturating_sub(40)).take(160).collect();
                    format!("{} chars, at {at}: {from:?}", it.chars().count())
                })
            };
            wrong.push(format!(
                "{name}\n  upstream: {:?}\n  here:     {:?}",
                show(&expected),
                show(&found)
            ));
        }
    }
    assert!(total > 0);
    assert!(
        wrong.is_empty(),
        "{} of {total} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn word_documents_read_as_upstream_reads_them() {
    check("docx", include_bytes!("../tests/it/cases/docx.zip"));
}

#[test]
fn workbooks_read_as_upstream_reads_them() {
    check("xlsx", include_bytes!("../tests/it/cases/xlsx.zip"));
}

#[test]
fn presentations_read_as_upstream_reads_them() {
    check("pptx", include_bytes!("../tests/it/cases/pptx.zip"));
}

#[test]
fn open_documents_read_as_upstream_reads_them() {
    check("odt", include_bytes!("../tests/it/cases/odt.zip"));
    check("ods", include_bytes!("../tests/it/cases/ods.zip"));
    check("odp", include_bytes!("../tests/it/cases/odp.zip"));
}

#[test]
fn rich_text_reads_as_upstream_reads_it() {
    check("rtf", include_bytes!("../tests/it/cases/rtf.zip"));
}

#[test]
fn ipynb_as_upstream_reads_it() {
    check("ipynb", include_bytes!("../tests/it/cases/ipynb.zip"));
}
