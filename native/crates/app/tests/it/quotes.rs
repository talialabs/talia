//! Quoting a part of an answer into a reply.

use crate::{scene, settle};

#[test]
fn paths() {
    let mut runtime = scene("cite");
    runtime.update(|_, tx| tx.select_all_text("text:source"));
    settle(&mut runtime);
    println!("{:?}", runtime.selected_text());
    panic!("{:?}", runtime.state.main().and_then(|main| main.citable()));
}
