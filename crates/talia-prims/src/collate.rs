//! `localeCompare` and `Intl.Collator` in the forms upstream uses, in the root
//! locale's order (which is English's).

use std::cmp::Ordering;
use std::sync::LazyLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use talia_json::utf16::to_well_formed;

fn collator(numeric: bool, strength: Strength) -> Option<CollatorBorrowed<'static>> {
    let mut preferences = CollatorPreferences::default();
    if numeric {
        preferences.numeric_ordering = Some(CollationNumericOrdering::True);
    }
    let mut options = CollatorOptions::default();
    options.strength = Some(strength);
    // The data is built in, so this does not fail.
    Collator::try_new(preferences, options).ok()
}

static PLAIN: LazyLock<Option<CollatorBorrowed<'static>>> =
    LazyLock::new(|| collator(false, Strength::Tertiary));
static NUMERIC: LazyLock<Option<CollatorBorrowed<'static>>> =
    LazyLock::new(|| collator(true, Strength::Tertiary));
static BASE: LazyLock<Option<CollatorBorrowed<'static>>> =
    LazyLock::new(|| collator(false, Strength::Primary));

fn compare(collator: &Option<CollatorBorrowed<'static>>, left: &str, right: &str) -> Ordering {
    let (left, right) = (to_well_formed(left), to_well_formed(right));
    collator.as_ref().map_or_else(
        || left.cmp(&right),
        |collator| collator.compare(&left, &right),
    )
}

/// `left.localeCompare(right)`.
#[must_use]
pub fn locale_compare(left: &str, right: &str) -> Ordering {
    compare(&PLAIN, left, right)
}

/// With `{ numeric: true }`: runs of digits compare as numbers.
#[must_use]
pub fn locale_compare_numeric(left: &str, right: &str) -> Ordering {
    compare(&NUMERIC, left, right)
}

/// With `{ sensitivity: "base" }`: case and accents do not count.
#[must_use]
pub fn locale_compare_base(left: &str, right: &str) -> Ordering {
    compare(&BASE, left, right)
}
