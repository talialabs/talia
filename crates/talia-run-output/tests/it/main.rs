//! Compared with what upstream makes of the same schemas, messages and values
//! (`tests/upstream/record.sh`).

use serde_json::Value;

fn read(name: &str) -> Vec<Value> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).expect("the recording");
    serde_json::from_str(&text).expect("JSON")
}

fn compare(name: &str) {
    let cases = read(name);
    let mut differences = Vec::new();
    let mut checked = 0;
    for case in &cases {
        let schema = &case["schema"];
        let problem = talia_run_output::request_problem(schema, "do it", false);
        if problem != case["problem"].as_str() {
            differences.push(format!(
                "{schema}\n  the schema: {problem:?}, upstream {:?}",
                case["problem"].as_str()
            ));
        }
        for result in case["results"].as_array().expect("results") {
            let json = result[0].as_str().expect("the value");
            let told = talia_run_output::check(schema, json)
                .err()
                .map(|it| it.text());
            checked += 1;
            if told.as_deref() != result[1].as_str() {
                differences.push(format!(
                    "{schema}\n  {json}\n  talia    {told:?}\n  upstream {:?}",
                    result[1].as_str()
                ));
            }
        }
    }
    assert!(checked > 0);
    differences.sort_by_key(String::len);
    assert!(
        differences.is_empty(),
        "{} of {checked} differ:\n{}",
        differences.len(),
        differences[..differences.len().min(12)].join("\n\n")
    );
}

#[test]
fn the_cases_written_by_hand() {
    compare("written.json");
}

#[test]
fn the_cases_made_by_chance() {
    compare("made.json");
}

#[test]
fn messages_that_take_no_instructions() {
    for case in read("messages.json") {
        if let Some(invalid) = case.get("invalid") {
            let told = talia_run_output::check(&serde_json::json!({"type": "string"}), "{nope")
                .expect_err("not JSON");
            assert_eq!(Value::String(told.text()), *invalid);
            continue;
        }
        let problem = talia_run_output::request_problem(
            &serde_json::json!({"type": "string"}),
            case["text"].as_str().expect("text"),
            case["attachments"].as_bool().expect("attachments"),
        );
        assert_eq!(problem, case["problem"].as_str(), "{case}");
    }
}
