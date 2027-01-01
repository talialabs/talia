//! Broadcast mode paints over what is drawn, also in what is built later. The app's sources are read.

use std::fs;
use std::path::Path;

use crate::wake_keys::sources;

/// What builds a part of the screen after `lib.rs` has walked it, so the walk
/// does not reach it, and what gives it to the walk.
const LATE: [(&[&str], &[&str], &str); 3] = [
    (
        &[
            ".virtual_rows(",
            "memo(",
            "memo_with_hash(",
            "memo_unverified(",
        ],
        &["broadcast_view::rows(", "broadcast_view::shown("],
        "wrap the builder of rows in `broadcast_view::rows`, and what a `memo` builds in \
         `broadcast_view::shown`, with `broadcast_view::on` in what the memo depends on",
    ),
    (
        &["DiffView::new("],
        &["broadcast_view::line("],
        "give the list `.text_highlights` with `broadcast_view::line` of the line's text",
    ),
    (
        &["Markdown::new(", "tables::markdown("],
        &["typeset(", "broadcast_view::written("],
        "pass the Markdown through `Look::typeset`, which keeps its blocks out of memos while the \
         switch is on",
    ),
];

/// The files that may have more of the first than of the second, how often, and why.
const KNOWN: &[(&str, usize, &str)] = &[
    (
        "broadcast_view.rs",
        2,
        "`has_memo`, which asks and builds nothing, and `kept`, which has none while the switch is on",
    ),
    (
        "tables.rs",
        2,
        "`markdown`, whose callers typeset what it builds",
    ),
];

/// Broadcast mode paints over what is drawn, and a row that is built later is
/// painted over only where its builder says so. The sources are read, so that a
/// new list cannot forget it.
#[test]
fn every_list_that_is_built_later_is_painted_over_too() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let mut files = Vec::new();
    sources(&folder, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        // A call can be on several lines.
        let text: String = text.split_whitespace().collect();
        let count = |of: &[&str]| -> usize { of.iter().map(|one| text.matches(one).count()).sum() };
        let name = file.strip_prefix(&folder).expect("a file of the app");
        let name = name.to_string_lossy().replace('\\', "/");
        let known = KNOWN.iter().find(|(file, ..)| *file == name);
        let known = known.map_or(0, |(_, count, _)| *count);
        for (late, masked, write) in LATE {
            let more = count(late).saturating_sub(count(masked));
            if more > known {
                wrong.push(format!("{name}: {more} not painted over: {write}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{wrong:#?}\nor say in KNOWN why the file needs none"
    );
}
