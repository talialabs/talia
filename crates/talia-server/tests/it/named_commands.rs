//! Every `talia …` that the server's words and the docs tell a person to type is
//! a command that this program has.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use talia_server::options::{self, Surroundings, USAGE};

/// What other programs run, each with exactly these words (`src/main.rs`).
const NOT_FOR_PEOPLE: &[&str] = &[
    "service last-migration",
    "service server-version",
    "service finish-update",
    "service finish-by-hand",
    "service take-over",
    "service finish-left",
    "service tailscale",
    "acp-mcp-bridge",
    "acp-mcp-call",
    "__managed-chatgpt-token",
];

/// A text that goes on in the next line of the source.
static GOES_ON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\\n\s*").expect("a pattern"));
static QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"`(?:[^`\s]*/)?talia ([^`]+)`").expect("a pattern"));
/// `Around::command` puts the program before these.
static MADE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\.command\(\s*(?:&format!\()?"([^"]+)""#).expect("a pattern"));
/// A guide leaves the program's name away, and has blocks to paste.
static SHORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"`(service [^`]+)`").expect("a pattern"));
static BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^ {4,}(?:\S*/)?talia (.+)$").expect("a pattern"));
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z_][a-z_-]*$").expect("a pattern"));

/// Each command named in `text`, as its words up to the first that is none:
/// `talia auth session revoke <id>` is `auth session revoke`, and
/// `talia tunnel status|remove` is two.
fn named(text: &str, place: &str) -> Vec<String> {
    let text = GOES_ON.replace_all(text, "");
    let kinds: &[&Regex] = if place.ends_with(".md") {
        &[&QUOTED, &SHORT, &BLOCK]
    } else if place.starts_with("crates/talia-service/") {
        &[&QUOTED, &MADE]
    } else {
        &[&QUOTED]
    };
    let lines = kinds.iter().flat_map(|kind| kind.captures_iter(&text));
    lines.flat_map(|line| commands(&line[1])).collect()
}

fn commands(line: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    for part in line.split_whitespace() {
        let part = part.trim_end_matches(',');
        let choices: Vec<&str> = part.split('|').collect();
        if !choices.iter().all(|choice| WORD.is_match(choice)) {
            break;
        }
        let before = std::mem::take(&mut found);
        for start in &before {
            found.extend(choices.iter().map(|choice| format!("{start} {choice}")));
        }
    }
    let found = found.into_iter().map(|words| words.trim().to_owned());
    found.filter(|words| !words.is_empty()).collect()
}

fn files(folder: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        // Upstream's own words, and those of tests.
        if ["upstream", "tests", "tests.rs", "target", "vendor"].contains(&name.as_str()) {
            continue;
        }
        if path.is_dir() {
            files(&path, found);
        } else if name.ends_with(".rs") || name.ends_with(".md") {
            found.push(path);
        }
    }
}

/// Without this a first word that is no command is the folder to start in.
fn is_a_folder(word: &str) -> bool {
    if ["start", "serve"].contains(&word) || talia_cli::claims(&[word.to_owned()]) {
        return false;
    }
    let around = Surroundings {
        env: &|_| None,
        home: Some("/home/somebody".into()),
        cwd: "/work".into(),
        program: None,
    };
    let read = options::parse([word.into()], &around);
    match read {
        Ok(command) => matches!(command, options::Command::Run(_)),
        Err(why) => why.to_string().contains("no command and no folder"),
    }
}

/// Why `talia <words>` is no command.
fn refused(home: &Path, words: &str) -> Option<String> {
    let all: Vec<&str> = words.split(' ').collect();
    if is_a_folder(all[0]) {
        return Some("this would start talia in a folder of that name".to_owned());
    }
    let ran = Command::new(env!("CARGO_BIN_EXE_talia"))
        .args(&all)
        .arg("--help")
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env(talia_agent_scope::SWITCH, "")
        .current_dir(home)
        .output()
        .expect("talia runs");
    let said = String::from_utf8_lossy(&ran.stderr);
    let first = said.lines().next().unwrap_or_default().to_owned();
    (!ran.status.success()).then_some(first)
}

#[test]
fn every_command_that_is_named_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = vec![root.join("README.md")];
    for folder in ["docs", "crates", "native/crates"] {
        files(&root.join(folder), &mut all);
    }
    let mut places: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut add = |words: Vec<String>, place: &str| {
        for words in words {
            places.entry(words).or_default().insert(place.to_owned());
        }
    };
    for file in &all {
        let place = file.strip_prefix(&root).unwrap().display().to_string();
        let text = std::fs::read_to_string(file).unwrap();
        let text = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
        add(named(text, &place), &place);
    }
    // The lines before the first empty one; below it talia is spoken of.
    for line in USAGE.lines().take_while(|line| !line.is_empty()) {
        if let Some((_, words)) = line.split_once(" talia ") {
            add(commands(words), "the help");
        }
    }
    assert!(places.len() > 40, "hardly any is found: {places:?}");

    let home = tempfile::tempdir().unwrap();
    let wrong: Vec<String> = places
        .iter()
        .filter(|(words, _)| !NOT_FOR_PEOPLE.contains(&words.as_str()))
        .filter_map(|(words, places)| {
            let why = refused(home.path(), words)?;
            Some(format!("talia {words}: {why} {places:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_command_that_does_not_exist_is_found_wherever_it_stands() {
    let home = tempfile::tempdir().unwrap();
    let told = "\"When it has ended, run \\\n   `talia service begin`.\"";
    assert_eq!(named(told, "main.rs"), ["service begin"]);
    assert_eq!(
        named("`~/x/talia auth session list|end <id>`", "x.rs"),
        ["auth session list", "auth session end"]
    );
    assert_eq!(
        named(
            "around.command(\"up --lan\")",
            "crates/talia-service/src/up.rs"
        ),
        ["up"]
    );
    assert_eq!(named("until `service begin`.", "x.md"), ["service begin"]);
    assert_eq!(named("run\n\n    talia begin --now\n", "x.md"), ["begin"]);
    for words in ["service begin", "auth session end", "begin"] {
        assert!(refused(home.path(), words).is_some(), "{words}");
    }
}
