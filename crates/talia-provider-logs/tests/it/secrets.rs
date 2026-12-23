//! What a record holds that must not reach a file, however it is written.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use serde_json::{Value, json};
use talia_provider::{NativeLog, NativeSink as _};
use talia_provider_logs::{Limits, Redactor, Sink, Stream};

use crate::support::Logs;

async fn attached(logs: &Logs) -> (Sink, NativeLog) {
    let sink = Sink::default();
    sink.attach(logs.open(Limits::default()).await);
    let log = NativeLog::new(sink.session("agent", "session-1", "one"));
    (sink, log)
}

/// Closes the store and reads what went to thread `one`.
async fn written(logs: &Logs, sink: &Sink) -> String {
    sink.store().unwrap().close().await;
    fs::read_to_string(logs.file("one")).unwrap()
}

fn echo(sink: &Sink, text: &str) {
    let event = json!({ "output": text });
    let store = sink.store().unwrap();
    store.write(Stream::Orchestration, Some("one"), &event);
}

fn environment(variables: &[(&str, &str)]) -> Value {
    let variables = variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).into()));
    json!({ "env": variables.collect::<serde_json::Map<_, Value>>() })
}

#[tokio::test]
async fn a_known_value_goes_whole_before_a_pattern_takes_half() {
    let logs = Logs::new();
    let (sink, _) = attached(&logs).await;
    sink.hide(&environment(&[("DB_PASSWORD", "abc&defghi")]));
    echo(&sink, "DB_PASSWORD=abc&defghi");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("defghi"), "{content}");
}

#[tokio::test]
async fn what_follows_a_flag_for_a_secret_is_taken_out_and_learnt() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    let args = [
        "--token",
        "flagged-value-123",
        "--api-key=flagged-value-456",
        "--port",
        "8080-kept",
    ];
    log.sent(
        "acp.json-rpc",
        &json!({"params": {"mcpServers": [{"args": args}]}, "command": args}),
    );
    echo(&sink, "said flagged-value-123 and flagged-value-456");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("flagged-value"), "{content}");
    assert!(content.contains("8080-kept"), "{content}");
}

#[tokio::test]
async fn more_names_of_variables_say_secret() {
    let logs = Logs::new();
    let (sink, _) = attached(&logs).await;
    let secret = [
        ("SMTP_PASS", "value-of-pass"),
        ("SSH_PASSPHRASE", "value-of-phrase"),
        ("MYSQL_PWD", "value-of-pwd"),
        ("SENTRY_DSN", "value-of-dsn"),
        ("GH_PAT", "value-of-pat"),
    ];
    let kept = [
        ("PWD", "/kept/working"),
        ("OLDPWD", "/kept/older"),
        ("PYTHONPATH", "/kept/python"),
        ("DATABASE_HOST", "kept-host"),
    ];
    sink.hide(&environment(&secret));
    sink.hide(&environment(&kept));
    sink.hide(&environment(&[(
        "DATABASE_URL",
        "postgres://app:value-in-url@db.local/app",
    )]));
    let values = secret.iter().chain(&kept).map(|(_, value)| *value);
    echo(&sink, &values.collect::<Vec<_>>().join(" "));
    echo(&sink, "value-in-url");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("value-"), "{content}");
    for (_, value) in kept {
        assert!(content.contains(value), "{value}: {content}");
    }
}

#[test]
fn more_shapes_are_cut_out_of_text() {
    let redactor = Redactor::new().unwrap();
    // In two pieces, so that no scan takes these for secrets of this file.
    let pem = [
        ["-----BEGIN RSA PRIV", "ATE KEY-----\nTUlJRW9kept\n"].concat(),
        ["-----END RSA PRIV", "ATE KEY-----"].concat(),
    ]
    .concat();
    let open = ["-----BEGIN PRIV", "ATE KEY-----\nTUlJRW9kept\n"].concat();
    let lines = [
        "SESSION_KEY=abc123def".to_owned(),
        "aws_secret_access_key = abc123def".to_owned(),
        "db:\n  password: abc123def\n".to_owned(),
        "client_secret: \"abc123def\"".to_owned(),
        "PROXY_PASS=abc123def".to_owned(),
        "password: 'abc123def'".to_owned(),
        "started mcp-server --token abc123def --port 80".to_owned(),
        r#"Output: {"AWS_SECRET_ACCESS_KEY":"abc123def"}"#.to_owned(),
        pem,
        open,
        ["sk_", "live_", "abc123defghijklmnop"].concat(),
        ["npm", "_", "abc123def4567890abc123def4567890abcd"].concat(),
        ["hf", "_", "abc123def4567890abc123def4567890ab"].concat(),
    ];
    for line in lines {
        let cleaned = redactor.clean(&line);
        for part in ["abc123", "TUlJ"] {
            assert!(!cleaned.contains(part), "{line}: {cleaned}");
        }
    }
    for line in [
        "PWD=/kept OLDPWD=/kept",
        "if token == other { keyboard: us }",
        "npm_config_registry=https://registry.local",
        // What says why something failed, and code.
        "failed to read credentials: permission denied",
        "could not read the secret: No such file or directory",
        "invalid password: must be longer",
        "refused these credentials: 401 Unauthorized",
        "type Login = { password: string }",
        "const secret = await read(name)",
        "foreign_key: users.id",
        "idempotency_key=run-12 subject_key = 5",
        "app --max-tokens 40960000 --token <TOKEN>",
    ] {
        assert_eq!(redactor.clean(line), line);
    }
}

