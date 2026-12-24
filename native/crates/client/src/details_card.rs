//! The parts of the details card: dev servers, automations, tasks, repositories, load, context: the requests, and what their answers mean.

use serde::Deserialize;
use serde_json::Value;

use crate::wire::ContextUsage;

pub mod automations;
pub mod forward;
pub mod items;
pub mod load;
pub mod repositories;
pub mod tasks;

/// The permission to open pages in the server's browser.
pub const PREVIEW: &str = "preview:operate";
/// The permission that stopping a server and reaching one of its ports take.
pub const TERMINAL: &str = "terminal:operate";

/// The permission that running and pausing an automation take.
pub const OPERATE: &str = "orchestration:operate";

/// One count of the card's Changes row, as the redesigned card draws it (`formatDiffTotal`): in
/// full below 100,000, from there on like `2.3M`, with halves rounded up.
#[must_use]
pub fn change_total(count: u64) -> String {
    if count < 100_000 {
        return crate::usage::format::grouped(&count.to_string());
    }
    const UNITS: [(u128, &str); 4] = [
        (1_000, "K"),
        (1_000_000, "M"),
        (1_000_000_000, "B"),
        (1_000_000_000_000, "T"),
    ];
    let tenths = |scale: u128| (u128::from(count) * 20 + scale) / (scale * 2);
    // The unit is chosen as after rounding, so that 999,999 reads 1M.
    let found = UNITS.iter().find(|(scale, _)| tenths(*scale) < 10_000);
    let (scale, unit) = found.copied().unwrap_or(UNITS[UNITS.len() - 1]);
    let tenths = tenths(scale);
    match tenths % 10 {
        0 => format!("{}{unit}", tenths / 10),
        rest => format!("{}.{rest}{unit}", tenths / 10),
    }
}

/// Whether what `/api/auth/session` answered grants `scope` (`sessionGrantsScope`).
#[must_use]
pub fn may(session: &Value, scope: &str) -> bool {
    let holds = |key: &str, wanted: &str| {
        let list = session[key].as_array();
        list.is_some_and(|list| list.iter().any(|one| one == wanted))
    };
    if session["authenticated"] != true {
        return false;
    }
    if session["permissions"].is_array() {
        return holds("permissions", scope);
    }
    if holds("scopes", scope) {
        return true;
    }
    if !session["auth"]["serverUpdateScope"].is_null() {
        return false;
    }
    // A server without `permissions` gave these two with a wider one.
    match scope {
        PREVIEW => holds("scopes", "orchestration:operate"),
        "terminal:read" => holds("scopes", TERMINAL),
        _ => false,
    }
}

/// Whether the server lets another machine reach its ports (`allowsPreviewTunnel`).
#[must_use]
pub fn may_forward(config: &Value) -> bool {
    // On unless switched off, as the server's schema has it.
    config["settings"]["enablePreviewTunnel"] != false
        && config["managedPolicy"]["limits"]["previewTunnel"] != false
}

/// `url` with its host and port moved to the forward's end on this machine (`forwardedUrl`).
#[must_use]
pub fn forwarded_url(local: u16, url: &str) -> Option<String> {
    let mut address = url::Url::parse(url).ok()?;
    address.set_host(Some("localhost")).ok()?;
    address.set_port(Some(local)).ok()?;
    Some(address.into())
}

/// Whether the server can end a server that it found.
#[must_use]
pub fn can_stop(config: &Value) -> bool {
    config["environment"]["capabilities"]["localServerStop"] == true
}

/// The kinds a provider sorts its context into, as the wire names them, and what the card calls each.
const KINDS: [(&str, &str); 9] = [
    ("system_prompt", "System prompt"),
    ("system_tools", "System tools"),
    ("mcp_tools", "MCP tools"),
    ("t3_tools", "talia tools"),
    ("memory_files", "Memory files"),
    ("skills", "Skills"),
    ("custom_agents", "Custom agents"),
    ("messages", "Messages"),
    ("other", "Other"),
];

/// A provider's own division of the context, in the order it gave it. Empty when it gave none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Breakdown {
    /// Each an index into [`KINDS`] and its tokens; only the first `len`.
    entries: [(u8, u64); KINDS.len()],
    len: u8,
}

impl<'de> Deserialize<'de> for Breakdown {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let given = Option::<Vec<Value>>::deserialize(from)?.unwrap_or_default();
        let mut breakdown = Self::default();
        let known = given.iter().filter_map(|entry| {
            let kind = entry["kind"].as_str()?;
            let kind = KINDS.iter().position(|(name, _)| *name == kind)?;
            let tokens = entry["tokens"].as_u64().filter(|tokens| *tokens > 0)?;
            Some((u8::try_from(kind).ok()?, tokens))
        });
        for (slot, entry) in breakdown.entries.iter_mut().zip(known) {
            *slot = entry;
            breakdown.len += 1;
        }
        Ok(breakdown)
    }
}

