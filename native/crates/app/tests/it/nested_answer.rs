//! An answer whose Markdown nests without end is drawn, and does not end the app.

use rune_kit::markdown::{Block, parse};
use talia_native_client::thread::Kind;

use super::*;

const FORMS: [(&str, &str); 4] = [("> ", ""), ("- ", ""), ("> - ", ""), ("*a ", " a*")];

fn nested((open, close): (&str, &str), levels: usize) -> String {
    let (open, close) = (open.repeat(levels), close.repeat(levels));
    format!("Before\n\n{open}deep words{close}\n\nAfter")
}

/// What Rune does for the app on a thread of its own is done on 2 MiB of stack.
#[test]
fn markdown_nested_without_end_is_parsed() {
    let parsing = std::thread::Builder::new().stack_size(2 << 20);
    let parsing = parsing.spawn(|| {
        for form in FORMS {
            let blocks = parse(&nested(form, 100_000));
            let ends = [blocks.first(), blocks.last()];
            assert!(ends.iter().all(|one| matches!(one, Some(Block::Para(_)))));
            assert!(blocks.len() > 2);
        }
    });
    parsing.expect("started").join().expect("no overflow");
}

/// Drawing is the main thread's, which has 8 MiB. Far fewer levels than above, but far more than
/// are drawn inside each other: the rest is text, and 100,000 of it are only slow to lay out.
#[test]
fn an_answer_nested_without_end_is_drawn() {
    let drawing = std::thread::Builder::new().stack_size(8 << 20);
    let drawing = drawing.spawn(|| {
        for form in FORMS {
            let mut runtime = scene("links-math");
            let main = runtime.state.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
            let mut items = thread.items.to_vec();
            let answer = std::sync::Arc::make_mut(items.last_mut().expect("the answer"));
            let Kind::Assistant { text, .. } = &mut answer.kind else {
                panic!("the last row is the answer");
            };
            *text = nested(form, 2_000);
            thread.items = items.into();
            view.thread = Some(thread.into());
            main.show_at_once(view);
            settle(&mut runtime);
            let words = runtime.elements().into_iter().filter_map(|one| one.text);
            let words: Vec<String> = words.map(|one| one.to_string()).collect();
            assert!(words.iter().any(|one| one == "After"), "{form:?}");
        }
    });
    drawing.expect("started").join().expect("no overflow");
}
