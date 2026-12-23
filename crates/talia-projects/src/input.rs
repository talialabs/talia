//! What the contract asks of a project's input beyond its shape
//! (`packages/contracts/src/project.ts`): the forms of an icon and the sizes of
//! the folder list. Upstream refuses these as it decodes the call.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

const MAX_FOLDERS: usize = 128;
const MAX_FOLDER_NAME: usize = 128;

fn pattern(text: &str) -> Regex {
    // The patterns are constants, and the tests run each of them.
    Regex::new(text).expect("a valid pattern")
}

static ICON_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[a-z0-9]+(?:-[a-z0-9]+)*$"));
static MONOGRAM: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\x{200c}\x{200d}]*$"));

/// JavaScript's `length`.
fn longer(value: &Value, max: usize) -> bool {
    let text = value.as_str().unwrap_or_default();
    text.encode_utf16().count() > max
}

fn matches(value: &Value, pattern: &Regex) -> bool {
    value.as_str().is_some_and(|text| pattern.is_match(text))
}

/// Checks a decoded `ProjectMutation`, whose names are trimmed. The message
/// says which field is wrong.
pub(crate) fn check(mutation: &Value) -> Result<(), &'static str> {
    let icon = &mutation["projectIcon"];
    let icon_holds = match icon["kind"].as_str() {
        Some("lucide") => !longer(&icon["name"], 64) && matches(&icon["name"], &ICON_NAME),
        Some("emoji") => !longer(&icon["emoji"], 32),
        Some("monogram") => !longer(&icon["text"], 32) && matches(&icon["text"], &MONOGRAM),
        _ => true,
    };
    if !icon_holds {
        return Err("Invalid projectIcon");
    }
    for field in ["trackedFolders", "trackFolders"] {
        let Some(folders) = mutation[field].as_array() else {
            continue;
        };
        if folders.len() > MAX_FOLDERS {
            return Err("Too many tracked folders");
        }
        if folders
            .iter()
            .any(|folder| longer(&folder["name"], MAX_FOLDER_NAME))
        {
            return Err("A tracked folder's name is too long");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use talia_contracts_rpc::ProjectMutation;

    /// Against upstream's schema (`upstream/make-input-fixtures.mjs`).
    #[test]
    fn takes_what_upstreams_schema_takes() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/fixtures/input.json"))
            .expect("the recording");
        assert!(cases.len() >= 36);
        for case in cases {
            let decoded = serde_json::from_value::<ProjectMutation>(case["input"].clone());
            let taken = decoded.is_ok_and(|mutation| {
                let value = serde_json::to_value(&mutation).expect("a value");
                super::check(&value).is_ok()
            });
            assert_eq!(Value::Bool(taken), case["taken"], "{}", case["input"]);
        }
    }
}
