//! What the web app calls when the user sends the first message of a new
//! thread: upstream's `ThreadLaunchService`. The git work of a new worktree is
//! behind the kernel's `WorktreeLaunches`. It also writes the thread's title
//! ([`title`]), which upstream does beside it.

mod child;
mod error;
mod intake;
mod launch;
pub mod names;
mod prepare;
mod prepared_run;
mod projection;
mod rename;
mod rpc;
mod server;
mod strategy;
mod texts;
pub mod title;

use std::sync::{Arc, OnceLock};

use talia_app::{EnvironmentCapabilities, Feature, Registry};
use talia_kernel::{
    AttachmentTexts, CommandGate, DriverList, OrchestrationRegistry, ProjectClones,
    RunPreparations, ScratchFolders, ServerLaunches,
};

pub use error::{LaunchError, Underlying};
pub use launch::{Launcher, Services};
use names::{BranchNames, Namer};
pub use prepared_run::PreparedRuns;

pub struct LaunchFeature;

impl Feature for LaunchFeature {
    fn name(&self) -> &'static str {
        "launch"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>().announce(&[
            "requiredWorktreeBootstrap",
            "worktreeLaunchWithoutBaseRef",
            "threadTitleRegeneration",
        ]);
        let services = Services {
            dispatcher: app.needs(),
            sink: app.needs(),
            reads: app.needs(),
            env: app.needs(),
            options: app.needs(),
            projects: app.wants(),
            settings: app.wants(),
            policy: app.wants(),
            scopes: app.wants(),
            worktrees: app.wants(),
            names: app.wants(),
        };
        // There even when no adapter crate fills it.
        app.slot::<DriverList>();
        let namer = Namer {
            settings: app.wants(),
            options: app.needs(),
            env: app.needs(),
            drivers: app.needs(),
            health: title::Health::of(app),
            writers: OnceLock::new(),
        };
        app.provides::<dyn BranchNames>(Arc::new(namer));
        let launcher = Launcher::new(services.clone())
            .with_scratch(app.wants::<dyn ScratchFolders>())
            .with_clones(app.wants::<dyn ProjectClones>())
            .with_texts(app.wants::<dyn AttachmentTexts>());
        app.provides::<dyn ServerLaunches>(Arc::new(launcher.clone()));
        app.provides::<dyn RunPreparations>(Arc::new(launcher.clone()));
        let gate = app.wants::<dyn CommandGate>();
        let handler = PreparedRuns::handler(services);
        app.command("prepared-run.progress", handler.clone());
        app.command("prepared-run.release", handler.clone());
        app.command("prepared-run.fail", handler.clone());
        app.command("prepared-run.retry", handler);
        let rpc_launcher = launcher.clone();
        app.unary("orchestration.launchThread", move |request| {
            rpc::launch_thread(rpc_launcher.clone(), gate.clone(), request)
        });
        title::register(app);
        texts::register(app);
        app.on_stop(move || {
            let launcher = launcher.clone();
            async move {
                launcher.shutdown().await;
                Ok(())
            }
        });
    }
}
