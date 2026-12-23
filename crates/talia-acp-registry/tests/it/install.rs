//! Installing an agent of the registry with scripted `npm` and `uv`, and what an
//! instance of it then has and starts.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp_registry::agents::Agents;
use talia_acp_registry::binaries::Binaries;
use talia_acp_registry::catalog::Catalog;
use talia_acp_registry::fetch::{Body, Fetch, FetchError};
use talia_acp_registry::packages::Packages;
use talia_acp_registry::settings::Instance;
use talia_acp_registry::snapshot::Inspection;
use talia_claude_cli::Env;
use talia_prims::ManualClock;

/// A registry that lists an npm and a PyPI agent.
struct Listed;

struct Whole(Option<Vec<u8>>);

#[async_trait]
impl Body for Whole {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, FetchError> {
        Ok(self.0.take())
    }
}

#[async_trait]
impl Fetch for Listed {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        let agents = json!([
            {
                "id": "walk-agent", "name": "Walk Agent", "version": "1.2.3", "description": "",
                "website": "https://walk.example",
                "distribution": {"npx": {
                    "package": "@scope/walk@1.2.3", "args": ["--acp"], "env": {"WALK": "yes"}
                }}
            },
            {
                "id": "py-agent", "name": "Py Agent", "version": "2.0.0", "description": "",
                "distribution": {"uvx": {"package": "py-agent==2.0.0"}}
            }
        ]);
        let index = json!({"version": "1.0.0", "agents": agents}).to_string();
        Ok(Box::new(Whole(Some(index.into_bytes()))))
    }
}

/// Installs what `install` names below `--prefix`, and logs each call.
const NPM: &str = r#"#!/bin/sh
echo "$*" >> "$LOG"
[ -n "$FAILING" ] && { echo "resolving" >&2; echo "boom" >&2; exit 7; }
for last; do :; done
case "$1" in
  root) echo "$last/lib/node_modules" ;;
  prefix) echo "$last" ;;
  install)
    package="$5/lib/node_modules/@scope/walk"
    mkdir -p "$package" "$5/bin"
    echo '{"name":"@scope/walk","version":"1.2.3","bin":{"walk":"cli.js"}}' > "$package/package.json"
    printf '#!/bin/sh\n' > "$5/bin/walk"
    chmod 755 "$5/bin/walk" ;;
esac
"#;

/// Keeps its tools in `UV_TOOL_DIR`, as uv does.
const UV: &str = r#"#!/bin/sh
echo "$*" >> "$LOG"
case "$2" in
  list) [ -f "$UV_TOOL_DIR/installed" ] && cat "$UV_TOOL_DIR/installed"; exit 0 ;;
  dir) echo "$UV_TOOL_BIN_DIR" ;;
  install)
    mkdir -p "$UV_TOOL_DIR" "$UV_TOOL_BIN_DIR"
    echo "py-agent v2.0.0" > "$UV_TOOL_DIR/installed"
    printf '#!/bin/sh\n' > "$UV_TOOL_BIN_DIR/py-agent"
    chmod 755 "$UV_TOOL_BIN_DIR/py-agent" ;;
esac
"#;

struct Machine {
    folder: tempfile::TempDir,
    agents: Agents,
}

impl Machine {
    fn new(programs: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let tools = folder.path().join("path");
        std::fs::create_dir_all(&tools).expect("a folder");
        for (name, text) in programs {
            let file = tools.join(name);
            std::fs::write(&file, text).expect("a script");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))
                .expect("a program");
        }
        let base = folder.path().join("base");
        let clock = Arc::new(ManualClock::at(0));
        let catalog = Catalog::new(
            "https://registry.test/registry.json",
            &base.join("caches"),
            Arc::new(Listed),
            clock.clone(),
        );
        let binaries = Binaries::new(&base, Arc::new(Listed), clock.clone());
        let agents = Agents::new(catalog, Packages::new(&base, clock), binaries);
        Self { folder, agents }
    }

    fn base(&self) -> PathBuf {
        self.folder.path().join("base")
    }

    fn env(&self) -> Env {
        let path = format!(
            "{}:/usr/bin:/bin",
            self.folder.path().join("path").display()
        );
        [("PATH", path), ("LOG", self.log().display().to_string())]
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect()
    }

    fn log(&self) -> PathBuf {
        self.folder.path().join("calls.log")
    }

    fn calls(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.log()).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }

    fn instance(&self, config: Value) -> Instance {
        let entry = json!({"config": config});
        Instance::read(&entry, &self.env(), self.folder.path()).expect("an instance")
    }
}

fn argument<'a>(env: &'a Env, name: &str) -> &'a str {
    env.get(std::ffi::OsStr::new(name))
        .and_then(|value| value.to_str())
        .unwrap_or_default()
}

