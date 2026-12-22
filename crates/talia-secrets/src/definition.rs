//! The kinds of secret provider this build knows, and what each takes: its
//! config and its references (`secret-provider-onepassword/src/shared/definition.ts`).
//! Nothing here sees a secret.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// 1Password, the one kind upstream has.
pub const ONE_PASSWORD: &str = "one_password";

/// Any value `op --account` accepts. It is passed to the command line as an
/// argument, so it can never start with `-`.
static ACCOUNT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("^[A-Za-z0-9][A-Za-z0-9._-]*$").ok());

/// 1Password's secret reference syntax: a name outside this set is written as
/// the item's id. It also keeps `{{`, `}}` and line breaks out of the template
/// `op inject` is given.
static REFERENCE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let name = "[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?";
    Regex::new(&format!(
        "^op://{name}(?:/{name}){{2,3}}(?:\\?[a-z-]+=[A-Za-z0-9_-]+)?$"
    ))
    .ok()
});

const MAX_ACCOUNT: usize = 253;
const MAX_REFERENCE: usize = 1024;

/// The 1Password account of a config, if it is one.
pub(crate) fn account(config: &Value) -> Option<&str> {
    let account = config.get("account")?.as_str()?;
    let fits = account.len() <= MAX_ACCOUNT;
    (fits && ACCOUNT.as_ref()?.is_match(account)).then_some(account)
}

/// Whether `config` is one of a provider of `kind`; `None` for a kind that is
/// not known.
pub fn is_config(kind: &str, config: &Value) -> Option<bool> {
    (kind == ONE_PASSWORD).then(|| account(config).is_some())
}

/// Whether `reference` is syntax a provider of `kind` can read.
pub fn is_reference(kind: &str, reference: &str) -> bool {
    kind == ONE_PASSWORD
        && reference.len() <= MAX_REFERENCE
        && REFERENCE
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(reference))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_upstreams_syntax() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected-definitions.json"))
                .unwrap();
        let references = recorded["references"].as_array().unwrap();
        assert!(references.len() > 20);
        for case in references {
            let reference = case[0].as_str().unwrap();
            assert_eq!(
                is_reference(ONE_PASSWORD, reference),
                case[1].as_bool().unwrap(),
                "{reference}"
            );
        }
        for case in recorded["configs"].as_array().unwrap() {
            assert_eq!(
                is_config(ONE_PASSWORD, &case[0]),
                case[1].as_bool(),
                "{}",
                case[0]
            );
        }
        assert_eq!(is_config("openbao", &json!({})), None);
    }
}
