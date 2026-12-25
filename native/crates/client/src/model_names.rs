//! What the web app puts on its model button: the server's short name, or the model's name without
//! its maker's and its family's, and without the sub-provider's (`modelShortName.ts`,
//! `providerIconUtils.ts`).

/// The beginnings of names that only say which family a model is of.
const FAMILIES: [&str; 6] = ["Claude ", "GPT-", "GPT ", "Gemini ", "Muse ", "Grok "];

/// Words that tell variants of a family apart and name no model by themselves.
const VARIANTS: &str = " pro flash mini max lite nano ultra plus fast turbo preview latest thinking \
                        reasoning build code image vision audio live custom tools exp experimental \
                        chat tts stt non transcribe ";

/// The families whose names a driver's own models begin with.
fn own(driver: &str) -> &'static [&'static str] {
    match driver {
        "codex" => &["GPT-", "GPT "],
        "claudeAgent" => &["Claude "],
        "antigravity" => &["Gemini "],
        "cursor" => &["Grok "],
        "muse" => &["Muse "],
        _ => &[],
    }
}

/// The words on the button. `short` is the server's own short name, `sub` its sub-provider, each
/// empty without one.
#[must_use]
pub fn button(driver: &str, name: &str, short: &str, sub: &str) -> String {
    let short = if short.is_empty() {
        shortened(driver, name)
    } else {
        short.to_owned()
    };
    unqualified(&short, sub).to_owned()
}

/// Words for a slug that no list names (`formatModelSlugName`): `claude-opus-5-5` as
/// `Claude Opus 5.5`, and a slug of a family it does not know as it is.
#[must_use]
pub fn from_slug(slug: &str) -> String {
    let (prefix, name) = slug.split_at(slug.rfind('/').map_or(0, |at| at + 1));
    let lower = name.to_ascii_lowercase();
    let numbered = |start: &str| {
        let rest = lower.strip_prefix(start);
        rest.is_some_and(|rest| rest.starts_with(|sign: char| sign.is_ascii_digit()))
    };
    if numbered("gpt-") {
        let mut words = format!("{prefix}GPT");
        let mut before = ' ';
        for letter in name.chars().skip(3) {
            words.push(if before == '-' {
                letter.to_ascii_uppercase()
            } else {
                letter
            });
            before = letter;
        }
        return words;
    }
    let families = [
        "claude-opus-",
        "claude-sonnet-",
        "claude-haiku-",
        "claude-fable-",
        "gemini-",
        "grok-",
        "composer-",
    ];
    if !families.iter().any(|family| numbered(family)) {
        return slug.to_owned();
    }
    let name = dotted(name).unwrap_or_else(|| name.to_owned());
    let capital = |part: &str| {
        let mut letters = part.chars();
        letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        })
    };
    let parts: Vec<String> = name.split('-').map(capital).collect();
    format!("{prefix}{}", parts.join(" "))
}

/// `claude-opus-5-5` with its version's two numbers joined by a dot.
fn dotted(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let digit = |sign: char| sign.is_ascii_digit();
    let family = lower.strip_prefix("claude-")?;
    let version = family.trim_start_matches(|sign: char| sign.is_ascii_lowercase());
    let major = version.strip_prefix('-')?;
    let after = major.trim_start_matches(digit);
    let minor = after.strip_prefix('-')?;
    let end = minor.trim_start_matches(digit);
    let digits = minor.len() - end.len();
    let whole = end.is_empty() || end.starts_with(['-', '[']);
    let found = version.len() < family.len() && after.len() < major.len();
    if !found || !(1..=2).contains(&digits) || !whole {
        return None;
    }
    let dash = name.len() - after.len();
    Some(format!("{}.{}", &name[..dash], &name[dash + 1..]))
}

/// The short name a model has: the server's, else its name without what its driver already says,
/// none where that leaves the name as it is.
pub(crate) fn short(driver: &str, name: &str, short: &str) -> Option<String> {
    if !short.is_empty() {
        return Some(short.to_owned());
    }
    Some(shortened(driver, name)).filter(|short| short != name)
}

fn shortened(driver: &str, name: &str) -> String {
    let plain = without_maker(name);
    let family = FAMILIES.iter().find_map(|family| {
        let rest = plain.strip_prefix(family)?.trim();
        // Off its own provider nothing else says which family "4 Pro" is of.
        let keep = if own(driver).contains(family) {
            words(rest).next().is_some()
        } else {
            names_a_model(rest)
        };
        Some(keep.then(|| {
            if rest.contains(char::is_whitespace) {
                rest.to_owned()
            } else {
                rest.replace('-', " ")
            }
        }))
    });
    match family.flatten() {
        Some(short) => short,
        None if names_a_model(plain) => plain.to_owned(),
        None => name.to_owned(),
    }
}

