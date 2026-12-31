//! A `claude` for the tests of whole turns. Unlike `talia-claude-fake-cli` it
//! has no script: it answers every control request, and what a turn does
//! depends on the prompt, so that one program serves several turns, processes
//! and restarts. It keeps a transcript where the real one does, because a
//! resume looks for it, and notes each session it is started for in
//! `sessions.jsonl` of its config folder.
//!
//! - A prompt with `tool` runs one command and then answers.
//! - A prompt with `wait` starts a command that ends only when interrupted; the
//!   process then ends the turn and exits, as the real one does. A message that
//!   comes meanwhile ends the command too, and is answered in the same turn.
//! - A prompt with `background` starts a command that goes on after the turn. It
//!   ends at once, and the process goes on by itself with a turn of its own.
//!   `leave it running` starts the same one, and it does not end.
//! - A prompt with `stop listening` starts a process in a group of its own and then answers
//!   nothing any more.
//! - A prompt `delegate TASK` calls `delegate_task` of the server's own MCP
//!   server and answers when it has the result; `ask TASK` has the call wait for
//!   the task, `branch off TASK` gives it a worktree of its own. `hand over TASK`
//!   goes on after the call with a command that ends only when interrupted.
//!   `hand out A; B; C` calls it for each.
//! - A prompt or task `write FILE` adds a line to that file and then answers.
//! - One of `until FILE` answers once there is that file, one of `wonder X` asks the
//!   user X first, `need a permission` asks before it runs a command, `break down`
//!   fails, and `run out` fails because the account has nothing left.
//! - Told to end while there is a file `linger` in its config folder, it writes
//!   `lingers` beside it and ends once `linger` is gone.
//! - What comes before the user's own message, such as history from another
//!   agent, is stored and changes nothing.
//! - Any other prompt `X` is answered with `You said: X`.

use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use talia_claude_cli::fake::default_initialize_response;

struct Cli {
    session: String,
    transcript: PathBuf,
    parent: Value,
    lines: u64,
    /// The command that the turn waits for, until an interrupt or a message.
    waiting: Option<String>,
    /// The tool call that a person has to allow or answer.
    asked: Option<String>,
    /// The server's own MCP server, as `mcp_set_servers` told.
    tools: Value,
    /// A call of one of its tools that waits for what a person says.
    elicited: Option<Elicited>,
}

/// A call of the server's that asked this client to put a question to a person.
struct Elicited {
    /// The rest of the call's stream.
    stream: std::io::BufReader<TcpStream>,
    session: String,
    tool: String,
    call: String,
    /// The id the question has at the server.
    id: Value,
}

/// Sends one request to an MCP server and gives its connection.
fn mcp_post(server: &Value, session: &str, body: &Value) -> TcpStream {
    let url = server["url"].as_str().expect("the server's own tools");
    let (host, path) = { url.strip_prefix("http://") }
        .and_then(|rest| rest.split_once('/'))
        .expect("a local address");
    let body = talia_json::stringify(body);
    let mut request = format!(
        "POST /{path} HTTP/1.0\r\nHost: {host}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in server["headers"].as_object().into_iter().flatten() {
        request += &format!("{name}: {}\r\n", value.as_str().unwrap_or_default());
    }
    if !session.is_empty() {
        request += &format!("Mcp-Session-Id: {session}\r\nMcp-Protocol-Version: 2025-06-18\r\n");
    }
    let mut socket = TcpStream::connect(host).expect("the server listens");
    let _ = write!(socket, "{request}\r\n{body}");
    socket
}

/// The next event of a stream, past the headers; `None` at its end.
fn mcp_event(stream: &mut std::io::BufReader<TcpStream>) -> Option<Value> {
    let mut line = String::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        if let Some(data) = line.strip_prefix("data: ") {
            return talia_json::parse(data.trim_end()).ok();
        }
    }
}

