//! The branch picker's filter (`refSearchMatcher` in `shared/src/git.ts`).

use icu_normalizer::DecomposingNormalizerBorrowed;

/// Lowercasing a query that ends in Σ yields final ς, while the longer ref
/// name keeps σ.
fn fold(value: &str) -> String {
    value.to_lowercase().replace('ς', "σ")
}

fn nfd(value: &str) -> std::borrow::Cow<'_, str> {
    DecomposingNormalizerBorrowed::new_nfd().normalize(value)
}

/// Whether a ref name holds the query, ignoring case. NFD makes composed and
/// decomposed accents equal, but its mark reordering can split a literal match,
/// so both comparisons count.
pub(crate) struct Matcher {
    literal: String,
    decomposed: String,
}

impl Matcher {
    pub fn new(query: &str) -> Self {
        Self {
            literal: fold(query),
            decomposed: fold(&nfd(query)),
        }
    }

    pub fn matches(&self, name: &str) -> bool {
        fold(name).contains(&self.literal) || fold(&nfd(name)).contains(&self.decomposed)
    }
}

#[cfg(test)]
mod tests {
    use super::Matcher;

    #[test]
    fn ignores_case_and_composition() {
        assert!(Matcher::new("FEAT").matches("feature/x"));
        assert!(Matcher::new("cafe\u{301}").matches("caf\u{e9}/menu"));
        assert!(Matcher::new("caf\u{e9}").matches("cafe\u{301}"));
        assert!(Matcher::new("ΟΔΟΣ").matches("οδοσ-1"));
        assert!(!Matcher::new("zz").matches("feature/x"));
    }
}
