//! Commands on a queued message where upstream's answers say too little.

use serde_json::json;

use crate::run::{answer, decide, plan_json, services};

/// A deleted wake leaves the results that are still to come alone. Settling the
/// thread, which deletes the same wake, gives up all of them.
#[tokio::test]
async fn settling_ends_the_whole_cohort() {
    let mut answer = answer("cancel-wake-of-one");
    let theirs = answer["plan"]["events"].as_array().unwrap();
    assert_eq!(theirs.len(), 5);
    assert_eq!(
        theirs[0]["payload"]["delegatedCompletion"]["disposition"],
        "open"
    );
    // The other task's event needs an id too.
    let mut ids = theirs.clone();
    ids.push(json!({ "id": "event:more" }));
    answer["plan"]["events"] = json!(ids);
    answer["settles"] = json!(true);
    let plan = decide(&answer, services(&answer)).await.outcome.unwrap();
    let ours = plan_json(&plan)["events"].clone();
    let cohort = &ours[0]["payload"]["delegatedCompletion"];
    assert_eq!(cohort["disposition"], "disposed");
    assert_eq!(cohort["delivery"], json!(null));
    for task in [&ours[1], &ours[2]] {
        assert_eq!(task["type"], "subagent.updated");
        assert_eq!(task["payload"]["completionDelivery"]["state"], "disposed");
    }
    assert_ne!(ours[1]["nodeId"], ours[2]["nodeId"]);
    assert_eq!(ours.as_array().unwrap().len(), 6);
}
