//! What goes on beside a silent prompt and which model did the work, against
//! what upstream reads of the same records (`tests/oracle/beside.mjs`).

use serde_json::{Value, json};
use talia_antigravity::beside::{background_activity, executed_model};

#[test]
fn the_records_beside_a_prompt_are_read_as_upstream_reads_them() {
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/beside.json")).unwrap();
    let started = fixture["started"].as_i64().unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let folder = tempfile::tempdir().unwrap();
        for file in case["files"].as_array().unwrap() {
            let mut path = folder.path().join("antigravity-acp/brain");
            path.push(file[0].as_str().unwrap());
            path.push(".system_generated");
            for part in file[1].as_array().unwrap() {
                path.push(part.as_str().unwrap());
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file[2].as_str().unwrap()).unwrap();
        }
        let activity = background_activity(folder.path(), "root-session", started)
            .map(|it| json!({"holdsDeadline": it.holds_deadline, "progressTokens": it.progress}));
        let model = executed_model(folder.path(), "root-session");
        assert_eq!(json!(activity), case["activity"], "{}", case["name"]);
        assert_eq!(json!(model), case["model"], "{}", case["name"]);
    }
}
