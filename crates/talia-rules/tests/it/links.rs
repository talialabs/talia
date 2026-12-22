use serde_json::json;
use talia_rules as rules;

use crate::support::check;

#[test]
fn matches_upstream() {
    check(
        include_str!("../data/cases_links.jsonl"),
        |case| match case.function {
            "format_thread_link" => json!(rules::format_thread_link(
                case.text("environmentId"),
                case.text("threadId"),
                case.text("title")
            )),
            other => panic!("no arm for {other}"),
        },
    );
}
