use serde_json::Value;
use talia_provider::{oauth_callback_url, pasted_url};

#[test]
fn reads_a_pasted_address_as_upstream() {
    let cases: Value =
        serde_json::from_str(include_str!("../upstream/oauth-callback.json")).unwrap();
    for case in cases["pasted"].as_array().unwrap() {
        let value = case["value"].as_str().unwrap();
        let url = pasted_url(value, "http").map(String::from);
        assert_eq!(url.as_deref(), case["url"].as_str(), "{value:?}");
    }
    for case in cases["callbacks"].as_array().unwrap() {
        let text = |name: &str| case[name].as_str().unwrap();
        let url = oauth_callback_url(text("value"), text("redirectUri"), text("state"));
        let url = url.map(String::from);
        assert_eq!(url.as_deref(), case["url"].as_str(), "{case}");
    }
}
