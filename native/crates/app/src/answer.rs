//! An answer with collapsible parts (`MarkdownDetails`): where its texts are, and the parts as they
//! stand open or closed. Every text, shown or not, has its number in the order it is written, and
//! the keys and the places of quotes count by it.

use rune::{El, Tx, col, el, icon, row, text};
use talia_native_client::details::{Piece, pieces};

use crate::app::App;
use crate::icons;
use crate::look::{Look, PARAGRAPH, SMALL_MEDIUM};
use crate::tables::{self, Part};

/// The texts of an answer, each a slice of it, in order.
pub fn texts(words: &str) -> Vec<&str> {
    let mut all = Vec::new();
    collect(words, 0, &mut all);
    all
}

fn collect<'a>(words: &'a str, level: usize, all: &mut Vec<&'a str>) {
    for piece in pieces(words, level) {
        match piece {
            Piece::Words(words) => all.extend(tables::parts(words).iter().map(|part| part.words)),
            Piece::Details { body, .. } => collect(body, level + 1, all),
        }
    }
}

/// Which parts of one answer were pressed.
pub struct Folds<'a> {
    pub look: &'a Look,
    pub id: &'a str,
    pub toggled: u64,
    /// Every part is shown open.
    pub all: bool,
}

/// The answer's texts, drawn by `text`, inside its collapsible parts.
pub fn parts(words: &str, folds: &Folds, text: &impl Fn(usize, &Part) -> El) -> Vec<El> {
    walk((words, 0), folds, text, &mut (0, 0), true)
}

/// `level` is how many parts the words are in; `count` numbers the texts and the parts that went
/// before.
fn walk(
    (words, level): (&str, usize),
    folds: &Folds,
    draw: &impl Fn(usize, &Part) -> El,
    count: &mut (usize, usize),
    shown: bool,
) -> Vec<El> {
    let mut drawn = Vec::new();
    for piece in pieces(words, level) {
        match piece {
            Piece::Words(words) => {
                for part in tables::parts(words) {
                    if shown {
                        drawn.push(draw(count.0, &part));
                    }
                    count.0 += 1;
                }
            }
            Piece::Details {
                open,
                summary,
                body,
            } => {
                let number = count.1;
                count.1 += 1;
                let bit = 1 << (number % 64);
                let open = folds.all || open != (folds.toggled & bit != 0);
                let body = walk((body, level + 1), folds, draw, count, shown && open);
                if shown {
                    drawn.push(one(folds, number, bit, open, summary, body));
                }
            }
        }
    }
    drawn
}

fn one(folds: &Folds, number: usize, bit: u64, open: bool, summary: String, body: Vec<El>) -> El {
    let look = folds.look;
    let item = folds.id.to_owned();
    let line = || el().h(1.0).fill(look.edge);
    let sign = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let head = row()
        .key("summary")
        .py(8.0)
        .gap(8.0)
        .items_center()
        .role("button")
        .focusable(true)
        .label(summary.clone())
        .expanded(open)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                *main.details.entry(item.clone()).or_default() ^= bit;
            }
        })
        .child(icon(sign, 14.0).color(look.muted))
        .child(text(summary).font(SMALL_MEDIUM).color(look.text).min_w(0.0));
    col()
        .key(format!("details-{number}"))
        .my(PARAGRAPH / 2.0)
        .child(line())
        .child(head)
        .children(open.then(|| col().key("body").pl(22.0).pb(12.0).children(body)))
        .child(line())
}
