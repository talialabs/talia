//! After an update of OpenCode: the background service the user registered
//! (`opencode serve --service`) is replaced, so that the new release runs
//! (`OpenCode2Service.ts`). It is the user's process, so it is touched only
//! when the instance's server URL is that service, it answers, and it is
//! another release than the instance's program. Its persistent terminals are
//! handed to the new one, as the TUI's restart does; `opencode service
//! restart` would end them.

mod client;
mod handoff;
mod scope;

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use talia_agent_scope::Launch;

use crate::adapter::Instance;
use crate::process::Env;
use crate::version;

/// `replaceOutdatedService`. It does nothing unless every condition holds; an
/// error is what could not be done.
pub(crate) async fn replace_outdated(instance: &Arc<Instance>) -> Result<(), String> {
    let release = instance.cli_version().await?;
    if !version::is_second_generation(&release) {
        return Ok(());
    }
    let env = &instance.env;
    let home = env
        .get(OsStr::new("HOME"))
        .map_or_else(|| instance.host.home.clone(), PathBuf::from);
    let service = client::Service {
        file: variable(env, "XDG_STATE_HOME")
            .unwrap_or_else(|| home.join(".local").join("state"))
            .join("opencode")
            .join("service.json"),
        http: instance.http.clone(),
        clock: Arc::clone(&instance.host.env.clock),
        uuids: Arc::clone(&instance.host.env.uuids),
    };
    // Only the address in the local registration is asked: the configured URL
    // may be another machine, which must not get the local password.
    let Some(registered) = service.discover(None).await else {
        return Ok(());
    };
    if !is_registered_service(&registered, &instance.settings.server_url) {
        return Ok(());
    }
    // What `service.json` adds below can change `PATH`, which a bare name
    // would then be looked up in.
    let Some(program) = resolve(&instance.settings.binary_path, env) else {
        return Ok(());
    };
    let args = ["serve".to_owned(), "--service".to_owned()];
    let launched = instance
        .host
        .scopes
        .wrap(Launch {
            command: &program,
            args: &args,
            name: "opencode-service",
            thread: None,
            env,
            survives_restart: true,
            shared: true,
        })
        .await;
    let command: Vec<String> = std::iter::once(launched.command)
        .chain(launched.args)
        .collect();
    let mut env = env.clone();
    env.extend(configured(&env, &home).await);
    env.remove(OsStr::new("ELECTRON_RUN_AS_NODE"));
    // Between the stop and the start no service runs, so who gives up waiting
    // for this does not end it, and the end of the server waits for it.
    let replacing = Arc::clone(&instance.replacing).lock_owned().await;
    if service.discover(Some(&release)).await.is_some() {
        return Ok(());
    }
    let command = match launched.unit {
        Some(_) => command,
        None => scope::apart(instance, command, &env).await?,
    };
    if *replacing {
        return Ok(());
    }
    let replaced = tokio::spawn(async move {
        let _replacing = replacing;
        service.stop().await?;
        // Without a version: one that never answers with the program's would
        // otherwise be ended again and again.
        service.ensure(&command, &env).await
    });
    replaced.await.map_err(|error| error.to_string())?
}

fn variable(env: &Env, name: &str) -> Option<PathBuf> {
    env.get(OsStr::new(name)).map(PathBuf::from)
}

/// The variables `service.json` of the OpenCode configuration adds, as
/// `opencode` itself passes them, without the one that would move the
/// registration.
async fn configured(env: &Env, home: &Path) -> Vec<(OsString, OsString)> {
    let folder = variable(env, "OPENCODE_CONFIG_DIR").unwrap_or_else(|| {
        variable(env, "XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("opencode")
    });
    let Ok(text) = tokio::fs::read(folder.join("service.json")).await else {
        return Vec::new();
    };
    let Ok(Value::Object(mut config)) = serde_json::from_slice(&text) else {
        return Vec::new();
    };
    let Some(Value::Object(variables)) = config.remove("env") else {
        return Vec::new();
    };
    let variables: Option<Vec<(OsString, OsString)>> = variables
        .into_iter()
        .map(|(name, value)| Some((name.into(), value.as_str()?.into())))
        .collect();
    let mut variables = variables.unwrap_or_default();
    variables.retain(|(name, _)| name != "XDG_STATE_HOME");
    variables
}

/// `isRegisteredService`: whether the configured URL reaches the registered
/// listener on this machine.
fn is_registered_service(registered: &str, configured: &str) -> bool {
    let (Ok(registered), Ok(configured)) =
        (url::Url::parse(registered), url::Url::parse(configured))
    else {
        return false;
    };
    if registered.scheme() != configured.scheme() || registered.port() != configured.port() {
        return false;
    }
    // A wildcard listener covers only its own family's loopback; `localhost`
    // could be either.
    let (registered, configured) = (registered.host_str(), configured.host_str());
    registered == configured
        || (registered == Some("0.0.0.0") && configured == Some("127.0.0.1"))
        || (registered == Some("[::]") && configured == Some("[::1]"))
}

/// `resolveCommandPath`: the program as it would be started.
fn resolve(program: &str, env: &Env) -> Option<String> {
    let executable = |path: &Path| {
        std::fs::metadata(path)
            .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return executable(Path::new(program)).then(|| program.to_owned());
    }
    let path = env.get(OsStr::new("PATH"))?;
    std::env::split_paths(path)
        .map(|folder| folder.join(program))
        .find(|candidate| executable(candidate))
        .and_then(|found| found.into_os_string().into_string().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses of upstream's `OpenCode2Service.test.ts`, and what
    /// `isRegisteredService` says of the others.
    #[test]
    fn only_the_registered_listener_is_the_configured_server() {
        let registered = "http://0.0.0.0:49374";
        assert!(is_registered_service(registered, "http://127.0.0.1:49374"));
        for elsewhere in [
            "http://192.168.1.5:49374",
            "http://127.0.0.1:4096",
            "http://[::1]:49374",
            "http://localhost:49374",
            "https://127.0.0.1:49374",
            "not a url",
        ] {
            assert!(!is_registered_service(registered, elsewhere), "{elsewhere}");
        }
        assert!(is_registered_service(
            "http://[::]:49374",
            "http://[::1]:49374"
        ));
        assert!(!is_registered_service(
            "http://[::]:49374",
            "http://127.0.0.1:49374"
        ));
        assert!(is_registered_service(
            "http://localhost:80",
            "http://localhost"
        ));
    }
}