/// One request to an MCP server: the session it named, and the result.
fn mcp_request(server: &Value, session: &str, body: &Value) -> (Option<String>, Value) {
    let mut socket = mcp_post(server, session, body);
    let mut answer = String::new();
    let _ = socket.read_to_string(&mut answer);
    let (head, body) = answer.split_once("\r\n\r\n").expect("an answer");
    let session = head.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        (name.eq_ignore_ascii_case("mcp-session-id")).then(|| value.to_owned())
    });
    let answer = talia_json::parse(body).unwrap_or_else(|_| json!({ "unreadable": answer }));
    (session, answer)
}

fn config_folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let config = std::env::var_os("CLAUDE_CONFIG_DIR");
    config.map_or_else(|| home.join(".claude"), PathBuf::from)
}

/// Keeps the user's own MCP servers as the CLI was given them, without the
/// server's own, whose token is real.
fn record_user_servers(servers: &Value) {
    let mut theirs = servers.clone();
    let Some(others) = theirs.as_object_mut() else {
        return;
    };
    others.remove(talia_agent_names::SERVER);
    if !others.is_empty() {
        let path = config_folder().join("mcp-servers.json");
        let _ = std::fs::create_dir_all(config_folder());
        let _ = std::fs::write(path, talia_json::stringify(&theirs));
    }
}

fn say(line: &Value) {
    let mut out = std::io::stdout().lock();
    // The server may be gone.
    let _ = writeln!(out, "{}", talia_json::stringify(line));
    let _ = out.flush();
}

