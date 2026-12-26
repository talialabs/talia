//! A question to Codex without tools. `codex` is a script here that offers the
//! tools a test gives it, as the real one does: to whoever is its model.

use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};
use talia_kernel::{TextGenerator as _, TextQuestion};

use crate::codex::{factory_with, from};

const WORDS: &str = "What a person wrote about $deploy.";
const SCRIPT: &str = r##"#!/bin/bash
dir=$(dirname "$0")
all="$*"
case $all in
*"debug models"*) cat "$dir/models"; exit ;;
*"mcp list"*) echo '[]'; exit ;;
--version) echo "codex-cli $(cat "$dir/version")"; exit ;;
esac
input=$(cat)
if [[ $all =~ model_providers.talia_look=.*http://127.0.0.1:([0-9]+)/v1 ]]; then
  printf '%s\n' "$@" >"$dir/look.args"
  printf '%s' "$input" >"$dir/look.input"
  [ -f "$dir/offers" ] || exit 1
  body=$(cat "$dir/offers")
  exec 3<>"/dev/tcp/127.0.0.1/${BASH_REMATCH[1]}"
  printf 'POST /v1/responses HTTP/1.1\r\nHost: x\r\nContent-Length: %s\r\n\r\n%s' "${#body}" "$body" >&3
  cat <&3 >/dev/null
  exit 1
fi
printf '%s\n' "$@" >"$dir/ask.args"
printf '%s' "$input" >"$dir/ask.input"
while [ "$1" != --output-last-message ]; do shift; done
echo '{"title":"Written"}' >"$2"
"##;

struct Asked {
    answer: Result<Value, String>,
    /// What the run that answers got, if there was one.
    words: Option<String>,
    looked: String,
    args: String,
    has_models: bool,
}

async fn ask(offers: Option<&Value>, models: &str) -> Asked {
    ask_one(offers, models, "0.180.0", "mine").await
}

async fn ask_one(offers: Option<&Value>, models: &str, version: &str, model: &str) -> Asked {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let program = dir.join("codex");
    std::fs::write(&program, SCRIPT).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(dir.join("models"), models).unwrap();
    std::fs::write(dir.join("version"), version).unwrap();
    if let Some(offers) = offers {
        std::fs::write(dir.join("offers"), offers.to_string()).unwrap();
    }
    let (factory, _) = factory_with(dir, 0, |host| {
        host.process_env
            .insert("PATH".into(), "/usr/bin:/bin".into());
        host.spawn = std::sync::Arc::new(talia_codex_client::spawn);
    });
    let question = TextQuestion {
        project: None,
        instance: json!({ "config": {
            "binaryPath": program, "customModels": ["mine"],
            "launchArgs": "--strict-config --enable shell_tool -c features.shell_tool=true",
        } }),
        selection: from(json!({ "instanceId": "codex", "model": model })),
        cwd: dir.display().to_string(),
        prompt: WORDS.to_owned(),
        attachments: Vec::new(),
        schema: r#"{"properties":{"title":{}}}"#,
        for_title: false,
    };
    let answer = factory.ask_without_tools(&question).await;
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let args = read("ask.args").unwrap_or_default();
    Asked {
        answer,
        words: read("ask.input"),
        looked: read("look.input").unwrap_or_default(),
        has_models: args
            .lines()
            .any(|arg| arg.starts_with("model_catalog_json=")),
        args,
    }
}

fn only_the_harmless_one() -> Value {
    json!({ "input": [{ "type": "additional_tools", "tools": [
        { "type": "namespace", "name": "message_user",
            "tools": [{ "type": "function", "name": "request_user_input" }] },
    ] }] })
}

const MODELS: &str = r#"{"models":[{"slug":"mine","shell_type":"unified_exec"}]}"#;

#[tokio::test]
async fn a_codex_without_tools_is_asked() {
    let asked = ask(Some(&only_the_harmless_one()), MODELS).await;
    assert_eq!(asked.answer, Ok(json!({ "title": "Written" })));
    // A stranger's `$name` would load that skill.
    let words = asked.words.as_deref();
    assert_eq!(words, Some("What a person wrote about $ deploy."));
    assert_ne!(asked.looked, WORDS);
    assert!(asked.has_models);
    let args: Vec<&str> = asked.args.lines().collect();
    assert!(!args.contains(&"--strict-config"));
    // The person's own switches come first, so they lose.
    let last = |what: &str| args.iter().rposition(|arg| *arg == what);
    assert!(last("features.shell_tool=false") > last("features.shell_tool=true"));
    assert!(last("features.shell_tool=false") > last("shell_tool"));
    assert!(args.contains(&"features.context_management=false"));
    assert!(args.contains(&"notify=[]"));
    assert!(args.contains(&"web_search=\"disabled\""));
    assert!(!asked.args.contains("talia_look"));
}

/// The words of the person and of strangers do not even reach it.
#[tokio::test]
async fn a_codex_with_any_tool_is_not_asked() {
    let mut also = only_the_harmless_one();
    also["tools"] = json!([{ "type": "web_search" }]);
    for offers in [
        Some(json!({ "tools": [{ "type": "function", "name": "exec_command" }] })),
        Some(also),
        // Nothing is known of one that offers none: it may offer them elsewhere.
        Some(json!({ "input": [] })),
        // It has ended without a question.
        None,
    ] {
        let asked = ask(offers.as_ref(), MODELS).await;
        let why = asked.answer.unwrap_err();
        assert!(why.contains("cannot be kept from its tools"), "{why}");
        assert_eq!(asked.words, None, "{offers:?}");
    }
    let asked = ask(Some(&only_the_harmless_one()), "error").await;
    assert!(asked.answer.is_err());
    assert_eq!(asked.words, None);
}

/// What an unknown one offers with a sign-in cannot be seen, and another model
/// than the chosen one is not taken.
#[tokio::test]
async fn another_version_or_model_is_not_asked() {
    let offers = only_the_harmless_one();
    let asked = ask_one(Some(&offers), MODELS, "0.181.0", "mine").await;
    let why = asked.answer.unwrap_err();
    assert!(why.contains("This one is 0.181.0."), "{why}");
    assert_eq!((asked.words, &*asked.looked), (None, ""));
}
