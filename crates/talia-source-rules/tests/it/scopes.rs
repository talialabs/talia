//! A server that is not told otherwise starts its agents in scopes of the
//! user's systemd, and those are real units of the machine the tests run on.
//! Cargo sets `TALIA_AGENT_SCOPES` empty for all that it starts
//! (`.cargo/config.toml`). This finds what starts a talia past that: a test
//! that clears the environment, a script that hands on the whole of it, one of
//! a shell or of Python, which cargo does not run, and the workflows. It reads source, so it does not see a script that a person
//! writes without any of these words.

use std::path::{Path, PathBuf};

const SWITCH: [&str; 2] = ["TALIA_AGENT_SCOPES", "agent_scope::SWITCH"];

/// Installs talia for the person who runs it, whose switch is their own.
const FOR_A_PERSON: [&str; 1] = ["scripts/install"];

/// Hand the whole environment to upstream's server, which talia's switch is
/// nothing to.
const UPSTREAM_ONLY: [&str; 3] = [
    "crates/talia-rpc/tests/interop/check-real-server.sh",
    "crates/talia-speech/tests/upstream/record.mjs",
    "parity/proof/altered-server.mjs",
];

fn files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if !path.is_dir() {
            found.push(path);
        } else if !matches!(
            entry.file_name().to_str(),
            Some("target" | "node_modules" | "expected")
        ) {
            files(&path, found);
        }
    }
}

/// `talia_native_testing::server_environment` sets the switch. The crate it is
/// from is looked at as any other file, so it has to name the switch itself.
fn takes_the_testing_environment(name: &str, text: &str) -> bool {
    !name.starts_with("native/crates/testing/")
        && text.contains("talia_native_testing")
        && text.contains("server_environment(")
}

/// Whether this file starts a talia that cargo's own value does not reach.
fn gets_past_cargo(name: &str, text: &str) -> bool {
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if name.starts_with(".github/workflows/") {
        return true;
    }
    if name.ends_with(".rs") {
        return has(&["CARGO_BIN_EXE_talia\")", "server_program()"])
            && has(&["env_clear(", "env: Some("]);
    }
    let first = text.lines().next().unwrap_or_default();
    let is_shell_or_python = name.ends_with(".sh")
        || name.ends_with(".py")
        || first.starts_with("#!") && (first.contains("sh") || first.contains("python"));
    if is_shell_or_python {
        let starts = [
            "\"serve\"",
            "'serve'",
            "serve --",
            "\"service\"",
            "'service'",
        ];
        let mut code = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'));
        return has(&["talia"]) && code.any(|line| starts.iter().any(|it| line.contains(it)));
    }
    has(&["...process.env"]) && has(&["\"serve\"", "'serve'"])
}

#[test]
fn what_starts_a_talia_past_cargo_says_whether_it_gets_scopes() {
    let top = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    for folder in [
        ".github/workflows",
        "crates",
        "native/crates",
        "native/looks",
        "native/scripts",
        "parity",
        "scripts",
    ] {
        files(&top.join(folder), &mut all);
    }
    let mut looked = 0;
    let mut silent = Vec::new();
    for path in all {
        let name = path.strip_prefix(&top).unwrap_or(&path);
        let name = name.to_string_lossy().replace('\\', "/");
        // The product's own code is what the switch is about.
        let is_product = name.contains("/src/") && !name.starts_with("native/crates/testing/");
        if is_product || UPSTREAM_ONLY.contains(&&*name) || FOR_A_PERSON.contains(&&*name) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if !gets_past_cargo(&name, &text) {
            continue;
        }
        looked += 1;
        if !SWITCH.iter().any(|word| text.contains(word))
            && !takes_the_testing_environment(&name, &text)
        {
            silent.push(name);
        }
    }
    assert!(looked > 10, "only {looked} files start a talia?");
    assert!(
        silent.is_empty(),
        "these start a server that would make real units of this machine's systemd: \
         set TALIA_AGENT_SCOPES there, empty unless scripts stand in for systemd \
         (crates/talia-source-rules/tests/it/scopes.rs): {silent:#?}"
    );
}
