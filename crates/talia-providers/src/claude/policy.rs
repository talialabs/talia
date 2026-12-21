//! How upstream rates Claude Code versions (`providerCompatibility.ts`), from
//! the policy it ships, in `data/claude-policy.json`.

use std::cmp::Ordering;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Value, json};
use talia_claude_cli::executable::compare_versions;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Policy {
    recommended_version: Option<String>,
    recommended_range: Option<String>,
    ranges: Vec<Range>,
}

#[derive(Deserialize)]
struct Range {
    /// Space separated bounds, `>=x.y.z` and `<x.y.z`.
    range: String,
    status: String,
}

fn policy() -> &'static Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    POLICY.get_or_init(|| {
        serde_json::from_str(include_str!("../../data/claude-policy.json"))
            .expect("the embedded policy is generated and tested")
    })
}

fn within(version: &str, range: &str) -> bool {
    range.split_whitespace().all(|bound| {
        if let Some(least) = bound.strip_prefix(">=") {
            compare_versions(version, least) != Ordering::Less
        } else if let Some(below) = bound.strip_prefix('<') {
            compare_versions(version, below) == Ordering::Less
        } else {
            false
        }
    })
}

pub fn advisory(version: Option<&str>) -> Value {
    let policy = policy();
    let status = version
        .and_then(|version| {
            policy
                .ranges
                .iter()
                .find(|entry| within(version, &entry.range))
        })
        .map_or("unknown", |entry| entry.status.as_str());
    let message = match status {
        "broken" => {
            Some("This provider version is known to be incompatible with this T3 Code release.")
        }
        "unsupported" => {
            Some("This provider version is outside the supported range for this T3 Code release.")
        }
        "graceful" => {
            Some("This provider version has limited compatibility with this T3 Code release.")
        }
        _ => None,
    };
    let recommendation = policy
        .recommended_version
        .as_ref()
        .or(policy.recommended_range.as_ref());
    let message = message.map(|message| match recommendation {
        Some(recommendation) => format!("{message} Use {recommendation}."),
        None => message.to_owned(),
    });
    json!({
        "status": status,
        "message": message,
        "recommendedVersion": policy.recommended_version,
        "recommendedRange": policy.recommended_range,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_rated_by_their_range() {
        assert_eq!(advisory(None)["status"], "unknown");
        assert_eq!(advisory(Some("2.1.280"))["status"], "supported");
        assert_eq!(advisory(Some("2.1.279"))["status"], "graceful");
        assert_eq!(advisory(Some("1.0.0"))["status"], "unsupported");
    }
}
