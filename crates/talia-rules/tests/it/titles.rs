use serde_json::json;
use talia_rules as rules;

use crate::support::check;

#[test]
fn matches_upstream() {
    check(
        include_str!("../data/cases_titles.jsonl"),
        |case| match case.function {
            "has_title_set_before_first_message" => {
                json!(rules::has_title_set_before_first_message(
                    &case.records().thread,
                    case.args["titleSeed"].as_str()
                ))
            }
            "is_placeholder_thread_title" => {
                json!(rules::is_placeholder_thread_title(case.text("title")))
            }
            "placeholder_thread_title" => json!(rules::placeholder_thread_title(
                case.text("parentTitle"),
                case.arg("index")
            )),
            "subagent_thread_title" => json!(rules::subagent_thread_title(
                case.text("parentTitle"),
                case.args["title"].as_str(),
                case.text("prompt"),
                case.arg("ordinal")
            )),
            other => panic!("no arm for {other}"),
        },
    );
}
