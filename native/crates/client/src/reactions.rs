//! Reactions on something written at a forge: the web app's `pullRequestReactions.ts`, the same
//! for pull requests and issues.

use serde::{Deserialize, Serialize};

/// Every content, in the order they are offered and shown.
pub const ORDER: [&str; 8] = [
    "thumbs-up",
    "thumbs-down",
    "laugh",
    "hooray",
    "confused",
    "heart",
    "rocket",
    "eyes",
];

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Reaction {
    pub content: String,
    pub count: u64,
    /// Without the viewer's own login.
    pub actors: Vec<String>,
    pub viewer_has_reacted: bool,
}

#[must_use]
pub fn emoji(content: &str) -> &'static str {
    match content {
        "thumbs-up" => "👍",
        "thumbs-down" => "👎",
        "laugh" => "😄",
        "hooray" => "🎉",
        "confused" => "😕",
        "heart" => "❤️",
        "rocket" => "🚀",
        "eyes" => "👀",
        _ => "",
    }
}

#[must_use]
pub fn name(content: &str) -> String {
    content.replace('-', " ")
}

/// "You, mira and 2 others reacted with rocket emoji".
#[must_use]
pub fn tooltip(reaction: &Reaction) -> String {
    let count = usize::try_from(reaction.count).unwrap_or(usize::MAX);
    // The viewer's login is not known: they are "You" when the count has room for them.
    let you = reaction.viewer_has_reacted && reaction.actors.len() < count;
    let names = you.then_some("You").into_iter();
    let names = names.chain(reaction.actors.iter().map(String::as_str));
    let mut parts: Vec<String> = names.take(count.min(3)).map(str::to_owned).collect();
    let others = count.saturating_sub(parts.len());
    if others > 0 {
        let noun = match (parts.is_empty(), others) {
            (true, 1) => "person",
            (true, _) => "people",
            (false, 1) => "other",
            (false, _) => "others",
        };
        parts.push(format!("{others} {noun}"));
    }
    let listed = match parts.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, [one])) => format!("{one} and {last}"),
        Some((last, rest)) => format!("{}, and {last}", rest.join(", ")),
        None => String::new(),
    };
    format!("{listed} reacted with {} emoji", name(&reaction.content))
}

/// The reactions as they will read once what the viewer pressed is saved. `pressed` is each
/// content and whether the viewer now wants it.
#[must_use]
pub fn with_pressed(reactions: &[Reaction], pressed: &[(&str, bool)]) -> Vec<Reaction> {
    if pressed.is_empty() {
        return reactions.to_vec();
    }
    let one = |content: &str| {
        let held = reactions.iter().find(|one| one.content == content);
        let wanted = pressed.iter().find(|(one, _)| *one == content);
        let Some((_, reacted)) = wanted else {
            return held.cloned();
        };
        match held {
            None => reacted.then(|| Reaction {
                content: content.to_owned(),
                count: 1,
                actors: Vec::new(),
                viewer_has_reacted: true,
            }),
            Some(held) if held.viewer_has_reacted == *reacted => Some(held.clone()),
            Some(held) => {
                let count = if *reacted {
                    held.count.saturating_add(1)
                } else {
                    held.count.saturating_sub(1)
                };
                (count > 0).then(|| Reaction {
                    count,
                    viewer_has_reacted: *reacted,
                    ..held.clone()
                })
            }
        }
    };
    ORDER.iter().filter_map(|content| one(content)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reaction(content: &str, count: u64, actors: &[&str], mine: bool) -> Reaction {
        Reaction {
            content: content.to_owned(),
            count,
            actors: actors.iter().map(|actor| (*actor).to_owned()).collect(),
            viewer_has_reacted: mine,
        }
    }

    #[test]
    fn a_reaction_names_who_and_counts_the_rest() {
        let tip = |one| tooltip(&one);
        assert_eq!(
            tip(reaction("rocket", 1, &[], true)),
            "You reacted with rocket emoji"
        );
        assert_eq!(
            tip(reaction("thumbs-up", 5, &["mira", "oskar"], true)),
            "You, mira, oskar, and 2 others reacted with thumbs up emoji"
        );
        assert_eq!(
            tip(reaction("eyes", 2, &[], false)),
            "2 people reacted with eyes emoji"
        );
    }

    #[test]
    fn what_was_pressed_is_counted_before_the_forge_says_so() {
        let held = [reaction("rocket", 1, &[], true)];
        assert!(with_pressed(&held, &[("rocket", false)]).is_empty());
        let both = with_pressed(&held, &[("thumbs-up", true)]);
        assert_eq!(both[0], reaction("thumbs-up", 1, &[], true));
        assert_eq!(both[1], held[0]);
    }
}
