//! What a theme's CSS and a sidebar row layout may be, as upstream says
//! (`tests/fixtures/cases.json`, written by `upstream/make.mjs`). The service
//! is compared through `t3_theme_read` and `t3_theme_set` in talia-mcp.

use serde_json::Value;
use talia_themes::rules;

#[test]
fn css_and_layouts_are_judged_as_upstream_judges_them() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/cases.json")).unwrap();
    for case in cases["css"].as_array().unwrap() {
        let sheet = case[0].as_str().unwrap();
        assert_eq!(rules::loads_remote_files(sheet), case[1], "{sheet:?}");
    }
    for case in cases["layouts"].as_array().unwrap() {
        let problem = rules::layout_problem(case[0].as_object().unwrap());
        assert_eq!(serde_json::json!(problem), case[1], "{}", case[0]);
    }
}
