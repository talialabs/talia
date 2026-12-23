//! Made-up data for pictures of drawing on a page.

use rune::Phase;

use crate::app::App;
use crate::app::browser_draw::Tool;
use crate::browser_scenes;

/// A page with a box around its button, a line under its heading and a word about it.
pub fn page_drawing(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.start_page_drawing("tab-1");
    let Some(sheet) = main.page_drawing_mut("tab-1") else {
        return;
    };
    sheet.room = (600.0, 760.0);
    sheet.tool = Tool::Region;
    main.draw_at("tab-1", (30.0, 408.0), Phase::Down);
    main.draw_at("tab-1", (230.0, 478.0), Phase::Up);
    let Some(sheet) = main.page_drawing_mut("tab-1") else {
        return;
    };
    sheet.tool = Tool::Draw;
    main.draw_at("tab-1", (40.0, 152.0), Phase::Down);
    for step in 1..=20 {
        let x = 40.0 + step as f32 * 16.0;
        let wave = if step % 2 == 0 { 148.0 } else { 156.0 };
        main.draw_at("tab-1", (x, wave), Phase::Move);
    }
    main.draw_at("tab-1", (366.0, 152.0), Phase::Up);
    if let Some(sheet) = main.page_drawing_mut("tab-1") {
        sheet.comment = rune::TextEdit::new("Make this button the blue of the bar");
    }
}
