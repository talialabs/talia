use serde_json::json;
use talia_rules as rules;

use crate::support::check;

#[test]
fn matches_upstream() {
    check(
        include_str!("../data/cases_models.jsonl"),
        |case| match case.function {
            "model_selections_equal" => json!(rules::model_selections_equal(
                &case.arg("left"),
                &case.arg("right")
            )),
            other => panic!("no arm for {other}"),
        },
    );
}
