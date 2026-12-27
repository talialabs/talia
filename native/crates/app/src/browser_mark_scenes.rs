//! Made-up data for pictures of marking a live page.

use serde_json::json;
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser::{Act, Button};

use crate::app::App;
use crate::app::browser_mark::MarkTool;
use crate::{browser_scenes, scenes};

/// A page with its button selected and a box round it, a line, and a word about the button.
pub fn marking(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.toggle_element_pick(scenes::NOW);
    browser_scenes::seen(main, Seen::Said(json!({"type": "picking", "many": true})));
    browser_scenes::seen(
        main,
        Seen::Said(json!({"type": "selection", "elements": [{"id": "element_1",
            "rect": {"x": 40, "y": 420, "width": 170, "height": 44}}]})),
    );
    let drawn = |main: &mut crate::app::Main, tool, points: &[(f64, f64)]| {
        main.take_mark_tool(tool);
        let last = points.len() - 1;
        for (number, at) in points.iter().enumerate() {
            let act = match number {
                0 => Act::Down,
                n if n == last => Act::Up,
                _ => Act::Move,
            };
            main.mark_pointer(act, *at, Button::Left);
        }
    };
    let wave: Vec<(f64, f64)> = (0..=20)
        .map(|step| {
            let y = if step % 2 == 0 { 148.0 } else { 156.0 };
            (40.0 + f64::from(step) * 16.0, y)
        })
        .collect();
    drawn(main, MarkTool::Draw, &wave);
    drawn(main, MarkTool::Region, &[(30.0, 410.0), (220.0, 474.0)]);
    browser_scenes::seen(
        main,
        Seen::Said(json!({"type": "boxed", "found": 0,
            "rect": {"x": 30, "y": 410, "width": 190, "height": 64}})),
    );
    if let Some(tab) = main.page.live.as_ref().map(|live| live.tab.clone())
        && let Some(thread) = main.thread_id().map(str::to_owned)
        && let Some(comment) = main.mark_comment_mut(&thread, &tab)
    {
        *comment = rune::TextEdit::new("Make this button the blue of the bar");
    }
}
