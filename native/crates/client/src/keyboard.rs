//! The keys for threads: which one is next. Which command a press means is in [`crate::shortcuts`].

/// The thread after or before `current` in the list, going round (`resolveAdjacentThreadId`). With
/// none of them open, the first or the last.
#[must_use]
pub fn adjacent<'a>(ids: &'a [String], current: Option<&str>, back: bool) -> Option<&'a str> {
    let at = current.and_then(|current| ids.iter().position(|id| id == current));
    let Some(at) = at else {
        return if back { ids.last() } else { ids.first() }.map(String::as_str);
    };
    if ids.len() == 1 {
        return None;
    }
    let step = if back { ids.len() - 1 } else { 1 };
    ids.get((at + step) % ids.len()).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_and_previous_go_round_the_list() {
        let ids: Vec<String> = ["a", "b", "c"].map(str::to_owned).to_vec();
        assert_eq!(adjacent(&ids, Some("a"), false), Some("b"));
        assert_eq!(adjacent(&ids, Some("c"), false), Some("a"));
        assert_eq!(adjacent(&ids, Some("a"), true), Some("c"));
        assert_eq!(adjacent(&ids, Some("gone"), false), Some("a"));
        assert_eq!(adjacent(&ids, None, true), Some("c"));
        assert_eq!(adjacent(&ids[..1], Some("a"), false), None);
        assert_eq!(adjacent(&[], None, false), None);
    }
}
