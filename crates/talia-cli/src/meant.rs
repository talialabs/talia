//! What a wrong word on the line of any command may have meant. `spec::read` says it for the
//! commands of this crate; `talia-server` reads the others itself and asks here.

use crate::commands;
use crate::spec::{Kind, Spec, distance};

/// How many letters may be wrong, as upstream's.
const NEAR: usize = 2;

fn nearest<'a>(wrong: &str, known: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let near = known.map(|name| (distance(wrong, name), name));
    let near = near.filter(|(off, _)| *off <= NEAR && *off < wrong.chars().count());
    near.min_by_key(|(off, _)| *off).map(|(_, name)| name)
}

/// The command, as `talia connect status`, or the option that stands closest to the first word
/// that is neither. None if all are known or nothing is close. The rest of the line is not in it.
pub fn meant(arguments: &[String]) -> Option<String> {
    let mut path: Vec<&'static Spec> = Vec::new();
    let mut words = arguments.iter().take_while(|word| *word != "--");
    while let Some(word) = words.next() {
        let last = path.last().copied();
        let flags = last.unwrap_or(&commands::SERVER_ROOT).flags;
        if let Some(option) = word.strip_prefix("--") {
            let (name, has_value) = match option.split_once('=') {
                Some((name, _)) => (name, true),
                None => (option, false),
            };
            let of_all = ["help", "version", "wizard", "no-wizard", "completions"];
            if of_all.contains(&name) {
                continue;
            }
            if name == "log-level" {
                if !has_value {
                    words.next();
                }
                continue;
            }
            let is = |flag: &str| name == flag || crate::spec::aliases(flag).any(|it| it == name);
            let is_off = |flag: &str| name.strip_prefix("no-") == Some(flag);
            let known = flags
                .iter()
                .find(|flag| is(flag.name) || flag.kind == Kind::Switch && is_off(flag.name));
            match known {
                Some(flag) if flag.kind != Kind::Switch && !has_value => {
                    words.next();
                }
                Some(_) => {}
                None => {
                    let near = nearest(name, flags.iter().map(|flag| flag.name));
                    return near.map(|name| format!("--{name}"));
                }
            }
        } else if !word.starts_with('-') {
            let below: Vec<&'static Spec> = match last {
                Some(spec) => spec.commands.iter().collect(),
                None => commands::top().collect(),
            };
            // What a command without others takes is the person's own.
            if below.is_empty() {
                return None;
            }
            if let Some(command) = below.iter().find(|command| command.name == word) {
                path.push(command);
                continue;
            }
            let near = nearest(word, below.iter().map(|command| command.name))?;
            let before = path.iter().map(|command| command.name);
            let whole: Vec<&str> = ["talia"].into_iter().chain(before).chain([near]).collect();
            return Some(whole.join(" "));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_wrong_word_gets_the_closest_one() {
        for (typed, near) in [
            ("conect", Some("talia connect")),
            ("connect statsu", Some("talia connect status")),
            (
                "connect request cancle",
                Some("talia connect request cancel"),
            ),
            ("service instal --lan", Some("talia service install")),
            ("up --lam", Some("--lan")),
            ("up --no-conect", None),
            ("connect --base-dir statsu --jsn", Some("--json")),
            (
                "connect --base-dir=x --no-yes --hedless",
                Some("--headless"),
            ),
            ("--log-level debug updat", Some("talia update")),
            ("tunnel setup --adress https://a.example", Some("--address")),
            // What is right, and what is like nothing.
            ("connect status --json", None),
            ("--log-ws-events thread", None),
            ("serve conect", None),
            ("my-project", None),
            ("xy", None),
            ("-- conect", None),
        ] {
            let words: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
            assert_eq!(meant(&words).as_deref(), near, "{typed}");
        }
    }
}