/// What fills the context, as the rows under "Context": the provider's categories with the
/// largest first, else what its counts of input and output say (`contextWindowSegments`).
#[must_use]
pub fn segments(usage: &ContextUsage) -> Vec<(&'static str, u64)> {
    let breakdown = &usage.breakdown;
    let mut said: Vec<(&'static str, u64)> = (breakdown.entries.iter())
        .take(breakdown.len.into())
        .filter_map(|(kind, tokens)| Some((KINDS.get(usize::from(*kind))?.1, *tokens)))
        .collect();
    if !said.is_empty() {
        said.sort_by_key(|(_, tokens)| std::cmp::Reverse(*tokens));
        return said;
    }
    // Cached input is part of the input, and reasoning part of the output.
    let input = usage
        .input_tokens
        .or(usage.cached_input_tokens)
        .unwrap_or(0);
    let cached = input.min(usage.cached_input_tokens.unwrap_or(0));
    let output = (usage.output_tokens)
        .or(usage.reasoning_output_tokens)
        .unwrap_or(0);
    let reasoning = output.min(usage.reasoning_output_tokens.unwrap_or(0));
    let mut remaining = usage.used_tokens;
    for (label, tokens) in [
        ("Cached input", cached),
        ("New input", input - cached),
        ("Output", output - reasoning),
        ("Reasoning", reasoning),
    ] {
        let tokens = tokens.min(remaining);
        remaining -= tokens;
        if tokens > 0 {
            said.push((label, tokens));
        }
    }
    if remaining > 0 || said.is_empty() {
        let label = if said.is_empty() {
            "Used context"
        } else {
            "Other context"
        };
        said.push((label, remaining));
    }
    said
}

/// `61234` as `61k`, `1500` as `1.5k` (`formatContextWindowTokens`).
#[must_use]
pub fn tokens(count: u64) -> String {
    let tenths = |tenths: u64, unit: &str| match tenths % 10 {
        0 => format!("{}{unit}", tenths / 10),
        rest => format!("{}.{rest}{unit}", tenths / 10),
    };
    match count {
        0..1_000 => count.to_string(),
        1_000..10_000 => tenths((count + 50) / 100, "k"),
        10_000..999_500 => format!("{}k", (count + 500) / 1_000),
        _ => tenths(count.saturating_add(50_000) / 100_000, "m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_scope_is_held_as_the_web_app_counts_it() {
        let new = json!({"authenticated": true, "permissions": [TERMINAL], "scopes": []});
        assert!(may(&new, TERMINAL));
        assert!(!may(&new, PREVIEW));
        let old = json!({"authenticated": true, "scopes": ["orchestration:operate"]});
        assert!(may(&old, PREVIEW));
        assert!(!may(&old, TERMINAL));
        let split = json!({"authenticated": true, "scopes": ["orchestration:operate"],
            "auth": {"serverUpdateScope": "environment:maintain"}});
        assert!(!may(&split, PREVIEW));
        assert!(!may(
            &json!({"authenticated": false, "scopes": [PREVIEW]}),
            PREVIEW
        ));
    }

    #[test]
    fn change_totals_read_as_the_redesigned_card_writes_them() {
        let expected = include_str!("../tests/upstream/expected/details_totals.json");
        let cases: Vec<(u64, String)> = serde_json::from_str(expected).unwrap();
        for (count, written) in cases {
            assert_eq!(change_total(count), written, "{count}");
        }
    }

    #[test]
    fn an_address_moves_to_the_forward() {
        assert_eq!(
            forwarded_url(4000, "http://127.0.0.1:3000/app?x=1").as_deref(),
            Some("http://localhost:4000/app?x=1")
        );
        assert_eq!(forwarded_url(4000, "no address"), None);
    }

    #[test]
    fn forwarding_takes_the_setting_and_no_policy_against_it() {
        let on = json!({"settings": {"enablePreviewTunnel": true}});
        assert!(may_forward(&on));
        assert!(!may_forward(
            &json!({"settings": {"enablePreviewTunnel": false}})
        ));
        assert!(may_forward(&json!({"settings": {}})));
        let limited = json!({"settings": {"enablePreviewTunnel": true},
            "managedPolicy": {"limits": {"previewTunnel": false}}});
        assert!(!may_forward(&limited));
    }

    #[test]
    fn the_context_is_divided_and_counted_as_upstream_does() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/context.json"))
                .expect("recorded");
        for case in expected["segments"].as_array().expect("cases") {
            let usage: ContextUsage = serde_json::from_value(case["usage"].clone()).expect("usage");
            let rows: Vec<Value> = segments(&usage)
                .into_iter()
                // Only the name differs: talia's own.
                .map(|(label, tokens)| {
                    json!([label.replace("talia tools", "T3 Code tools"), tokens])
                })
                .collect();
            assert_eq!(Value::from(rows), case["rows"], "{usage:?}");
        }
        for case in expected["tokens"].as_array().expect("numbers") {
            let count = case[0].as_u64().expect("a number");
            assert_eq!(tokens(count), case[1].as_str().expect("words"), "{count}");
        }
    }
}
