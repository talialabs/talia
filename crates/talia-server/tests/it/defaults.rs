//! Interface methods have default bodies so that fakes keep compiling. Some
//! defaults do nothing and report no error, so a missing implementation would
//! go unnoticed: this finds every default that the real service still has.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Defaults the services may keep for now, as `Trait::method`. Remove a line
/// when the method is built; add one only with the reason.
const KNOWN: &[&str] = &[
    // talia-claude: Claude's own are in talia-providers and talia-launch.
    "DriverFactory::status",
    "DriverFactory::text_generator",
    // Only a driver that upstream gives a rule of the periodic check of its
    // own overrides these (talia-opencode, talia-codex), and only one that
    // records what a check found the last (talia-codex, talia-kiro).
    "ProviderStatus::check_deferring",
    "ProviderStatus::checks_on_interval",
    "ProviderStatus::rereads_limits",
    // talia-codex and talia-antigravity: not built yet, see their notes in
    // docs/design/as-built/.
    "ProviderStatus::folder",
    "ProviderStatus::limits",
    // Only a driver that picks the program itself says which one runs
    // (talia-antigravity, for its one-click update).
    "ProviderStatus::program",
    // Only a reading that takes long is left to run by itself
    // (talia-antigravity); the others answer what `limits` answers.
    "ProviderStatus::recent_limits",
    // Only Antigravity's models are asked of its agent anew
    // (talia-antigravity); for the others a check brings them.
    "ProviderStatus::refresh_models",
    // talia-codex reports windows in the form of the list already.
    "ProviderStatus::reported",
    // Only an instance whose entry changes between checks has one
    // (talia-acp-registry: a page its agent asks a person to open).
    "ProviderStatus::restate",
    // talia-turn-start: background work is left out so far.
    "RunControls::inherited_background_items",
    // talia-import: one pass over a copied home, during which no settings change.
    "SettingsReader::changes",
    // talia-acp-registry, talia-opencode and talia-pi read no checkout, as
    // upstream: no review guide is asked of them.
    "TextGenerator::investigate",
];

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// The body of the block whose head starts at the beginning of `text`. The code
/// is formatted, so it ends at the first line that is only a brace.
fn block(text: &str) -> &str {
    &text[..text.find("\n}").unwrap_or(text.len())]
}

/// The names of the functions directly in a block, and whether each has a body.
fn functions(block: &str) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    let mut lines = block.lines();
    while let Some(line) = lines.next() {
        let head = line.strip_prefix("    ").unwrap_or_default();
        let head = head.strip_prefix("async ").unwrap_or(head);
        let Some(rest) = head.strip_prefix("fn ") else {
            continue;
        };
        let name = rest.split(['(', '<']).next().unwrap_or_default().to_owned();
        let mut end = line;
        while !end.ends_with([';', '{', '}']) {
            let Some(next) = lines.next() else { break };
            end = next;
        }
        found.push((name, !end.ends_with(';')));
    }
    found
}

#[test]
fn no_service_keeps_a_default() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut defaults: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in ["ports.rs", "reads.rs", "sink.rs", "outbox.rs"] {
        let text = std::fs::read_to_string(crates.join("talia-kernel/src").join(file))
            .expect("an interface");
        for (at, _) in text.match_indices("\npub trait ") {
            let body = block(&text[at + 1..]);
            let name = body["pub trait ".len()..].split([':', ' ', '{']).next();
            let open = functions(body).into_iter().filter(|(_, body)| *body);
            let open: Vec<String> = open.map(|(name, _)| name).collect();
            defaults.insert(name.unwrap_or_default().to_owned(), open);
        }
    }
    assert!(defaults["EventSink"].contains(&"reserve_turn_item".to_owned()));

    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).expect("the crates").flatten() {
        if entry.file_name() != "talia-kernel" {
            sources(&entry.path().join("src"), &mut files);
        }
    }
    // Modules that are only compiled for tests have files of their own.
    let mut only_tests = BTreeSet::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        for after in text.split("#[cfg(test)]\nmod ").skip(1) {
            if let Some((name, _)) = after
                .split_once(';')
                .filter(|(name, _)| !name.contains(' '))
            {
                only_tests.insert(file.with_file_name(format!("{name}.rs")));
            }
        }
    }
    files.retain(|file| !only_tests.contains(file));
    let mut kept = BTreeSet::new();
    let mut built = BTreeSet::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        // Fakes sit in the test modules at the end of a file.
        let text = text.split("#[cfg(test)]").next().unwrap_or_default();
        for (name, open) in &defaults {
            let marker = format!("\nimpl {name} for ");
            for (at, _) in text.match_indices(&marker) {
                built.insert(name.clone());
                let own: Vec<String> = functions(block(&text[at + 1..]))
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect();
                let missing = open.iter().filter(|method| !own.contains(method));
                kept.extend(missing.map(|method| format!("{name}::{method}")));
            }
        }
    }
    for name in ["EventSink", "Outbox", "Reads", "Sessions", "Dispatcher"] {
        assert!(built.contains(name), "{name} has no implementation");
    }
    let known: BTreeSet<String> = KNOWN.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(kept, known, "left: found, right: known");
}
