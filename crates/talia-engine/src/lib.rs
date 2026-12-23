//! Runs commands, the effects they ask for, and the reactors that follow their
//! events. What a command decides, what an effect does and what a reactor
//! reacts to is registered by other crates (`talia_kernel::OrchestrationRegistry`).
//!
//! - [`dispatch`]: receipt, locks, decision, commit.
//! - `rpc`: `orchestration.dispatchCommand` and the gate before it.
//! - [`workers`]: claims effects, runs them and settles them.
//! - `reactors`: gives events to the reactors.

mod cascade;
mod dispatch;
mod gate;
mod locks;
mod places;
mod policy;
mod reactors;
mod rpc;
mod tasks;
#[doc(hidden)]
pub mod text;
#[doc(hidden)]
pub mod workers;

use std::sync::Arc;

use futures_util::FutureExt;
use talia_app::{Feature, Phase, Registry};
use talia_kernel::{CommandGate, CommandTable, Dispatcher, EffectTable, Env, ReactorList};

pub use cascade::cascade;
use dispatch::{Engine, Services};
use gate::Gate;
use reactors::Reactors;
use tasks::Tasks;

pub struct EngineFeature;

impl Feature for EngineFeature {
    fn name(&self) -> &'static str {
        "engine"
    }

    fn register(&self, app: &mut Registry) {
        // Read below as services; `slot` makes sure an empty one exists.
        app.slot::<CommandTable>();
        app.slot::<EffectTable>();
        app.slot::<ReactorList>();
        let tasks = Arc::new(Tasks::default());
        let engine = Arc::new(Engine::new(Services {
            env: app.needs(),
            sink: app.needs(),
            reads: app.needs(),
            overlay: app.needs(),
            commands: app.needs(),
            queue: app.wants(),
            delegation: app.wants(),
            ceiling: app.wants(),
            transcripts: app.wants(),
            stops: app.wants(),
            tasks: Arc::clone(&tasks),
        }));
        let gate = Arc::new(Gate::default());
        app.provides::<dyn Dispatcher>(engine.clone());
        app.provides::<dyn CommandGate>(gate.clone());

        let method = rpc::DispatchCommand {
            engine,
            gate: gate.clone(),
            intake: app.wants(),
        };
        app.unary(rpc::DISPATCH_COMMAND, move |request| {
            let method = method.clone();
            async move { method.call(request).await }
        });

        let open = gate.clone();
        app.on_start(Phase::Welcome, move |_stop| {
            open.open();
            async { Ok(()) }
        });

        let workers = workers::Services {
            env: app.needs(),
            outbox: app.needs(),
            effects: app.needs(),
            launches: app.wants(),
            tasks: Arc::clone(&tasks),
        };
        let reactors = Reactors {
            env: app.needs(),
            sink: app.needs(),
            list: app.needs(),
            tasks: Arc::clone(&tasks),
            from: Arc::default(),
        };
        let before_recovery = reactors.clone();
        app.on_start(Phase::Configure, move |_stop| {
            let reactors = before_recovery.clone();
            async move { Ok(reactors.remember_start().await?) }
        });
        app.on_start(Phase::StartWorkers, {
            let tasks = Arc::clone(&tasks);
            move |server| {
                let stop = tasks.start(&server);
                let (workers, reactors) = (workers.clone(), reactors.clone());
                async move {
                    reactors.start(&stop).await?;
                    workers::start(&workers, &stop);
                    Ok(())
                }
            }
        });

        let env = app.needs::<Env>();
        app.on_stop(move || {
            gate.close();
            let (tasks, env) = (Arc::clone(&tasks), env.clone());
            async move {
                tasks.stop(env.get().clock.as_ref()).await;
                Ok(())
            }
        });
    }
}

/// The words of a caught panic, for the log.
fn panic_text(panic: &(dyn std::any::Any + Send)) -> &str {
    panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("no message")
}

/// Runs code another crate registered. A panic becomes `Err` with its words.
async fn contained<T>(work: impl Future<Output = T>) -> Result<T, String> {
    // What the work borrowed is dropped by every caller when this is an error.
    let caught = std::panic::AssertUnwindSafe(work).catch_unwind().await;
    caught.map_err(|panic| panic_text(panic.as_ref()).to_owned())
}
