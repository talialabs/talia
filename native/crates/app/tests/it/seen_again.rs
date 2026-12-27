//! Coming back to a window that was covered, minimised or hidden: its pictures.

use rune::Runtime;
use talia_native::app::App;

use crate::{FRAME, scene, settle};

/// Every picture of the frame drawn last: where, and the mean of its dots in what is uploaded.
fn pictures(runtime: &Runtime<App>) -> Vec<([i32; 4], [u32; 4])> {
    let mut pages = std::collections::HashMap::new();
    let mut all = Vec::new();
    for one in &runtime.instances {
        if format!("{:?}", one.kind()) != "Some(Image)" {
            continue;
        }
        let page = one.params[0] as usize;
        let rgba = pages
            .entry(page)
            .or_insert_with(|| runtime.images.read_page_rgba(page));
        let across = runtime.images.pages[page].width as usize;
        let [left, top, width, height] = one.uv.map(|side| side as usize);
        let mut sum = [0_u64; 4];
        for line in top..top + height {
            for dot in left..left + width {
                for (part, sum) in sum.iter_mut().enumerate() {
                    *sum += u64::from(*rgba.get((line * across + dot) * 4 + part).unwrap_or(&0));
                }
            }
        }
        let dots = (width * height).max(1) as u64;
        all.push((
            one.rect.map(|side| side as i32),
            sum.map(|sum| (sum / dots) as u32),
        ));
    }
    all
}

/// Rune lets go of every picture while nobody sees the window. The first frame after that has them
/// all again: icons of the list and pictures of the chat.
#[test]
fn the_first_frame_after_coming_back_has_every_picture() {
    for (name, least) in [
        ("icons-two-machines-drawn-dark", 7),
        ("sent-pictures", 3),
        ("answer-pictures", 2),
    ] {
        let mut runtime = scene(name);
        settle(&mut runtime);
        let before = pictures(&runtime);
        assert!(before.len() >= least, "{name} has {}", before.len());
        assert!(
            before.iter().all(|(_, mean)| mean[3] > 0),
            "{name}: {before:?}"
        );
        runtime.set_live_visible(false);
        runtime.rest();
        assert!(runtime.images.pages.is_empty(), "{name} lets go of them");
        runtime.set_live_visible(true);
        runtime.frame(FRAME);
        assert_eq!(pictures(&runtime), before, "{name}");
    }
}
