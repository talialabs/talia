//! The scenarios of `tests/upstream/scenarios.json`, with what upstream's own
//! `agentScope.ts` answered and called. The names of units are talia's there.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_agent_scope::scripted::Unit;
use talia_agent_scope::{Launch, names};

use crate::support::World;

const SCENARIOS: &str = include_str!("../upstream/scenarios.json");
const EXPECTED: &str = include_str!("../expected/scopes.json");

struct Run {
    world: World,
    owned: String,
    units: HashMap<String, String>,
    groups: Vec<String>,
    ids: Vec<String>,
    seen: usize,
}

fn relative(to: &Path) -> String {
    let up = std::env::current_dir().unwrap().components().count() - 1;
    format!(
        "{}{}",
        "../".repeat(up),
        to.strip_prefix("/").unwrap().display()
    )
}

impl Run {
    /// As the recorder writes it, without what talia adds.
    fn plain(&mut self, value: &Value) -> Value {
        let bin = self.world.systemd.bin();
        let cwd = std::env::current_dir().unwrap();
        let mut text = value
            .to_string()
            .replace(&relative(&bin), "<relative>")
            .replace(&bin.display().to_string(), "<bin>")
            .replace(&cwd.display().to_string(), "<cwd>")
            .replace(&self.owned, "app-talia-agents-<owned>.slice")
            .replace(
                "\\n[ \\\"${TALIA_AGENT_SCOPES-}\\\" != 1 ] || unset TALIA_AGENT_SCOPES",
                "",
            );
        while let Some(start) = text.find("\"--description=") {
            let end = text[start..].find("\",").unwrap();
            text.replace_range(start..start + end + 2, "");
        }
        let mut from = 0;
        while let Some(end) = text[from..].find(".scope").map(|at| from + at) {
            let id = text[..end].rsplit('-').next().unwrap().to_owned();
            if id.len() == 8 {
                let known = self.ids.iter().position(|known| *known == id);
                let number = known.unwrap_or_else(|| {
                    self.ids.push(id);
                    self.ids.len() - 1
                });
                text.replace_range(end - 8..end, &format!("<{}>", number + 1));
            }
            from = text[from..].find(".scope").unwrap() + from + 6;
        }
        serde_json::from_str(&text).unwrap()
    }

