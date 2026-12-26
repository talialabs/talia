//! SECURITY: `codex exec` without tools, for a prompt that has what strangers
//! wrote (a report about talia). talia's own, not upstream's.
//!
//! No switch of Codex takes all tools away, and which ones a model is offered
//! differs by version and by model. So two things are done: every tool that can
//! be turned off is ([`FLAGS`], [`without_tools`]), and then **the same command
//! is run against a model that is this program**, on this machine, which reads
//! what Codex would offer ([`look`]). Anything but the one tool that is known to
//! do nothing in `codex exec` refuses the question, and so does everything that
//! cannot be read. Measured with 0.180.0; an older or newer one that is
//! different is refused and not trusted.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::clock::timeout;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::Job;

/// Codex may start slowly for the first time.
const LIMIT: Duration = Duration::from_secs(30);
const MOST: usize = 16 * 1024 * 1024;
const MOST_HEAD: usize = 64 * 1024;
/// Asks the person something. There is none in `codex exec`, which says so to
/// the model.
const HARMLESS: &str = "request_user_input";
const REFUSED: &str = "This Codex cannot be kept from its tools, so it writes no reports. Update Codex, or choose another provider.";

/// Every feature that brings a tool. One that a version does not know is
/// ignored by it.
pub(super) const FLAGS: [&str; 16] = [
    "features.shell_tool=false",
    "features.unified_exec=false",
    "features.multi_agent=false",
    "features.image_generation=false",
    "features.view_image=false",
    "features.goals=false",
    "features.sleep_tool=false",
    "features.tool_suggest=false",
    "features.memories=false",
    "features.browser_use=false",
    "features.computer_use=false",
    "features.in_app_browser=false",
    "features.plugins=false",
    "features.apps=false",
    "web_search=\"disabled\"",
    // The person's own instructions for work are not for a public text.
    "project_doc_max_bytes=0",
];

/// The models as this Codex knows them, none with a tool of its own.
fn without_tools(models: &str) -> Option<Value> {
    let mut models: Value = serde_json::from_str(models).ok()?;
    for model in models.get_mut("models")?.as_array_mut()? {
        let model = model.as_object_mut()?;
        for (key, value) in [
            ("shell_type", json!("disabled")),
            ("tool_mode", json!("direct")),
            ("multi_agent_version", json!("disabled")),
            ("apply_patch_tool_type", Value::Null),
            ("experimental_supported_tools", json!([])),
            ("supports_search_tool", json!(false)),
        ] {
            model.insert(key.to_owned(), value);
        }
    }
    Some(models)
}

impl Job<'_> {
    /// Writes the models to `file`, from which the question reads them.
    pub(super) async fn models_without_tools(&self, file: &Path) -> Result<(), String> {
        let refused = |reason: &str| {
            tracing::warn!(
                reason,
                "Codex does not tell its models; no report is written"
            );
            REFUSED.to_owned()
        };
        let args = ["debug", "models"].map(str::to_owned).to_vec();
        let ran = timeout(&*self.host.env.clock, LIMIT, self.run(args, "")).await;
        let ran = ran.ok_or_else(|| refused("timeout"))?;
        let ran = ran.map_err(|_| refused("spawn"))?;
        let models = (ran.code == Some(0)).then(|| without_tools(&ran.stdout));
        let models = models.flatten().ok_or_else(|| refused("decode"))?;
        let written = tokio::fs::write(file, talia_json::stringify(&models)).await;
        written.map_err(|_| "Failed to write temp file".to_owned())
    }

    /// Runs `args`, the whole command of the question but its last word, with
    /// this program in the model's place, and refuses when Codex offers a tool.
    /// The words of the question are not used here.
    pub(super) async fn look(&self, args: &[String]) -> Result<(), String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await;
        let address = listener.as_ref().map(TcpListener::local_addr);
        let (Ok(listener), Ok(Ok(address))) = (&listener, address) else {
            return Err("Could not check which tools Codex has.".to_owned());
        };
        let mut args = args.to_vec();
        // Later ones win. It has no sign-in, so none is sent here.
        for config in [
            format!(
                "model_providers.talia_look={{name=\"talia\",base_url=\"http://{address}/v1\",\
                 wire_api=\"responses\",request_max_retries=0,stream_max_retries=0}}"
            ),
            "model_provider=\"talia_look\"".to_owned(),
        ] {
            args.extend(["--config".to_owned(), config]);
        }
        args.push("-".to_owned());
        let asked = async {
            tokio::select! {
                // Its command is ended when this is dropped.
                asked = first_request(listener) => asked,
                // Ended without having asked.
                _ = self.run(args, "Say hello.") => None,
            }
        };
        let asked = timeout(&*self.host.env.clock, LIMIT, asked).await.flatten();
        let offered = asked.map(|asked| offered(&asked)).unwrap_or_default();
        if offered.len() == 1 && offered.contains(HARMLESS) {
            return Ok(());
        }
        tracing::warn!(?offered, "Codex has tools; no report is written");
        Err(REFUSED.to_owned())
    }
}

