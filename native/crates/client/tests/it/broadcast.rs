//! What broadcast mode finds in a text, beside what the web app's own patterns find in it.

use talia_native_client::broadcast;

#[test]
fn what_is_masked_is_what_the_web_app_masks() {
    let cases: Vec<(String, Vec<String>)> =
        serde_json::from_str(include_str!("../upstream/expected/broadcast.json"))
            .expect("the recorded answers");
    assert!(cases.len() > 2000);
    let mut wrong = Vec::new();
    for (text, expected) in &cases {
        let found: Vec<&str> = { broadcast::find(text).into_iter() }
            .map(|range| &text[range])
            .collect();
        if found != *expected {
            wrong.push(format!("{text:?}: {found:?}, the web app {expected:?}"));
        }
    }
    let first = &wrong[..wrong.len().min(12)];
    assert!(wrong.is_empty(), "{} differ: {first:#?}", wrong.len());
}