#[tokio::test]
async fn installs_an_npm_agent_once_and_starts_it() {
    let machine = Machine::new(&[("npm", NPM)]);
    let answer = machine
        .agents
        .prepare("walk-agent", &machine.env())
        .await
        .expect("installed");
    assert_eq!(
        answer,
        json!({"agentId": "walk-agent", "version": "1.2.3", "distribution": "npx", "prepared": true})
    );
    let root = machine.base().join("tools/walk-agent/1.2.3/npm");
    let prefix = root.display();
    let calls = machine.calls();
    assert!(
        calls.contains(&format!(
            "install --global @scope/walk@1.2.3 --prefix {prefix}"
        )),
        "{calls:?}"
    );

    let instance = machine.instance(json!({"agentId": "walk-agent", "commandArgs": ["--unused"]}));
    let command = machine
        .agents
        .command(
            &instance,
            "walk-agent",
            Path::new("/work"),
            &[("EXTRA".into(), "1".into())],
        )
        .await
        .expect("a command");
    assert_eq!(command.program, root.join("bin/walk").display().to_string());
    assert_eq!(command.args, ["--acp"]);
    assert_eq!(command.cwd.as_deref(), Some(Path::new("/work")));
    assert_eq!(argument(&command.env, "WALK"), "yes");
    assert_eq!(argument(&command.env, "EXTRA"), "1");
    let path = argument(&command.env, "PATH");
    assert!(path.starts_with(&format!("{prefix}/bin:")), "{path}");
    assert_eq!(machine.calls(), calls, "the receipt answers");

    // A receipt whose package is gone is not believed.
    std::fs::remove_file(root.join("lib/node_modules/@scope/walk/package.json")).expect("removed");
    machine
        .agents
        .command(&instance, "walk-agent", Path::new("/work"), &[])
        .await
        .expect("installed again");
    assert!(machine.calls().len() > calls.len());
}

/// Every request that starts an agent holds the futures of the install by value,
/// level by level, and in a debug build each level pays for them in stack: with
/// buffers of the package manager's output in them, "set a provider" ran a
/// worker's 2 MiB over. The install alone took 1.3 MiB then; it takes 160 KiB.
#[test]
fn an_install_fits_a_small_stack() {
    let small = std::thread::Builder::new().stack_size(512 << 10);
    let installing = small.spawn(|| {
        let machine = Machine::new(&[("npm", NPM)]);
        let env = machine.env();
        let mut builder = tokio::runtime::Builder::new_current_thread();
        let runtime = builder.enable_all().build().expect("a runtime");
        let prepared = machine.agents.prepare("walk-agent", &env);
        runtime.block_on(prepared).expect("installed");
    });
    installing.expect("a thread").join().expect("no panic");
}

#[tokio::test]
async fn installs_a_pypi_agent_with_uv() {
    let machine = Machine::new(&[("uv", UV)]);
    let instance = machine.instance(json!({"agentId": "py-agent"}));
    let command = machine
        .agents
        .command(&instance, "py-agent", Path::new("/work"), &[])
        .await
        .expect("a command");
    let root = machine.base().join("tools/py-agent/2.0.0/python");
    assert_eq!(
        command.program,
        root.join("bin/py-agent").display().to_string()
    );
    let installs = |calls: &[String]| {
        let install = "tool install --force py-agent==2.0.0";
        calls.iter().filter(|call| *call == install).count()
    };
    assert_eq!(installs(&machine.calls()), 1);
    machine
        .agents
        .command(&instance, "py-agent", Path::new("/work"), &[])
        .await
        .expect("a command");
    assert_eq!(installs(&machine.calls()), 1, "uv still lists it");
}

#[tokio::test]
async fn says_why_an_agent_cannot_be_installed() {
    let machine = Machine::new(&[("npm", NPM)]);
    let mut env = machine.env();
    env.insert("FAILING".into(), "1".into());
    let refusal = machine
        .agents
        .prepare("walk-agent", &env)
        .await
        .expect_err("npm failed");
    let npm = machine.folder.path().join("path/npm");
    assert_eq!(
        refusal.message,
        format!(
            "ACP Registry install command '{}' exited with code 7: resolving\nboom",
            npm.display()
        )
    );
    assert_eq!(refusal.wire()["reason"], "install_failed");

    let refusal = Machine::new(&[])
        .agents
        .prepare("nobody", &Env::default())
        .await
        .expect_err("not listed");
    assert_eq!(
        refusal.message,
        "ACP Registry does not contain agent 'nobody'."
    );

    let without = [("PATH".into(), "/nowhere".into())].into_iter().collect();
    let refusal = machine
        .agents
        .prepare("walk-agent", &without)
        .await
        .expect_err("no npm");
    assert_eq!(
        refusal.message,
        "ACP Registry agent walk-agent requires 'npm', but it is not available on this environment's PATH."
    );
    assert_eq!(refusal.wire()["reason"], "runner_unavailable");
}

#[tokio::test]
async fn says_what_an_instance_has() {
    let machine = Machine::new(&[("npm", NPM)]);
    let look = async |config: Value| {
        let instance = machine.instance(config);
        let id = instance.clone();
        let id = talia_acp_registry::agents::Shared::registry_id(&id).unwrap_or_default();
        machine.agents.inspect(&instance, id).await
    };
    let Inspection::Registry {
        version,
        documentation,
        ..
    } = look(json!({"agentId": "walk-agent"})).await
    else {
        panic!("ready");
    };
    assert_eq!(version.as_deref(), Some("1.2.3"));
    assert_eq!(documentation.as_deref(), Some("https://walk.example"));
    assert_eq!(look(json!({})).await, Inspection::Unconfigured);
    assert_eq!(
        look(json!({"agentId": "nobody"})).await,
        Inspection::NotFound("nobody".to_owned())
    );
    assert_eq!(
        look(json!({"agentId": "py-agent"})).await,
        Inspection::NoRunner {
            runner: "uv".to_owned(),
            version: "2.0.0".to_owned()
        }
    );
    assert_eq!(
        look(json!({"agentId": "walk-agent", "distribution": "uvx"})).await,
        Inspection::Incompatible {
            agent: "walk-agent".to_owned(),
            version: "1.2.3".to_owned()
        }
    );
    // A command of the user's own takes the package's place.
    let Inspection::Registry { version, .. } =
        look(json!({"agentId": "walk-agent", "commandPath": "sh"})).await
    else {
        panic!("ready");
    };
    assert_eq!(version, None);
    assert!(machine.calls().is_empty(), "looking installs nothing");
}