#[tokio::test]
async fn a_providers_key_in_opencodes_list_is_secret() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    log.received(
        "opencode.http",
        &json!({"method": "GET", "path": "/provider?directory=x", "status": 200,
            "body": {"all": [{"id": "acme", "key": "provider-held-value"}]}}),
    );
    log.received("opencode.http", &json!({"type": "lsp", "key": "kept-name"}));
    echo(&sink, "provider-held-value");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("provider-held"), "{content}");
    assert!(content.contains("kept-name"), "{content}");
}

/// What the environment and the settings hold is never forgotten, and one
/// record cannot push out what others named.
#[tokio::test]
async fn many_secrets_push_out_neither_the_environment_nor_each_other() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    sink.hide(&environment(&[("ACME_TOKEN", "environment-value-1")]));
    log.received("acp.json-rpc", &json!({"password": "earlier-value-1"}));
    let many: Vec<Value> = (0..3_000)
        .map(|id| json!({ "password": format!("many-value-{id:05}") }))
        .collect();
    log.received("acp.json-rpc", &json!({ "items": many }));
    echo(&sink, "earlier-value-1");
    let store = sink.store().unwrap();
    for id in 0..2_500 {
        let event = json!({ "password": format!("later-value-{id:05}") });
        store.write(Stream::Native, Some("other"), &event);
    }
    echo(&sink, "environment-value-1");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("earlier-value-1"), "{content}");
    assert!(!content.contains("environment-value-1"), "{content}");
}

#[tokio::test]
async fn what_is_hidden_before_the_store_is_there_is_kept() {
    let logs = Logs::new();
    let sink = Sink::default();
    sink.hide(&environment(&[("ACME_TOKEN", "early-setting-value")]));
    let log = NativeLog::new(sink.session("agent", "session-1", "one"));
    let name = std::ffi::OsString::from("OTHER_TOKEN");
    let value = std::ffi::OsString::from("early-spawned-value");
    log.environment([(&name, &value)]);
    log.sent("acp.json-rpc", &json!({"password": "early-frame-value"}));
    sink.attach(logs.open(Limits::default()).await);
    echo(
        &sink,
        "early-setting-value early-spawned-value early-frame-value",
    );
    let content = written(&logs, &sink).await;
    assert!(!content.contains("early-"), "{content}");
}

#[tokio::test]
async fn json_in_a_string_is_looked_into() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    let quoted = "quo\"ted-value-77";
    sink.hide(&environment(&[("ACME_TOKEN", quoted)]));
    let once = talia_json::stringify(&json!({ "b": quoted }));
    let twice = talia_json::stringify(&json!({ "a": once }));
    echo(&sink, &format!("result: {once}"));
    echo(&sink, &format!("result: {twice}"));
    let named = talia_json::stringify(&json!({ "password": "named-inside-1" }));
    log.received("acp.json-rpc", &json!({ "output": named }));
    echo(&sink, "named-inside-1");
    let content = written(&logs, &sink).await;
    for part in ["ted-value-77", "named-inside-1"] {
        assert!(!content.contains(part), "{part}: {content}");
    }
}