    /// The calls since the last time, once there are as many as upstream made.
    async fn calls(&mut self, expected: &Value, is_start: bool) -> Value {
        let expected = expected.as_array().unwrap().len();
        let (mut found, mut read) = (Vec::new(), self.seen);
        for attempt in 0..2000 {
            found = self.world.systemd.calls().unwrap()[self.seen..].to_vec();
            read = self.seen + found.len();
            let is_check = |call: &Vec<String>| {
                call.iter()
                    .any(|word| word.starts_with("--unit=talia-check-"))
            };
            if is_start {
                for call in &mut found {
                    call.retain(|word| !word.starts_with("--unit=talia-check-"));
                }
            } else {
                found.retain(|call| !is_check(call));
            }
            // A few more looks, for calls that upstream does not make.
            if found.len() >= expected && attempt > 5 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.seen = read;
        self.plain(&json!(found))
    }

    async fn step(&mut self, kind: &str, input: &Value) -> Value {
        let text = |key: &str| input[key].as_str().map(str::to_owned);
        let World {
            systemd, scopes, ..
        } = &self.world;
        let thread = input.as_str().unwrap_or_default();
        match kind {
            "wrap" => {
                let mut env = systemd.env();
                if input["relativePath"] == true {
                    env.insert("PATH".into(), relative(&systemd.bin()).into());
                }
                let args: Vec<String> = serde_json::from_value(input["args"].clone()).unwrap();
                let launched = scopes.wrap(Launch {
                    command: input["command"].as_str().unwrap(),
                    args: &args,
                    name: input["name"].as_str().unwrap(),
                    thread: input["threadId"].as_str(),
                    env: &env,
                    survives_restart: input["survivesRestart"] == true,
                    shared: input["shared"] == true,
                });
                let launched = launched.await;
                let mut answer = Map::new();
                answer.insert("command".into(), launched.command.into());
                answer.insert("args".into(), launched.args.into());
                if let Some(unit) = launched.unit {
                    answer.insert("unit".into(), unit.clone().into());
                    self.units.insert(text("as").unwrap(), unit);
                }
                answer.into()
            }
            "unit" => {
                let name = if input["slice"].is_string() {
                    names::AGENTS_SLICE
                } else {
                    &self.units[input["of"].as_str().unwrap()]
                };
                let group = if input["inSlice"] == true {
                    format!("/{}/{}/{name}", names::AGENTS_SLICE, self.owned)
                } else {
                    format!("/{name}")
                };
                let mut unit = unit(input);
                unit.group = Some(group.clone());
                systemd.unit(name, &unit).unwrap();
                if !self.groups.contains(&group) {
                    self.groups.push(group);
                }
                Value::Null
            }
            "stop" => {
                let unit = self.units.get(thread).map_or(thread, String::as_str);
                scopes.stop(unit).await;
                Value::Null
            }
            "kill" => {
                let killed = scopes.kill(thread).await;
                let written = self.groups.iter().map(|group| {
                    let file = systemd.cgroups().join(&group[1..]).join("cgroup.kill");
                    let text = std::fs::read_to_string(&file).ok()?;
                    std::fs::write(file, "").unwrap();
                    Some(text)
                });
                json!({ "killed": killed, "written": written.collect::<Vec<_>>() })
            }
            "oomKilled" => {
                let clock = self.world.clock.manual.clone();
                let mut asked = std::pin::pin!(scopes.oom_killed(thread));
                loop {
                    tokio::select! {
                        answer = &mut asked => break answer.into(),
                        () = tokio::time::sleep(Duration::from_millis(2)) => {
                            if clock.sleepers() > 0 {
                                clock.advance(Duration::from_millis(100)).await;
                            }
                        }
                    }
                }
            }
            "clear" => {
                scopes.clear(thread).await;
                Value::Null
            }
            "groups" => {
                let Some(mut found) = scopes.groups().await else {
                    return Value::Null;
                };
                found.scopes.sort_by(|a, b| a.agent.cmp(&b.agent));
                let scopes = found.scopes.into_iter().map(|scope| {
                    let mut group = Map::new();
                    group.insert("path".into(), scope.path.into());
                    group.extend(scope.thread.map(|it| ("threadId".into(), it.into())));
                    group.insert("agent".into(), scope.agent.into());
                    Value::from(group)
                });
                json!({ "slice": found.slice, "scopes": scopes.collect::<Vec<_>>() })
            }
            "memory" => {
                let kb = |key: &str| input[key].as_u64().unwrap();
                systemd.memory(kb("totalKb"), kb("swapKb")).unwrap();
                Value::Null
            }
            "fail" => {
                systemd.fail(thread).unwrap();
                Value::Null
            }
            "works" => {
                systemd.works(thread).unwrap();
                Value::Null
            }
            "settle" => {
                let millis = input.as_u64().unwrap();
                let clock = &self.world.clock;
                // Time that passes before talia waits for it is lost: `systemctl` may still be answering.
                let waits = tokio::time::timeout(Duration::from_secs(20), clock.waits.acquire());
                waits.await.expect("a wait").unwrap().forget();
                clock.manual.advance(Duration::from_millis(millis)).await;
                Value::Null
            }
            other => panic!("no step {other}"),
        }
    }
}

fn unit(input: &Value) -> Unit {
    let text = |key: &str, default: &str| input[key].as_str().unwrap_or(default).to_owned();
    Unit {
        active_state: text("activeState", "active"),
        result: text("result", "success"),
        oom_policy: text("oomPolicy", "stop"),
        group: None,
        populated: input["populated"].as_u64(),
        oom_kills: input["oomKills"].as_u64(),
        kill_file: input["killFile"] != false,
    }
}

#[tokio::test]
async fn answers_and_calls_are_upstreams() {
    let scenarios: Map<String, Value> = serde_json::from_str(SCENARIOS).unwrap();
    let expected: Value = serde_json::from_str(EXPECTED).unwrap();
    for (name, scenario) in &scenarios {
        let world = World::new();
        let owned = names::owned_slice(&world.systemd.state_dir().display().to_string());
        let systemd = &world.systemd;
        if scenario["oomPolicy"] == false {
            systemd.fail("oom-policy").unwrap();
        }
        for what in scenario["fail"].as_array().into_iter().flatten() {
            systemd.fail(what.as_str().unwrap()).unwrap();
        }
        if scenario["leftovers"] == true {
            let state = json!({ "populated": scenario["populated"] });
            systemd.unit(&owned, &unit(&state)).unwrap();
            // Upstream needs no record to stop them, talia does: these are the
            // agents of a server that is gone.
            crate::leftovers::other_server(&world, 76, 5, |_| {});
        }
        if scenario["liveOwner"] == true {
            crate::leftovers::other_server(&world, 77, 5, |_| {});
            systemd.process(77, "S", 5).unwrap();
        }
        let mut run = Run {
            world,
            owned,
            units: HashMap::new(),
            groups: Vec::new(),
            ids: Vec::new(),
            seen: 0,
        };
        let expected = expected[name].as_array().unwrap();
        run.world.scopes.start().await;
        let calls = run.calls(&expected[0]["start"], true).await;
        // The ids of the checks are talia's own.
        run.ids.clear();
        assert_eq!(calls, expected[0]["start"], "{name}: start");
        for (at, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            let (kind, input) = step.as_object().unwrap().iter().next().unwrap();
            let answer = run.step(kind, input).await;
            let answer = run.plain(&answer);
            let expected = &expected[at + 1];
            assert_eq!(answer, expected[kind], "{name}: {step}");
            let calls = run.calls(&expected["calls"], false).await;
            assert_eq!(calls, expected["calls"], "{name}: {step}");
        }
        // Nothing that has the user's systemd load its units again: that turns
        // off what systemd-oomd watches for the user (systemd#43174).
        let calls = run.world.systemd.calls().unwrap();
        let mut verbs = calls.iter().filter(|call| call[0] == "systemctl");
        let known = ["show", "set-property", "stop", "kill", "reset-failed"];
        assert!(verbs.all(|call| known.contains(&&*call[2])), "{calls:?}");
    }
    for (state_dir, slice) in expected["owned slices"].as_object().unwrap() {
        assert_eq!(names::owned_slice(state_dir), slice.as_str().unwrap());
    }
}