fn text_of(message: &Value) -> String {
    match &message["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

impl Cli {
    fn uuid(&mut self) -> String {
        self.lines += 1;
        // Not the same in the next process of the session.
        format!(
            "{:08x}-0000-4000-8000-{:012}",
            std::process::id(),
            self.lines
        )
    }

    fn record(&mut self, line: &Value) {
        let mut stored = line.clone();
        stored["parentUuid"] = std::mem::replace(&mut self.parent, line["uuid"].clone());
        stored["sessionId"] = json!(self.session);
        stored["isSidechain"] = json!(false);
        stored["timestamp"] = json!("2026-12-21T00:00:00.000Z");
        let _ = std::fs::create_dir_all(self.transcript.parent().expect("a folder"));
        let file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&self.transcript);
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{}", talia_json::stringify(&stored));
        }
    }

    fn send(&mut self, mut line: Value) {
        line["session_id"] = json!(self.session);
        line["uuid"] = json!(self.uuid());
        if matches!(line["type"].as_str(), Some("assistant" | "user")) {
            line["parent_tool_use_id"] = Value::Null;
            self.record(&line);
        }
        say(&line);
    }

    fn assistant(&mut self, block: Value) {
        let id = format!("msg_{}_{}", std::process::id(), self.lines);
        self.send(json!({"type": "assistant", "message": {
            "id": id, "type": "message", "role": "assistant", "model": "claude-sonnet-4-6",
            "content": [block], "stop_reason": null,
            "usage": {"input_tokens": 10, "output_tokens": 5},
        }}));
    }

    fn command(&mut self, command: &str) -> String {
        self.bash(json!({"command": command, "description": "A command"}))
    }

    fn bash(&mut self, input: Value) -> String {
        let id = format!("toolu_{}_{}", std::process::id(), self.lines);
        self.assistant(json!({"type": "tool_use", "id": id, "name": "Bash", "input": input}));
        id
    }

    fn init(&mut self) {
        self.send(json!({"type": "system", "subtype": "init",
            "cwd": std::env::current_dir().unwrap_or_default(),
            "model": "claude-sonnet-4-6", "tools": ["Bash"], "mcp_servers": [],
            "permissionMode": "bypassPermissions", "slash_commands": [],
            "claude_code_version": "2.1.353"}));
    }

    /// A command that outlives its turn.
    fn leave_running(&mut self) {
        let id = self.bash(json!({"command": "make", "description": "Build",
            "run_in_background": true}));
        self.send(
            json!({"type": "system", "subtype": "task_started", "task_id": "bk1",
            "tool_use_id": id, "description": "Build", "task_type": "local_bash"}),
        );
        self.send(
            json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [
            {"task_id": "bk1", "task_type": "local_bash", "description": "Build"}]}),
        );
        self.send(
            json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": false,
                "content": "Command running in background with ID: bk1"},
        ]}, "tool_use_result": {"stdout": "", "stderr": "", "interrupted": false,
            "backgroundTaskId": "bk1"}}),
        );
        self.answer("It builds.");
    }

    /// One that ends, and the turn that its end starts.
    fn background(&mut self) {
        self.leave_running();
        self.send(json!({"type": "system", "subtype": "background_tasks_changed", "tasks": []}));
        self.send(
            json!({"type": "system", "subtype": "task_notification", "task_id": "bk1",
            "status": "completed", "output_file": "", "summary": "Build completed"}),
        );
        self.init();
        self.answer_to("It is built.", json!({"kind": "task-notification"}));
    }

    fn answer(&mut self, text: &str) {
        self.answer_to(text, Value::Null);
    }

    /// `origin` is what started the turn when it was not a message.
    fn answer_to(&mut self, text: &str, origin: Value) {
        self.assistant(json!({"type": "text", "text": text}));
        self.send(
            json!({"origin": origin, "type": "result", "subtype": "success", "is_error": false,
            "duration_ms": 10, "duration_api_ms": 8, "num_turns": 1, "result": text,
            "stop_reason": "end_turn", "total_cost_usd": 0.01,
            "usage": {"input_tokens": 10, "output_tokens": 5},
            "modelUsage": {}, "permission_denials": []}),
        );
    }

    /// What the CLI says when the account is out of its five hours.
    fn hit_limit(&mut self, seconds: u64) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let resets = now.expect("a time after 1970").as_secs() + seconds;
        let said = "You've hit your limit · resets 5am (UTC)";
        self.send(json!({"type": "rate_limit_event", "rate_limit_info": {
            "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets,
            "overageStatus": "rejected", "overageDisabledReason": "org_level_disabled",
        }}));
        let id = format!("msg_{}_{}", std::process::id(), self.lines);
        self.send(
            json!({"type": "assistant", "error": "rate_limit", "message": {
                "id": id, "type": "message", "role": "assistant", "model": "claude-sonnet-4-6",
                "content": [{"type": "text", "text": said}], "stop_reason": null,
                "usage": {"input_tokens": 10, "output_tokens": 5},
            }}),
        );
        self.send(
            json!({"type": "result", "subtype": "success", "is_error": true,
            "duration_ms": 10, "duration_api_ms": 8, "num_turns": 1, "result": said,
            "stop_reason": "end_turn", "total_cost_usd": 0.01, "api_error_status": 429,
            "terminal_reason": "completed", "usage": {"input_tokens": 10, "output_tokens": 5},
            "modelUsage": {}, "permission_denials": []}),
        );
    }

    fn printed(&mut self, command: &str, text: &str) {
        self.send(
            json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": command, "content": text, "is_error": false},
        ]}, "tool_use_result": {"stdout": text, "stderr": "", "interrupted": false,
            "isImage": false}}),
        );
    }

    /// Calls a tool of the server and answers with what it returned. The tests
    /// have the stored names; the call has the one that an agent is shown.
    fn call_server(&mut self, tool: &str, arguments: Value) {
        let text = self.use_server(tool, arguments);
        self.answer(&format!("{tool} returned: {text}"));
    }

    fn use_server(&mut self, tool: &str, arguments: Value) -> String {
        let shown = talia_agent_names::shown(tool);
        let id = format!("toolu_{}_{}", std::process::id(), self.lines);
        self.assistant(json!({"type": "tool_use", "id": id,
            "name": format!("mcp__talia__{shown}"), "input": arguments}));
        let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "claude-code", "version": "2.1.353"}}});
        let (session, _) = mcp_request(&self.tools, "", &hello);
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": shown, "arguments": arguments}});
        let (_, answer) = mcp_request(&self.tools, &session.unwrap_or_default(), &call);
        let result = &answer["result"];
        let failed = result["isError"] == true || result.is_null();
        let content = match &result["content"] {
            Value::Null => json!(talia_json::stringify(&answer)),
            content => content.clone(),
        };
        self.send(
            json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": id, "content": content, "is_error": failed},
        ]}, "tool_use_result": content}),
        );
        match &content {
            Value::Array(blocks) => blocks[0]["text"].as_str().unwrap_or_default().to_owned(),
            text => text.as_str().unwrap_or_default().to_owned(),
        }
    }

    /// Calls a tool of the server as a client that can put a question to a
    /// person. A question it asks goes on to the server as the CLI's own.
    fn call_asking(&mut self, tool: &str, arguments: Value) {
        let shown = talia_agent_names::shown(tool);
        let call = format!("toolu_{}_{}", std::process::id(), self.lines);
        self.assistant(json!({"type": "tool_use", "id": call,
            "name": format!("mcp__talia__{shown}"), "input": arguments}));
        let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {"elicitation": {}},
            "clientInfo": {"name": "claude-code", "version": "2.1.353"}}});
        let (session, _) = mcp_request(&self.tools, "", &hello);
        let session = session.unwrap_or_default();
        let asked = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": shown, "arguments": arguments}});
        let socket = mcp_post(&self.tools, &session, &asked);
        let mut stream = std::io::BufReader::new(socket);
        let question = mcp_event(&mut stream).expect("a question or an answer");
        if question["method"] != "elicitation/create" {
            return self.called(tool, &call, &question);
        }
        say(
            &json!({"type": "control_request", "request_id": format!("elicit-{call}"),
            "request": {"subtype": "elicitation", "mcp_server_name": talia_agent_names::SERVER, "mode": "form",
                "message": question["params"]["message"],
                "requested_schema": question["params"]["requestedSchema"]}}),
        );
        self.elicited = Some(Elicited {
            stream,
            session,
            tool: tool.to_owned(),
            call,
            id: question["id"].clone(),
        });
    }

    /// Passes the person's answer to the server and takes the call's result.
    fn elicited(&mut self, mut waits: Elicited, message: &Value) {
        let action = &message["response"]["response"]["action"];
        let reply = json!({"jsonrpc": "2.0", "id": waits.id, "result": {"action": action}});
        let mut socket = mcp_post(&self.tools, &waits.session, &reply);
        let _ = socket.read_to_string(&mut String::new());
        let answer = mcp_event(&mut waits.stream).expect("the call's result");
        self.called(&waits.tool, &waits.call, &answer);
    }

    fn called(&mut self, tool: &str, call: &str, answer: &Value) {
        let result = &answer["result"];
        let failed = result["isError"] == true || result.is_null();
        let content = result["content"].clone();
        self.send(
            json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": call, "content": content, "is_error": failed},
        ]}, "tool_use_result": content}),
        );
        let text = content[0]["text"].as_str().unwrap_or_default();
        self.answer(&format!("{tool} returned: {text}"));
    }

    /// Has a person decide about a tool call.
    fn ask(&mut self, name: &str, input: Value) {
        let id = format!("toolu_{}_{}", std::process::id(), self.lines);
        self.assistant(json!({"type": "tool_use", "id": id, "name": name, "input": input}));
        say(
            &json!({"type": "control_request", "request_id": format!("ask-{id}"), "request": {
            "subtype": "can_use_tool", "tool_name": name, "input": input, "tool_use_id": id}}),
        );
        self.asked = Some(id);
    }

    fn decided(&mut self, message: &Value) {
        if let Some(waits) = self.elicited.take() {
            return self.elicited(waits, message);
        }
        let Some(call) = self.asked.take() else {
            return;
        };
        let decision = &message["response"]["response"];
        let answers = &decision["updatedInput"]["answers"];
        let text = match decision["behavior"] == "allow" {
            true if answers.is_object() => format!("They said: {}", talia_json::stringify(answers)),
            true => "I was allowed to.".to_owned(),
            false => "I was not allowed to.".to_owned(),
        };
        self.printed(&call, &text);
        self.answer(&text);
    }

    /// A turn that ends in an error.
    fn fail(&mut self, text: &str, limited: bool) {
        if limited {
            self.send(json!({"type": "rate_limit_event", "rate_limit_info": {
                "status": "rejected", "rateLimitType": "five_hour",
                "utilization": 1, "resetsAt": 4_102_444_800_u64,
            }}));
        }
        self.send(
            json!({"type": "result", "subtype": "error_during_execution", "is_error": true,
            "duration_ms": 10, "duration_api_ms": 8, "num_turns": 1, "stop_reason": null,
            "total_cost_usd": 0.01, "usage": {"input_tokens": 10, "output_tokens": 5},
            "modelUsage": {}, "permission_denials": [], "errors": [text]}),
        );
    }

    /// A message into the turn that waits for `command`.
    fn steer(&mut self, command: &str, message: &Value) {
        let read = |state| json!({"type": "command_lifecycle", "command_uuid": message["uuid"], "state": state});
        self.send(read("queued"));
        self.printed(command, "");
        self.send(read("started"));
        self.record(message);
        self.answer(&format!("You said: {}", text_of(message)));
    }

    fn prompt(&mut self, message: Value) {
        if let Some(command) = self.waiting.take() {
            return self.steer(&command, &message);
        }
        let prompt = text_of(&message);
        let mut stored = message;
        if !stored["uuid"].is_string() {
            stored["uuid"] = json!(self.uuid());
        }
        self.record(&stored);
        let prompt = prompt.rsplit("User message:\n").next().unwrap_or_default();
        // A task comes with a line about its sender before it. A wake only quotes one.
        let task = { prompt.strip_prefix("[talia: ") }
            .and_then(|rest| rest.split_once("]\n\n"))
            .map_or(prompt, |(_, task)| task);
        self.init();
        if task.starts_with("Note: ") {
            // What a restart cut off is named in it, and is no order.
            self.answer(&format!("You said: {prompt}"));
        } else if let Some((tool, arguments)) =
            { prompt.strip_prefix("call asking ") }.and_then(|rest| rest.split_once(' '))
        {
            let arguments = talia_json::parse(arguments).expect("the arguments of a call");
            self.call_asking(tool, arguments);
        } else if let Some((tool, arguments)) =
            { prompt.strip_prefix("call ") }.and_then(|rest| rest.split_once(' '))
        {
            let arguments = talia_json::parse(arguments).expect("the arguments of a call");
            self.call_server(tool, arguments);
        } else if let Some(tasks) = prompt.strip_prefix("hand out ") {
            for task in tasks.split("; ") {
                self.use_server("delegate_task", json!({"task": task}));
            }
            self.answer("All are handed out.");
        } else if let Some(file) = task.strip_prefix("until ") {
            while !PathBuf::from(file).exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            self.answer(&format!("There is {file}."));
        } else if let Some(question) = task.strip_prefix("wonder ") {
            let options = json!([{"label": "Red", "description": "Like a rose"},
                {"label": "Blue", "description": "Like the sky"}]);
            let questions = json!([{"question": question, "header": "Choice",
                "multiSelect": false, "options": options}]);
            self.ask("AskUserQuestion", json!({"questions": questions}));
        } else if task == "need a permission" {
            self.ask("Bash", json!({"command": "make", "description": "Build"}));
        } else if task == "break down" {
            self.fail("It broke down.", false);
        } else if task == "run out" {
            self.fail("You've hit your session limit · resets 3pm", true);
        } else if let Some(task) = task.strip_prefix("delegate ") {
            self.call_server("delegate_task", json!({"task": task}));
        } else if let Some(task) = prompt.strip_prefix("branch off ") {
            let input = json!({"task": task, "isolation": "worktree"});
            self.call_server("delegate_task", input);
        } else if let Some(task) = prompt.strip_prefix("hand over ") {
            self.use_server("delegate_task", json!({"task": task}));
            self.waiting = Some(self.command("sleep 600"));
        } else if let Some(task) = prompt.strip_prefix("ask ") {
            self.call_server("delegate_task", json!({"task": task, "mode": "wait"}));
        } else if let Some(rest) = prompt.strip_prefix("hit the limit for ") {
            let seconds = rest.split(' ').next().and_then(|word| word.parse().ok());
            self.hit_limit(seconds.expect("how many seconds until the reset"));
        } else if prompt.contains("nearly spent") {
            self.send(json!({"type": "rate_limit_event", "rate_limit_info": {
                "status": "allowed_warning", "rateLimitType": "five_hour",
                "utilization": 0.93, "resetsAt": 4_102_444_800_u64,
            }}));
            self.answer("A little is left.");
        } else if prompt.contains("stop listening") {
            use std::os::unix::process::CommandExt;
            let mut left = std::process::Command::new("sleep");
            let left = left.arg("600").process_group(0).spawn();
            self.assistant(json!({"type": "text", "text": "Not listening."}));
            drop(left);
            loop {
                std::thread::park();
            }
        } else if prompt.contains("all the memory") {
            // Until the test has said why it ends.
            self.assistant(json!({"type": "text", "text": "Eating."}));
            while !std::path::Path::new("killed").exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            std::process::exit(137);
        } else if task == "leave it running" {
            self.leave_running();
        } else if prompt.contains("background") {
            self.background();
        } else if prompt.contains("wait") {
            self.waiting = Some(self.command("sleep 600"));
        } else if let Some(name) = task.strip_prefix("print env ") {
            // A tool that shows what the agent's process was given.
            let id = self.command("printenv");
            self.printed(&id, &std::env::var(name).unwrap_or_default());
            self.answer("Printed.");
        } else if prompt.contains("tool") {
            let id = self.command("echo hi");
            self.printed(&id, "hi");
            self.answer("It said hi.");
        } else {
            if let Some(name) = task.strip_prefix("write ") {
                let file = std::fs::File::options()
                    .create(true)
                    .append(true)
                    .open(name.trim());
                let _ = file.and_then(|mut file| writeln!(file, "a line"));
            }
            self.answer(&format!("You said: {prompt}"));
        }
    }

    /// True when the process ends.
    fn control(&mut self, message: &Value) -> bool {
        let request = &message["request"];
        if let Some(own) = request["servers"].get(talia_agent_names::SERVER) {
            self.tools = own.clone();
        }
        if request["subtype"] == "mcp_set_servers" {
            record_user_servers(&request["servers"]);
        }
        let response = match request["subtype"].as_str() {
            Some("initialize") => default_initialize_response(),
            Some("mcp_set_servers") => json!({"added": [], "removed": [], "errors": {}}),
            Some("mcp_status") => json!({"mcpServers": []}),
            Some("interrupt") => json!({"still_queued": []}),
            // An account says what it has left when its folder holds it.
            Some("get_usage") => {
                let usage = std::fs::read_to_string(config_folder().join("usage.json"));
                let usage = usage.ok().and_then(|text| talia_json::parse(&text).ok());
                usage.unwrap_or_else(|| json!({}))
            }
            _ => json!({}),
        };
        say(&json!({"type": "control_response", "response": {
            "subtype": "success", "request_id": message["request_id"], "response": response}}));
        if request["subtype"] != "interrupt" || self.waiting.take().is_none() {
            return false;
        }
        self.send(
            json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": "[Request interrupted by user for tool use]"},
            ]}}),
        );
        self.send(
            json!({"type": "result", "subtype": "error_during_execution",
            "is_error": true, "duration_ms": 10, "duration_api_ms": 8, "num_turns": 1,
            "terminal_reason": "aborted_tools", "stop_reason": null, "total_cost_usd": 0.01,
            "usage": {"input_tokens": 10, "output_tokens": 5},
            "modelUsage": {}, "permission_denials": [], "errors": []}),
        );
        true
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version" || arg == "-v") {
        println!("2.1.353 (Claude Code)");
        return;
    }
    // A run of its own with a set form of answer, which is how a title is asked
    // for, and the name of a branch. What it was asked is not looked at.
    if args.iter().any(|arg| arg == "-p") && args.iter().any(|arg| arg == "--json-schema") {
        let _ = std::io::stdin().lock().read_to_end(&mut Vec::new());
        // A branch is named as the scripted `claude` of the recordings does.
        let names = args.iter().any(|arg| arg.contains(r#""branch""#));
        let answer = match names {
            true => json!({"branch": "Parity branch"}),
            false => json!({"title": "A title by the fake", "needsRefinement": false}),
        };
        say(&json!({"type": "result", "structured_output": answer}));
        return;
    }
    let given = |name: &str| {
        args.iter().enumerate().find_map(|(at, arg)| {
            let rest = arg.strip_prefix(name)?;
            match rest.strip_prefix('=') {
                Some(value) => Some(value.to_owned()),
                None if rest.is_empty() => args.get(at + 1).cloned(),
                None => None,
            }
        })
    };
    let session = given("--session-id").or_else(|| given("--resume"));
    let config = config_folder();
    if session.is_some() {
        let _ = std::fs::create_dir_all(&config);
        let options = std::fs::File::options()
            .create(true)
            .append(true)
            .open(config.join("sessions.jsonl"));
        if let Ok(mut file) = options {
            let line = json!({
                "args": args,
                "account": std::env::var("ACCOUNT").ok(),
                "ghToken": std::env::var("GH_TOKEN").ok(),
            });
            let _ = writeln!(file, "{}", talia_json::stringify(&line));
        }
    }
    // A probe asks what the CLI can do and starts no session of its own.
    let session = session.unwrap_or_else(|| "00000000-0000-4000-8000-000000000000".to_owned());
    let cwd = std::env::current_dir().expect("a folder");
    let folder: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let transcript = { config.join("projects").join(folder) }.join(format!("{session}.jsonl"));
    // A resumed conversation goes on after its last line, or after the one named.
    let stored = std::fs::read_to_string(&transcript).unwrap_or_default();
    let mut stored = stored
        .lines()
        .filter_map(|line| talia_json::parse(line).ok());
    let last = stored.rfind(|line| line["message"].is_object());
    let parent = match given("--resume-session-at") {
        Some(at) => json!(at),
        None => last.map_or(Value::Null, |line| line["uuid"].clone()),
    };
    let mut cli = Cli {
        transcript,
        session,
        parent,
        lines: 0,
        waiting: None,
        asked: None,
        tools: Value::Null,
        elicited: None,
    };
    // Interrupted while a tool waited, it ends with an error: as the CLI, once
    // its input ends, so that it still answers what is asked until then.
    let mut failed = false;
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = talia_json::parse(&line) else {
            continue;
        };
        match message["type"].as_str() {
            Some("control_request") => failed |= cli.control(&message),
            Some("control_response") => cli.decided(&message),
            Some("user") => cli.prompt(message),
            _ => {}
        }
    }
    let linger = config.join("linger");
    if linger.exists() {
        let _ = std::fs::write(config.join("lingers"), "");
        while linger.exists() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    if failed {
        std::process::exit(1);
    }
}
