//! Made-up data for pictures of the style panel.

use serde_json::json;
use talia_native_client::browser::stream::Seen;

use crate::app::App;
use crate::browser_scenes::{self, seen};
use crate::scenes;

/// A page whose button is selected, with the panel unfolded over it.
pub fn styling(app: &mut App, dark: bool) {
    browser_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.toggle_element_pick(scenes::NOW);
    seen(main, Seen::Said(json!({"type": "picking", "many": true})));
    let looks = json!({
        "font-family": "system-ui", "font-size": "14px", "font-weight": "600",
        "line-height": "20px", "color": "rgb(255, 255, 255)",
        "background-color": "rgb(37, 99, 235)", "opacity": "1", "border-radius": "8px",
        "border-color": "rgb(255, 255, 255)", "border-width": "0px", "padding": "8px 16px",
        "margin": "0px", "gap": "normal", "rectWidth": 200, "rectHeight": 70,
    });
    let selection = json!({
        "type": "selection", "view": [600, 760], "changes": 0, "styles": looks,
        "elements": [{"id": "element_a", "rect": {"x": 30, "y": 408, "width": 200, "height": 70}}],
    });
    seen(main, Seen::Said(selection));
    main.toggle_style_panel();
}
