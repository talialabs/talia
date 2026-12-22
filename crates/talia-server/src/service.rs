//! `talia service`: what `talia-service` has to know of this process.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use talia_prims::SystemClock;
use talia_service::{Around, Command};

use crate::{access, version};

pub fn run(command: Command) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let (runtime, home) = match (runtime, std::env::home_dir()) {
        (Ok(runtime), Some(home)) if home.is_absolute() => (runtime, home),
        (Err(error), _) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
        _ => {
            eprintln!("There is no home directory to install a service in.");
            return ExitCode::from(1);
        }
    };
    let folder = |name: &str| {
        let folder = std::env::var_os(name).map(PathBuf::from);
        folder.filter(|folder| folder.is_absolute())
    };
    let uid = rustix::process::getuid().as_raw();
    let around = Around {
        clock: Arc::new(SystemClock::new()),
        since_boot: || {
            let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
            Duration::try_from(now).unwrap_or_default()
        },
        home,
        config_home: folder("XDG_CONFIG_HOME"),
        runtime_dir: folder("XDG_RUNTIME_DIR").or_else(|| {
            Some(format!("/run/user/{uid}").into()).filter(|folder: &PathBuf| folder.is_dir())
        }),
        uid,
        sudo: uid == 0 && std::env::var_os("SUDO_USER").is_some(),
        inside: std::fs::read_to_string("/proc/self/cgroup")
            .is_ok_and(|cgroup| talia_service::is_inside(&cgroup)),
        path: None,
        variables: std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .collect(),
        version_of: |program: &Path| version::of(Some(program)),
        address: |host, port, lan| access::address(Some(host), port, lan),
        exposure: access::exposure,
        progress: |what| eprintln!("{what}"),
    };
    match runtime.block_on(talia_service::run(command, &around)) {
        Ok(said) => {
            print!("{said}");
            ExitCode::SUCCESS
        }
        Err(refused) => {
            eprintln!("{refused}");
            ExitCode::from(1)
        }
    }
}
