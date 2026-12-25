//! Which refusals of a reset credit say that it was not used.

use crate::Refusal;

/// What the server says before it asks the provider, or in the provider's own word that it did
/// nothing (`RESET_CREDIT_FAILURES` without the two that `isSettledClaudeResetCreditFailure`
/// leaves open).
const OF_A_PROVIDER: [&str; 9] = [
    "Provider instance not found.",
    "This provider is disabled.",
    "This provider does not bank reset credits.",
    "Claude returned a malformed reset credit.",
    "Claude could not read its login.",
    "Claude could not read its account.",
    "Sign in to Claude again to redeem resets.",
    "Claude is rate limiting resets. Try again soon.",
    "Claude resets are cooling down. Try again later.",
];

/// The same of a hub, before it is asked to redeem anything.
const OF_A_SOURCE: [&str; 5] = [
    "Could not read hub settings.",
    "The usage limit source is missing or disabled.",
    "No management key configured.",
    "Could not read the management key from its secret provider.",
    "The Codex hub account is missing or disabled.",
];

/// Whether the credit is there as before, so that another may be used at once. Only words that are
/// known to say so count: any others leave it open whether it was used.
#[must_use]
pub fn not_spent(refusal: &Refusal) -> bool {
    let known: &[&str] = match refusal.tag.as_str() {
        "ProviderSetupError" => &OF_A_PROVIDER,
        "UsageLimitSourceError" => &OF_A_SOURCE,
        _ => return false,
    };
    known.contains(&refusal.text.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(tag: &str, text: &str) -> bool {
        not_spent(&Refusal {
            tag: tag.to_owned(),
            text: text.to_owned(),
        })
    }

    #[test]
    fn only_known_words_say_that_nothing_was_used() {
        let provider = "ProviderSetupError";
        assert!(refused(
            provider,
            "Claude resets are cooling down. Try again later."
        ));
        assert!(refused(
            "UsageLimitSourceError",
            "No management key configured."
        ));
        for open in [
            "Claude could not redeem the reset.",
            "Claude could not confirm the reset. If you are still limited in a moment, try again.",
            "Codex could not redeem the reset credit.",
            "The reset was applied, but Codex could not confirm the new limits. Refresh to check.",
            "",
        ] {
            assert!(!refused(provider, open), "{open}");
        }
        // The words of another error are not these.
        assert!(!refused("", "This provider is disabled."));
        assert!(!refused(
            "UsageLimitSourceError",
            "This provider is disabled."
        ));
    }
}
