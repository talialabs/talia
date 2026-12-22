//! Which addresses pass, against upstream's own `normalizePreviewUrl`.

use serde_json::Value;
use talia_preview::address::normalize;

#[test]
fn answers_as_upstream_for_every_recorded_input() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/addresses.json")).expect("fixture");
    assert!(cases.len() > 50);
    let mut differences = Vec::new();
    for case in &cases {
        let input = case["input"].as_str().expect("input");
        let answered = match normalize(input) {
            Ok(url) => serde_json::json!({ "input": input, "ok": url }),
            Err(error) => {
                let mut fields = serde_json::json!({
                    "inputLength": error.input_length,
                    "reason": error.reason.as_str(),
                });
                if let Some(protocol) = &error.protocol {
                    fields["protocol"] = protocol.as_str().into();
                }
                fields["message"] = error.to_string().into();
                serde_json::json!({ "input": input, "error": fields })
            }
        };
        if &answered != case {
            differences.push(format!(
                "{input:?}\n  talia    {answered}\n  upstream {case}"
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// Nothing that could read the server's files or run script in the browser's
/// own pages gets through, however it is written.
#[test]
fn only_web_addresses_come_out() {
    for input in [
        "file:///etc/passwd",
        " FILE:///etc/passwd",
        "data:text/html,x",
        "javascript:alert(1)",
        "chrome://settings",
        "about:blank",
        "view-source:file:///etc/passwd",
        "devtools://devtools",
        "filesystem:http://a/b",
    ] {
        if let Ok(url) = normalize(input) {
            assert!(
                url.starts_with("http://") || url.starts_with("https://"),
                "{input} -> {url}"
            );
        }
    }
}
