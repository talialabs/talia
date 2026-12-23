//! A PDF in the file view: made-up pages for its pictures and tests.

use std::fmt::Write as _;

use rune::TextEdit;

use crate::app::App;
use crate::scenes::{Scene, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("pdf", |app| manual(app, false)),
    ("pdf-dark", |app| manual(app, true)),
    ("pdf-find", |app| find(app, false)),
    ("pdf-find-dark", |app| find(app, true)),
    ("pdf-locked", |app| locked(app, false)),
    ("pdf-locked-dark", |app| locked(app, true)),
];

const LOCKED: &[u8] = include_bytes!("../tests/data/locked.pdf");

/// The manual of the made-up lamp.
pub const MANUAL: &[&[&str]] = &[
    &[
        "The lamp of the lighthouse",
        "It is lit at dusk and put out at dawn.",
        "In fog the horn sounds with it, and the lamp",
        "turns once in eight seconds.",
        "",
        "Trim the wick each morning. Wipe the glass",
        "with a dry cloth; salt leaves a film that halves",
        "how far the lamp is seen.",
    ],
    &[
        "Oil",
        "A full tank burns for fourteen hours.",
        "Fill it by day, never while the lamp is lit.",
    ],
    &["The horn", "Test it on Mondays, at noon."],
];

/// A PDF of A5 pages in Helvetica, with a line under each page's first line.
#[must_use]
pub fn made(pages: &[&[&str]]) -> Vec<u8> {
    made_sized(pages, 420, 595)
}

/// [`made`] with pages of this size, in points.
#[must_use]
pub fn made_sized(pages: &[&[&str]], width: u32, height: u32) -> Vec<u8> {
    let mut objects: Vec<String> = vec!["<< /Type /Catalog /Pages 2 0 R >>".into()];
    let kids: Vec<String> = (0..pages.len())
        .map(|page| format!("{} 0 R", 4 + page * 2))
        .collect();
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    ));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for (page, lines) in pages.iter().enumerate() {
        let mut drawn = String::new();
        for (at, line) in lines.iter().enumerate() {
            let (size, down) = if at == 0 {
                (20, 520)
            } else {
                (12, 500 - at * 18)
            };
            let line = line
                .replace('\\', "\\\\")
                .replace('(', "\\(")
                .replace(')', "\\)");
            // Writing to a string cannot fail.
            let _ = writeln!(drawn, "BT /F {size} Tf 40 {down} Td ({line}) Tj ET");
        }
        drawn.push_str("0.8 0.5 0.1 RG 2 w 40 510 m 380 510 l S\n");
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Contents {} 0 R \
             /Resources << /Font << /F 3 0 R >> >> >>",
            5 + page * 2
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{drawn}\nendstream",
            drawn.len()
        ));
    }
    let mut out = String::from("%PDF-1.7\n");
    let mut offsets = Vec::new();
    for (number, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        let _ = write!(out, "{} 0 obj\n{object}\nendobj\n", number + 1);
    }
    let table = out.len();
    let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        let _ = writeln!(out, "{offset:010} 00000 n ");
    }
    let _ = write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
        objects.len() + 1
    );
    out.into_bytes()
}

fn manual(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_project_file("docs/manual.pdf", None, true);
    main.keep_pdf_of("docs/manual.pdf", made(MANUAL));
}

/// One that wants its password.
fn locked(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_project_file("docs/manual.pdf", None, true);
    main.keep_pdf_of("docs/manual.pdf", LOCKED.to_vec());
}

/// With a word looked for, and a line marked.
fn find(app: &mut App, dark: bool) {
    manual(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.pdf_mark(0, 40.0, 111.0, true);
    main.pdf_mark(0, 200.0, 111.0, false);
    if main.open_pdf_find() {
        if let Some(input) = main.pdf_find_input() {
            *input = TextEdit::new("lamp");
            input.focused = true;
        }
        main.pdf_search();
    }
}
