//! The only code here that deletes installs (`deviceToolMaintenance.ts`):
//! upstream's own script, run with `node` as upstream runs it. It keeps the
//! required version, the newest other one and whatever a running program still
//! uses, under a lock folder, and does nothing before the required one is
//! complete.

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::env::{HostEnv, RunOptions};
use crate::toolchain::Tool;

/// `apps/server/src/device/deviceToolMaintenance.raw.cjs` of the pin (MIT).
pub(crate) const SCRIPT: &str = include_str!("deviceToolMaintenance.cjs");

/// Removes versions of `tool` below `<base>/tools` that nothing needs. A
/// failure is ignored: an old install left behind costs only disk.
pub async fn prune(env: &HostEnv, node: &str, base_dir: &Path, tool: Tool) {
    let root = json!(base_dir.join("tools").to_string_lossy());
    let specs = json!([[tool.name(), tool.version()]]);
    let script = format!(
        "{SCRIPT}\npruneTools({root}, {specs}, false).catch(error => {{ console.error(error.message); process.exitCode = 1; }});"
    );
    let ran = env
        .run(
            &env.vars,
            node,
            &["-e", &script],
            RunOptions {
                timeout: Some(Duration::from_secs(60)),
                ..RunOptions::default()
            },
        )
        .await;
    if ran.code != 0 {
        tracing::warn!(
            tool = tool.name(),
            code = ran.code,
            "device tool maintenance failed"
        );
    }
}

/// `deviceToolMaintenance.test.ts`, its layout with a folder per tool. The
/// script needs a real `node`; without one there is nothing to check.
#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, SystemTime};

    use super::prune;
    use crate::env::{HostEnv, Os};
    use crate::toolchain::Tool;

    #[tokio::test]
    async fn keeps_the_pin_the_one_before_it_and_what_runs() -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        let env = HostEnv {
            os: Os::current(),
            vars: std::env::vars_os().collect(),
            cwd: base.path().to_owned(),
        };
        let Some(node) = env.node() else {
            eprintln!("no node on PATH: the pruning script was not run");
            return Ok(());
        };
        let base = base.path().canonicalize()?;
        let pin = Tool::Hub.version();
        let folder = |version: &str| base.join("tools").join(Tool::Hub.name()).join(version);
        let versions = ["0.1.0", "0.2.0", "0.3.0", "0.4.0", "0.5.0", pin];
        for (age, version) in versions.iter().enumerate() {
            fs::create_dir_all(folder(version))?;
            // 0.5.0 is an install that never completed.
            if *version == "0.5.0" {
                continue;
            }
            let sentinel = folder(version).join(".install-complete");
            fs::write(&sentinel, version)?;
            let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1 + age as u64);
            fs::File::options()
                .write(true)
                .open(sentinel)?
                .set_modified(modified)?;
        }
        // Something still runs from 0.2.0.
        let mut helper = Command::new("/bin/sh")
            .args(["-c", "read line", "sh"])
            .arg(folder("0.2.0").join("active-helper.cjs"))
            .stdin(Stdio::piped())
            .spawn()?;

        prune(&env, &node.to_string_lossy(), &base, Tool::Hub).await;
        let left = |version: &str| Path::is_dir(&folder(version));
        let left: Vec<&str> = versions.into_iter().filter(|v| left(v)).collect();
        helper.kill()?;
        helper.wait()?;
        assert_eq!(left, ["0.2.0", "0.4.0", "0.5.0", pin]);
        Ok(())
    }
}
