//! The row of a home screen widget an agent saved. Pages are in `drawn_page`.

use crate::scene;

#[test]
fn a_saved_home_screen_widget_has_its_line() {
    let runtime = scene("home-widget");
    let words = (runtime.elements().into_iter())
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(words.contains("Home Screen widget"), "{words}");
    assert!(
        words.contains("The next version of the phone app can add this widget."),
        "{words}"
    );
}
