//! A server in the background for whoever needs one, as `talia connect` does
//! (upstream's `ensureBackgroundServer`). What is installed stays as it is: a
//! service that is down is started, and none is written anew.

use std::net::TcpListener;

use crate::manager::Manager;
use crate::{Around, Install, PATIENCE, Refused, Service, Started, indented, release, server};

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ensured {
    /// It runs, or is still starting, and this was done for that.
    Runs(String),
    /// This machine has no manager of services that talia knows.
    Unavailable,
    Failed(String),
}

/// Has the service run for the data of `fresh`, which is what one is installed
/// with where there is none. For a folder that no server has.
pub async fn ensure(fresh: &Install, around: &Around) -> Ensured {
    if let Err(why) = around.refuse_root() {
        return Ensured::Failed(why.to_string());
    }
    let done = match Manager::reach_or_wake(around, true).await {
        Ok(manager) => Service::new(around, manager).await.ensure(fresh).await,
        Err(why) if !why.has_manager => return Ensured::Unavailable,
        Err(why) => Err(why.why),
    };
    done.map_or_else(|why| Ensured::Failed(why.to_string()), Ensured::Runs)
}

impl Service<'_> {
    async fn ensure(&self, fresh: &Install) -> Result<String, Refused> {
        self.refuse_other_home()?;
        let Some(there) = self.installed()? else {
            // Nobody named the port, so the next one is as good.
            let is_free = |port: &u16| TcpListener::bind((fresh.host.as_str(), *port)).is_ok();
            let port = (fresh.port..=fresh.port.saturating_add(20)).find(is_free);
            let options = Install {
                port: port.unwrap_or(fresh.port),
                ..fresh.clone()
            };
            self.install(&options, false).await?;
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