/// The names of all tools anywhere in what a model is asked. Newer models get
/// theirs in the input, in groups.
fn offered(asked: &Value) -> BTreeSet<String> {
    fn read(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Array(all) => all.iter().for_each(|one| read(one, found)),
            Value::Object(fields) => {
                for (key, value) in fields {
                    match value.as_array().filter(|_| key == "tools") {
                        Some(tools) => tools.iter().for_each(|tool| one(tool, found)),
                        None => read(value, found),
                    }
                }
            }
            _ => {}
        }
    }
    fn one(tool: &Value, found: &mut BTreeSet<String>) {
        if tool["tools"].is_array() {
            return read(tool, found);
        }
        let name = tool["name"].as_str().or_else(|| tool["type"].as_str());
        found.insert(name.unwrap_or("unknown").to_owned());
    }
    let mut found = BTreeSet::new();
    read(asked, &mut found);
    found
}

/// What the model is asked first. Everything is answered with a refusal.
async fn first_request(listener: &TcpListener) -> Option<Value> {
    let (found, mut asked) = mpsc::unbounded_channel();
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            asked = asked.recv() => return asked,
            accepted = listener.accept() => {
                let (stream, _) = accepted.ok()?;
                let found = found.clone();
                open.spawn(async move {
                    if let Some(Some(asked)) = read(stream).await {
                        let _ = found.send(asked);
                    }
                });
            }
        }
    }
}

/// The JSON of one request, `Some(None)` for one that is no question.
async fn read(stream: TcpStream) -> Option<Option<Value>> {
    let mut stream = BufReader::new(stream);
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.ok()?);
        if head.len() > MOST_HEAD {
            return None;
        }
    }
    let head = String::from_utf8(head).ok()?.to_ascii_lowercase();
    let is_question = head.starts_with("post ");
    let length = head.lines().find_map(|line| {
        let length = line.strip_prefix("content-length:")?;
        length.trim().parse::<usize>().ok()
    });
    let length = length.unwrap_or_default();
    if length > MOST {
        return None;
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.ok()?;
    let _ = stream
        .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
        .await;
    let _ = stream.shutdown().await;
    // One that cannot be read is an answer, too: nothing is known of it.
    Some(is_question.then(|| serde_json::from_slice(&body).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_found_wherever_a_version_puts_them() {
        let old = json!({"input": [{"role": "user"}], "tools": [
            {"type": "function", "name": "exec_command"},
            {"type": "web_search"},
            {"type": "namespace", "name": "goals", "tools": [{"type": "function", "name": "get_goal"}]},
        ]});
        let found: Vec<String> = offered(&old).into_iter().collect();
        assert_eq!(found, ["exec_command", "get_goal", "web_search"]);
        let new = json!({"input": [{"type": "additional_tools", "tools": [
            {"type": "namespace", "name": "message_user",
                "tools": [{"type": "function", "name": "request_user_input"}]},
        ]}]});
        let found: Vec<String> = offered(&new).into_iter().collect();
        assert_eq!(found, [HARMLESS]);
        assert!(offered(&json!({"input": "tools"})).is_empty());
        assert!(offered(&json!({"tools": [{}]})).contains("unknown"));
    }

    #[test]
    fn a_model_keeps_what_is_no_tool() {
        let said = r#"{"models":[{"slug":"m","shell_type":"unified_exec","priority":2}]}"#;
        let models = without_tools(said).unwrap();
        assert_eq!(models["models"][0]["slug"], "m");
        assert_eq!(models["models"][0]["priority"], 2);
        assert_eq!(models["models"][0]["shell_type"], "disabled");
        assert_eq!(models["models"][0]["tool_mode"], "direct");
        assert!(without_tools("[]").is_none());
        assert!(without_tools("no").is_none());
    }
}