/// Without a leading `Maker: `.
fn without_maker(name: &str) -> &str {
    let Some((maker, rest)) = name.split_once(':') else {
        return name;
    };
    let in_a_maker =
        |sign: char| sign.is_ascii_alphanumeric() || matches!(sign, '_' | '.' | '&' | '-' | ' ');
    let is_maker = maker.starts_with(|sign: char| sign.is_ascii_uppercase())
        && maker.len() <= 25
        && maker.chars().all(in_a_maker);
    match rest.strip_prefix(' ') {
        Some(model) if is_maker && !model.starts_with(char::is_whitespace) && !model.is_empty() => {
            model
        }
        _ => name,
    }
}

/// The words that are not a version, what stands in brackets left out.
fn words(name: &str) -> impl Iterator<Item = String> {
    let mut outside = String::new();
    let mut rest = name;
    while let Some((before, after)) = rest.split_once('(') {
        let Some((_, after)) = after.split_once(')') else {
            break;
        };
        outside.push_str(before);
        outside.push(' ');
        rest = after;
    }
    outside.push_str(rest);
    let split: Vec<String> = outside
        .split(|sign: char| sign.is_whitespace() || sign == '-')
        .filter(|word| !word.is_empty() && !is_version(word))
        .map(str::to_lowercase)
        .collect();
    split.into_iter()
}

/// `5`, `v4.1` or `3o`.
fn is_version(word: &str) -> bool {
    let number = word.strip_prefix(['v', 'V']).unwrap_or(word);
    let number = number
        .strip_suffix(|sign: char| sign.is_ascii_alphabetic())
        .unwrap_or(number);
    number
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit()))
}

fn names_a_model(name: &str) -> bool {
    words(name).any(|word| !VARIANTS.contains(&format!(" {word} ")))
}

/// Without a leading sub-provider and what joins it to the rest.
pub(crate) fn unqualified<'a>(name: &'a str, sub: &str) -> &'a str {
    let sub = sub.trim();
    let Some((head, rest)) = name.split_at_checked(sub.len()) else {
        return name;
    };
    if sub.is_empty() || head.to_lowercase() != sub.to_lowercase() {
        return name;
    }
    let spaced = rest.trim_start();
    let model = match spaced.strip_prefix(['.', ':', '/', '-']) {
        Some(model) => model,
        None if spaced.len() < rest.len() => spaced,
        None => return name,
    };
    match model.trim() {
        "" => name,
        model => model,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::catalog::Catalog;
    use crate::wire::ModelSelection;

    #[test]
    fn the_button_says_what_the_web_apps_does() {
        let answers: Vec<Value> =
            serde_json::from_str(include_str!("../tests/upstream/expected/model-names.json"))
                .expect("recorded answers");
        assert!(answers.len() > 20);
        for answer in answers {
            let text = |key: &str| answer[key].as_str().expect("a text");
            let words = button(text("driver"), text("name"), "", text("subProvider"));
            assert_eq!(words, text("words"), "{answer}");
        }
    }

    #[test]
    fn a_provider_that_is_off_or_a_model_in_no_list_is_named_as_the_web_app_does() {
        let answers: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/model-button.json"))
                .expect("recorded answers");
        for name in answers["names"].as_array().expect("names") {
            let slug = name["slug"].as_str().expect("a slug");
            assert_eq!(from_slug(slug), name["name"].as_str().expect("a name"));
        }
        let cases = answers["cases"].as_array().expect("cases");
        assert!(cases.len() > 20);
        for case in cases {
            let text = |key: &str| case[key].as_str().expect("a text");
            let catalog = Catalog::read(&json!({"providers": [{
                "instanceId": "one", "driver": case["driver"], "enabled": case["enabled"],
                "installed": !case["models"].as_array().expect("models").is_empty(),
                "availability": case["availability"], "models": case["models"],
            }]}));
            let wanted = ModelSelection {
                instance_id: "one".to_owned(),
                model: text("slug").to_owned(),
                options: Vec::new(),
            };
            let shown = catalog.shown(&catalog.taken(&wanted, true));
            let model = shown.model.map(|model| model.slug.as_str());
            let off = case["enabled"] == json!(false) || case["availability"] != "available";
            if case["replaced"] == json!(true) && off {
                // Nothing is sent to a provider that is turned off, so the thread's model stays.
                assert_eq!(shown.words, text("slug"), "{case}");
                assert_eq!(model, None, "{case}");
                continue;
            }
            assert_eq!(shown.words, text("words"), "{case}");
            assert_eq!(json!(shown.unavailable), case["unavailable"], "{case}");
            // The recorder asks for the model by its name alone, which this one's marker is not.
            if text("slug") != "default" {
                assert_eq!(model, case["model"].as_str(), "{case}");
            }
        }
    }

    #[test]
    fn the_servers_short_name_comes_first() {
        assert_eq!(button("claudeAgent", "Claude Opus 5.5", "Opus", ""), "Opus");
    }
}
