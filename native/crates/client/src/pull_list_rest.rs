//! Small rules of the list of pull requests: what a pasted line asks to open, and which labels a
//! row has no room for.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::rpc::Refusal;
use crate::thread_pulls::url;

/// Whether a refused read is put right in the settings (`pullRequestAuthenticationSettingsProvider`):
/// only Bitbucket signs in there.
#[must_use]
pub fn asks_for_settings(refusal: &Refusal) -> bool {
    refusal.tag == "PullRequestUnavailableError"
        && serde_json::from_str::<Value>(&refusal.text)
            .is_ok_and(|error| bitbucket_signed_out(&error))
}

/// The one failure whose fields are kept for that.
pub(crate) fn bitbucket_signed_out(error: &Value) -> bool {
    error["reason"] == "cli-unauthenticated" && error["provider"] == "bitbucket"
}

/// The command that checks a request out, as each forge's client has it
/// (`checkoutCommandArgument`); Azure's takes its id from among its flags.
static CHECKOUT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:gh\s+(?:pr\s+(?:checkout|co)|co)|glab\s+mr\s+checkout|(?:(?:fj|gt)\s+pr|tea\s+(?:pr|pulls?))\s+(?:checkout|co)|cafe\s+pr\s+checkout|src\s+pr\s+checkout|origin\s+pr\s+checkout)\s+(\S.*)$",
    )
    .ok()
});

static AZURE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^az\s+repos\s+pr\s+checkout\s+(.+)$").ok());

/// `checkoutCommandId`.
fn azure_id(arguments: &str) -> Option<&str> {
    let parts: Vec<&str> = arguments.split_whitespace().collect();
    for (index, part) in parts.iter().enumerate() {
        if *part == "--id" || *part == "-i" {
            return parts.get(index + 1).copied();
        }
        if let Some(id) = part.strip_prefix("--id=") {
            return (!id.is_empty()).then_some(id);
        }
    }
    parts.iter().find(|part| !part.starts_with('-')).copied()
}

/// What a line names: the argument of a checkout command, else the line itself.
#[must_use]
pub fn named(input: &str) -> &str {
    let trimmed = input.trim();
    let held = |pattern: &LazyLock<Option<Regex>>| {
        let found = pattern.as_ref()?.captures(trimmed)?;
        found.get(1).map(|group| group.as_str())
    };
    if let Some(argument) = held(&CHECKOUT) {
        return argument.trim();
    }
    if let Some(arguments) = held(&AZURE)
        && let Some(id) = azure_id(arguments.trim())
    {
        return id;
    }
    trimmed
}

/// The address of the request a pasted line opens (`parsePullRequestReference` and what
/// `resolveChangeRequestLinkTarget` can place): a number alone names no host, so it is searched for
/// as words.
#[must_use]
pub fn pasted_address(input: &str) -> Option<&str> {
    let named = named(input);
    let plain = !named.contains(char::is_whitespace);
    (plain && url::parse(named).is_some()).then_some(named)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_checkout_command_names_what_the_web_app_reads_from_it() {
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/pull_list_rest.json"
        ))
        .expect("the recorded answers");
        let cases = expected.as_array().expect("cases");
        assert!(cases.len() > 20);
        for case in cases {
            let input = case["input"].as_str().expect("input");
            let argument = case["argument"].as_str();
            let trimmed = input.trim();
            assert_eq!(
                named(input),
                argument.unwrap_or(trimmed).trim(),
                "{input:?}"
            );
        }
    }

    #[test]
    fn only_bitbucket_signed_out_leads_to_the_settings() {
        let said = |reason: &str, provider: &str| {
            let error = json!({"_tag": "PullRequestUnavailableError", "reason": reason,
                "provider": provider});
            let text = crate::rpc::said(&error);
            asks_for_settings(&Refusal {
                tag: "PullRequestUnavailableError".to_owned(),
                text,
            })
        };
        assert!(said("cli-unauthenticated", "bitbucket"));
        assert!(!said("cli-unauthenticated", "github"));
        assert!(!said("cli-missing", "bitbucket"));
    }

    #[test]
    fn only_an_address_of_a_request_opens_one() {
        let address = "https://github.com/lamp/keeper/pull/12";
        assert_eq!(pasted_address(address), Some(address));
        assert_eq!(
            pasted_address(&format!("  gh pr checkout {address} ")),
            Some(address)
        );
        for words in [
            "12",
            "#12",
            "gh pr checkout 12",
            "label:bug",
            "https://github.com/lamp/keeper",
            "see https://github.com/lamp/keeper/pull/12",
            "",
        ] {
            assert_eq!(pasted_address(words), None, "{words:?}");
        }
    }
}
