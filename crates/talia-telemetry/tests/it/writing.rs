//! A text generator asked for a text, against what upstream's answered and sent
//! to the same model API (`tests/oracle/writing.mjs`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, Want, assemble};
use talia_kernel::{ModelApis, TextQuestion};
use talia_prims::ManualClock;
use talia_telemetry::{ClaudePlaces, Machine, TelemetryFeature};

use super::web::Web;
use super::{Around, NOW};

/// The schemas the server asks with (`talia-launch`, `talia-git-actions`).
fn schema(name: &str) -> &'static str {
    match name {
        "title" => {
            r#"{"type":"object","properties":{"title":{"type":"string"},"needsRefinement":{"type":"boolean"}},"required":["title","needsRefinement"],"additionalProperties":false}"#
        }
        "branch" => {
            r#"{"type":"object","properties":{"branch":{"type":"string"}},"required":["branch"],"additionalProperties":false}"#
        }
        "commit" => {
            r#"{"type":"object","properties":{"subject":{"type":"string"},"body":{"type":"string"}},"required":["subject","body"],"additionalProperties":false}"#
        }
        "commitAndBranch" => {
            r#"{"type":"object","properties":{"subject":{"type":"string"},"body":{"type":"string"},"branch":{"type":"string"}},"required":["subject","body","branch"],"additionalProperties":false}"#
        }
        "pullRequest" => {
            r#"{"type":"object","properties":{"title":{"type":"string"},"body":{"type":"string"}},"required":["title","body"],"additionalProperties":false}"#
        }
        _ => {
            r#"{"type":"object","properties":{"transcription":{"type":"string"}},"required":["transcription"],"additionalProperties":false}"#
        }
    }
}

/// Takes the port the way the parts of the server that write texts do.
#[derive(Default)]
struct Asker(Mutex<Option<Want<dyn ModelApis>>>);

impl Feature for Asker {
    fn name(&self) -> &'static str {
        "asker"
    }

    fn register(&self, app: &mut Registry) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(app.wants());
    }
}

struct Writer {
    _home: tempfile::TempDir,
    _app: App,
    clock: ManualClock,
    apis: Arc<dyn ModelApis>,
}

impl Writer {
    fn new(generators: Value) -> Result<Self> {
        let home = tempfile::tempdir()?;
        let clock = ManualClock::at(NOW);
        let settings = serde_json::from_value(json!({ "textGenerators": generators }))?;
        let around = Around {
            running: serde_json::Value::Null,
            worktrees: home.path().to_path_buf(),
            told: Default::default(),
            clock: clock.clone(),
            settings: Arc::new(settings),
            shells: Arc::default(),
            agents: Default::default(),
        };
        let claude = ClaudePlaces {
            home: home.path().join("home"),
            env: BTreeMap::new(),
            managed: home.path().join("managed"),
        };
        let feature = TelemetryFeature::new(Machine::current(), claude);
        let asker = Asker::default();
        let app = assemble(&[&around, &feature, &asker]).map_err(|error| anyhow!("{error}"))?;
        let wanted = asker
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let apis = wanted.context("not registered")?;
        let apis = Arc::clone(apis.get().context("nobody provides the port")?);
        Ok(Self {
            _home: home,
            _app: app,
            clock,
            apis,
        })
    }
}

fn question(id: &str, prompt: &str, schema: &'static str) -> Result<TextQuestion> {
    Ok(TextQuestion {
        project: None,
        instance: Value::Null,
        selection: serde_json::from_value(json!({"instanceId": id, "model": "small-1"}))?,
        cwd: "/nowhere".to_owned(),
        prompt: prompt.to_owned(),
        attachments: Vec::new(),
        schema,
        for_title: false,
    })
}

#[tokio::test]
async fn a_generator_writes_as_upstream_does() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/writing.json"))?;
    let replies = recorded["replies"].clone();
    let web = Web::start(Arc::new(move |path: &str| {
        let reply = &replies[path];
        let status = reply[0].as_u64().and_then(|code| u16::try_from(code).ok());
        Some((status.unwrap_or(418), reply[1].to_string()))
    }))
    .await?;
    let port = web.port.to_string();
    let generators = recorded["textGenerators"].to_string();
    let writer = Writer::new(serde_json::from_str(&generators.replace("{port}", &port))?)?;
    let prompt = recorded["prompt"].as_str().context("no prompt")?;

    for case in recorded["cases"].as_array().context("no cases")? {
        let id = case["id"].as_str().context("no id")?;
        let kind = case["schema"].as_str().context("no schema")?;
        let answer = writer
            .apis
            .ask(&question(id, prompt, schema(kind))?)
            .await
            .map(|answer| answer.map_err(|detail| detail.replace(&port, "{port}")));
        let expected = &case["answer"];
        match (
            answer,
            expected.get("success"),
            expected["failure"].as_str(),
        ) {
            (None, None, None) => {}
            (Some(Err(detail)), None, Some(failure)) => assert_eq!(detail, failure, "{id}"),
            (Some(Ok(answer)), Some(success), None) => {
                for (name, value) in success.as_object().context("no members")? {
                    // What upstream fills in, the asker here takes as said.
                    let filled = *value == json!(false) && answer.get(name).is_none();
                    assert!(filled || answer[name] == *value, "{id}: {answer}");
                }
            }
            (answer, ..) => panic!("{id}: {answer:?} is not {expected}"),
        }
        let received = json!(web.received()).to_string().replace(&port, "{port}");
        let received: Value = serde_json::from_str(&received)?;
        assert_eq!(received, case["received"], "{id}");
    }
    Ok(())
}

#[tokio::test]
async fn a_model_that_says_nothing_is_given_up_on() -> Result<()> {
    let web = Web::start(Arc::new(|_: &str| None)).await?;
    let writer = Writer::new(json!({"slow": {
        "kind": "openaiCompatible", "label": "Slow",
        "baseUrl": format!("http://127.0.0.1:{}/v1", web.port),
        "apiKey": "", "enabled": true,
    }}))?;
    let asked = question("slow", "Hello", schema("branch"))?;
    let apis = Arc::clone(&writer.apis);
    let answer = tokio::spawn(async move { apis.ask(&asked).await });
    while web.received().is_empty() {
        tokio::task::yield_now().await;
    }
    writer.clock.advance(Duration::from_secs(120)).await;
    assert_eq!(
        answer.await?,
        Some(Err("Slow took too long to respond.".to_owned()))
    );
    Ok(())
}
