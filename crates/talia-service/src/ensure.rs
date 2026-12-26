//! A server in the background for whoever needs one, as `talia connect` does
//! (upstream's `ensureBackgroundServer`). What is installed stays as it is: a
//! service that is down is started, and none is written anew.

use std::net::TcpListener;
use std::path::Path;

use crate::manager::{self, Manager};
use crate::{
    Around, Install, PATIENCE, Refused, Service, Started, indented, release, server, unit,
};

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ensured {
    /// It runs, or is still starting, and this was done for that.
    Runs(String),
    /// This machine has no manager of services that talia knows.
    Unavailable,
    /// Why not, and no service for this data is there.
    Failed(String),
    /// Why not, although one is there, which may still start by itself.
    Stuck(String),
}

impl Install {
    /// The same on the first free port from its own on, where nobody named one.
    pub(crate) fn on_a_free_port(self) -> Self {
        let is_free = |port: &u16| TcpListener::bind((self.host.as_str(), *port)).is_ok();
        let port = (self.port..=self.port.saturating_add(20)).find(is_free);
        Self {
            port: port.unwrap_or(self.port),
            ..self
        }
    }
}

/// Whether the file at `unit` is that of a service for `base_dir`, or may be.
fn is_there(unit: &Path, base_dir: &Path) -> bool {
    match std::fs::read_to_string(unit) {
        Ok(text) => unit::read(&text).is_none_or(|it| it.base_dir == base_dir),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Has the service run for the data of `fresh`, which is what one is installed
/// with where there is none. For a folder that no server has.
pub async fn ensure(fresh: &Install, around: &Around) -> Ensured {
    if let Err(why) = around.refuse_root() {
        return Ensured::Failed(why.to_string());
    }
    let (done, unit) = match Manager::reach_or_wake(around, true).await {
        Ok(manager) => {
            let service = Service::new(around, manager).await;
            (service.ensure(fresh).await, service.manager.unit())
        }
        Err(why) if !why.has_manager => return Ensured::Unavailable,
        Err(why) => (Err(why.why), manager::usual_unit(around)),
    };
    match done {
        Ok(how) => Ensured::Runs(how),
        // Looked at only now: what was installed here may not start.
        Err(why) if is_there(&unit, &fresh.base_dir) => Ensured::Stuck(why.to_string()),
        Err(why) => Ensured::Failed(why.to_string()),
    }
}

impl Service<'_> {
    async fn ensure(&self, fresh: &Install) -> Result<String, Refused> {
        self.refuse_other_home()?;
        let Some(there) = self.installed()? else {
            self.install(&fresh.clone().on_a_free_port(), false).await?;
            let version = self.program().canonicalize();
            let version = version.map(|program| (self.around.version_of)(&program));
            let version = version.unwrap_or_default();
            let version = release::of_package(&version).or(version.lines().next());
            let version = version.unwrap_or_default().trim_start_matches("talia ");
            let mut said = format!(
                "Service installed · talia {version} · Log: {}",
                server::log_file(&fresh.base_dir).display()
            );
            if let Some(note) = self.unseen_variables(fresh) {
                said.push('\n');
                said.push_str(note.trim_end());
            }
            return Ok(said);
        };
        if there.base_dir != fresh.base_dir {
            return Err(Refused(format!(
                "The service of this user is for the data in {}, and there is one for each user.",
                there.base_dir.display()
            )));
        }
        self.check_update(&there).await?;
        self.check_files(&there)?;
        let state = self.manager.state().await?;
        let started = if state.is_up() {
            // Somebody else has just started it.
            self.look_after(&there, None, PATIENCE).await?
        } else {
            self.check_free(&there, &state, None)?;
            self.start(&there, &state).await?
        };
        match started {
            Started::Ready(_) | Started::Slow => Ok("Background service started.".to_owned()),
            Started::Failed(why) => Err(Refused(format!(
                "talia does not start:{}\n`{}` says more.",
                indented(&why),
                self.command("service status")
            ))),
        }
    }
}