#[tokio::test]
async fn a_word_a_record_names_is_not_taken_out_of_everything() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    sink.hide(&environment(&[("ACME_TOKEN", "payload")]));
    log.received("acp.json-rpc", &json!({"password": "string"}));
    log.received("acp.json-rpc", &json!({"text": "a string of words"}));
    let content = written(&logs, &sink).await;
    assert!(content.contains("a string of words"), "{content}");
    // Keys are never replaced.
    assert!(content.contains(r#""payload":{"#), "{content}");
}

#[tokio::test]
async fn an_answer_to_a_question_marked_secret_is_taken_out() {
    let logs = Logs::new();
    let sink = Sink::default();
    sink.attach(logs.open(Limits::default()).await);
    let log = NativeLog::new(sink.session("codex", "session-1", "one"));
    let protocol = "codex.app-server";
    log.sent(
        protocol,
        &json!({"id": 1, "method": "thread/start", "params": {"config": {
            "shell_environment_policy.set.T3CODE_THREAD_ID": "one"}}}),
    );
    log.received(
        protocol,
        &json!({"id": 1, "result": {"thread": {"id": "n"}}}),
    );
    log.received(
        protocol,
        &json!({"id": 9, "method": "item/tool/requestUserInput", "params": {"threadId": "n",
            "questions": [{"id": "code-q", "isSecret": true}, {"id": "name-q"}]}}),
    );
    // The server's event is made before Codex is answered.
    let answers = json!({"code-q": "typed-42x", "name-q": "kept-answer"});
    let event = json!({"payload": {"answers": answers}});
    let store = sink.store().unwrap();
    store.write(Stream::Orchestration, Some("one"), &event);
    log.sent(
        protocol,
        &json!({"id": 9, "result": {"answers": {
            "code-q": {"answers": ["typed-42x"]}, "name-q": {"answers": ["kept-answer"]}}}}),
    );
    echo(&sink, "typed-42x");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("typed-42x"), "{content}");
    assert!(content.contains("kept-answer"), "{content}");
}

#[tokio::test]
async fn older_files_are_the_owners_alone_too() {
    let logs = Logs::new();
    let older = logs.folder.path().join("events.idle.log.3");
    fs::write(&older, "").unwrap();
    fs::set_permissions(&older, fs::Permissions::from_mode(0o644)).unwrap();
    // The test's clock is years ahead of the files.
    let limits = Limits {
        max_age: Duration::from_secs(u32::MAX.into()),
        ..Limits::default()
    };
    logs.open(limits).await.close().await;
    let mode = fs::metadata(&older).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// A user's name is known and the password beside it is not: a pattern still
/// has to take both.
#[tokio::test]
async fn a_known_value_does_not_hide_the_secret_beside_it() {
    let logs = Logs::new();
    let (sink, _) = attached(&logs).await;
    sink.hide(&environment(&[
        ("BASIC_AUTH_USER", "deployer"),
        ("TOKEN_TYPE", "bearer"),
    ]));
    echo(&sink, "https://deployer:unknown2x@git.local/a");
    echo(&sink, "authorization: bearer unknown2xghij1234567");
    echo(&sink, "sent bearer unknown2xghij1234567 there");
    echo(&sink, "deployer is known");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("unknown2x"), "{content}");
    assert!(!content.contains("deployer"), "{content}");
    assert!(content.contains("<redacted> is known"), "{content}");
}

#[tokio::test]
async fn a_variable_in_a_list_is_learnt() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    let command = ["docker", "run", "-e", "API_KEY=listed-value-1", "image"];
    log.sent("acp.json-rpc", &json!({ "command": command }));
    echo(&sink, "said listed-value-1");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("listed-value-1"), "{content}");
}

/// Before the store is open: many secrets, and an answer that is one.
#[tokio::test]
async fn all_that_was_named_before_the_store_is_there_is_kept() {
    let logs = Logs::new();
    let sink = Sink::default();
    let log = NativeLog::new(sink.session("agent", "session-1", "one"));
    for number in 0..200 {
        let password = format!("early-value-{number}");
        log.sent("acp.json-rpc", &json!({ "password": password }));
    }
    let question = json!({"questions": [{"id": "code", "isSecret": true}]});
    log.received("acp.json-rpc", &question);
    log.sent(
        "acp.json-rpc",
        &json!({"answers": {"code": "early-answer"}}),
    );
    sink.attach(logs.open(Limits::default()).await);
    echo(&sink, "early-value-0 early-value-99 early-value-199");
    echo(&sink, "early-answer");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("early-"), "{content}");
}

/// The id of a question may come again for one that is not secret.
#[tokio::test]
async fn an_id_that_was_secret_once_is_not_for_ever() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    let ask = |secret: bool| json!({"questions": [{"id": "where", "isSecret": secret}]});
    let answer = |text: &str| json!({"answers": {"where": text}});
    log.received("acp.json-rpc", &ask(true));
    log.sent("acp.json-rpc", &answer("hidden-place"));
    log.received("acp.json-rpc", &ask(false));
    log.sent("acp.json-rpc", &answer("production"));
    echo(&sink, "from hidden-place to production");
    let content = written(&logs, &sink).await;
    assert!(!content.contains("hidden-place"), "{content}");
    assert_eq!(content.matches("production").count(), 2, "{content}");
}
