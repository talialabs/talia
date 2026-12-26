//! Interface methods have default bodies so that fakes keep compiling. Some
//! defaults do nothing and report no error, so a missing implementation would
//! go unnoticed: this finds every default that the real service still has.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Where this list is, as a failure says it.
const HERE: &str = "crates/talia-source-rules/tests/it/defaults.rs";

/// Defaults the services may keep for now, as `Trait::method`. Remove a line
/// when the method is built; add one only with the reason.
const KNOWN: &[&str] = &[
    // Only OpenCode has something to do once its program is updated, as
    // upstream's `afterUpdate` (talia-opencode: the registered service).
    "ProviderStatus::after_update",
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
    // (talia-antigravity and talia-codex, for the one-click update).
    "ProviderStatus::program",
    // Only a reading that takes long is left to run by itself
    // (talia-antigravity); the others answer what `limits` answers.
    "ProviderStatus::recent_limits",
    // Only Antigravity's models are asked of its agent anew
    // (talia-antigravity); for the others a check brings them.
    "ProviderStatus::refresh_models",
    // Only Codex's login is watched for, as upstream (talia-codex): no other
    // driver of it looks for a sign-in in a terminal.
    "ProviderStatus::outside_changes",
    // Only OpenCode shows the windows of a key of its own beside a workspace's
    // reading (talia-opencode).
    "ProviderStatus::workspace_usage",
    // talia-codex reports windows in the form of the list already.
    "ProviderStatus::reported",
    // Only an instance whose entry changes between checks has one
    // (talia-acp-registry: a page its agent asks a person to open).
    "ProviderStatus::restate",
    // talia-turn-start: background work is left out so far.
    "RunControls::inherited_background_items",
    // talia-import: one pass over a copied home, during which no settings change.
    "SettingsReader::changes",
    "SettingsReader::values",
    // talia-acp-registry, talia-opencode and talia-pi read no checkout, as
    // upstream: no review guide is asked of them.
    "TextGenerator::investigate",
    // Its default refuses. Those that leave it out bring tools that nothing
    // here can take away (docs/design/as-built/talia-report-sender.md).
    "TextGenerator::ask_without_tools",
];

pub fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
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
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/");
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
    for entry in std::fs::read_dir(crates).expect("the crates").flatten() {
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
    files.retain(|file| {
        // A test module can be a folder of files.
        let inside = |module: &PathBuf| file.starts_with(module.with_extension(""));
        !only_tests.contains(file) && !only_tests.iter().any(inside)
    });
    // The default, and the files whose implementation leaves it in place.
    let mut kept: BTreeMap<String, Vec<String>> = BTreeMap::new();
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
                let path = file.strip_prefix(crates).unwrap_or(&file);
                for method in open.iter().filter(|method| !own.contains(method)) {
                    let at = format!("crates/{}", path.display());
                    kept.entry(format!("{name}::{method}"))
                        .or_default()
                        .push(at);
                }
            }
        }
    }
    for name in ["EventSink", "Outbox", "Reads", "Sessions", "Dispatcher"] {
        assert!(built.contains(name), "{name} has no implementation");
    }
    let mut wrong = Vec::new();
    for (default, files) in &kept {
        if !KNOWN.contains(&default.as_str()) {
            let files = files.join(" and ");
            wrong.push(format!(
                "add {default} to its impl in {files}, or list it with the reason in KNOWN in {HERE}"
            ));
        }
    }
    for known in KNOWN.iter().filter(|known| !kept.contains_key(**known)) {
        wrong.push(format!(
            "take {known} out of KNOWN in {HERE}: no implementation leaves it out"
        ));
    }
    assert!(wrong.is_empty(), "\nsource rules: {}", wrong.join("; "));
}
