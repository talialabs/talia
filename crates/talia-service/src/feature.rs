//! SECURITY: the server's part of updating itself: it looks ahead
//! (`ahead.rs`), says that a newer version waits, and starts its installation
//! when somebody with the right to maintain the environment presses. Upstream:
//! `cloud/selfUpdate.ts`, and `ServerEnvironment.ts` for what it says.
//!
//! A client names a version and nothing else, and only the release that waits is
//! installed. One that names a newer release than waits here, as talia's app does
//! that is newer itself, makes the server look at once and not at the next hour:
//! the same look with the same checks, for the newest release of this server's
//! own channel, whatever was named. What installs it runs outside the service
//! (`press.rs`), because the server ends on the way. For a server that somebody
//! started by hand the installed version can be the newer one already: that
//! counts as what waits, and is only started.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{
    Environment, Feature, Need, Phase, Registry, RpcError, RpcRequest, RpcSink, ServerOptions,
    ServerUpdates, Streaming, UpdateOffer,
};
use talia_kernel::{Env, LifecycleNotices};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::by_hand::{self, ByHand, Process, Serves, Start};
use crate::journal::{self, Record, Status};
use crate::{Around, Refused, ahead, command, press, release, server, waiting};

/// The reason upstream's error carries when this server may not update itself.
const CANNOT: &str = "talia cannot update itself. Update it on the server machine.";
const ONE_AT_A_TIME: &str = "A server update is already in progress.";

/// When a newer version is looked for, as upstream.
const FIRST: Duration = Duration::from_secs(60);
const AGAIN: Duration = Duration::from_secs(60 * 60);
/// How often the journal is looked at while the program outside works.
const LOOK: Duration = Duration::from_millis(250);
/// And every how many of these, whether that program is still there.
const ASK: u32 = 20;
/// How often, and how many times, a release that lacks its files for a moment is
/// looked at again for somebody who pressed: five minutes.
const PUBLISHED: (Duration, u32) = (Duration::from_secs(30), 10);
/// What a client can show meanwhile.
const PUBLISHING: &str = "Its files are being published…";

/// How far a press is.
enum Step {
    /// With the id of the update and what it brings, which upstream sends at
    /// the end alone: a client that loses the connection before that knows by
    /// them which outcome is its own. Upstream's clients pass over them.
    Stage(Value),
    Done(Value),
}

/// `talia-server` gives it what the program knows of itself.
pub struct SelfUpdateFeature {
    around: Arc<Around>,
    /// What `serverVersion` is when nothing waits.
    speaks: &'static str,
    serves: Serves,
}

impl SelfUpdateFeature {
    pub fn new(around: Arc<Around>, speaks: &'static str, serves: Serves) -> Self {
        Self {
            around,
            speaks,
            serves,
        }
    }
}

struct Updates {
    around: Arc<Around>,
    speaks: &'static str,
    /// The release that this is, when it can update itself.
    own: Option<String>,
    /// Somebody started it by hand, with this.
    by_hand: Option<Start>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    environment: Need<dyn Environment>,
    notices: Need<dyn LifecycleNotices>,
    waits: Mutex<Option<waiting::Release>>,
    /// Why it cannot update itself, in words for a person.
    cannot: Mutex<Option<String>>,
    /// Held while somebody looks for a newer release: the hour or a press.
    looking: tokio::sync::Mutex<()>,
    installing: AtomicBool,
}

fn refusal(reason: impl AsRef<str>) -> RpcError {
    let reason = reason.as_ref().trim();
    RpcError::Fail(json!({ "_tag": "ServerSelfUpdateError", "reason": reason }))
}

impl From<Refused> for RpcError {
    fn from(why: Refused) -> Self {
        refusal(why.0)
    }
}

impl ServerUpdates for Updates {
    fn offer(&self) -> Option<UpdateOffer> {
        let own = self.own.as_ref()?;
        let waits = self.waits().filter(|_| self.held().is_none())?;
        Some(UpdateOffer {
            server_version: format!("talia {own} ({} is ready)", waits.version),
            capabilities: Map::from_iter([
                ("serverSelfUpdate".to_owned(), json!("boot-service")),
                ("serverSelfUpdateProgress".to_owned(), json!(true)),
                ("serverUpdateStaging".to_owned(), json!(true)),
                // Turns that run are begun again by the next server, as after
                // any other restart of the service.
                ("serverUpdateThreadContinuation".to_owned(), json!(true)),
            ]),
        })
    }

    fn installation(&self) -> Map<String, Value> {
        let release = release::of_package(&self.around.own);
        let release = release.map(|release| ("release".to_owned(), json!(release)));
        let cannot = self.cannot.lock().unwrap_or_else(PoisonError::into_inner);
        // It can change while the server runs: its terminal is closed.
        let updates = match cannot.as_deref().or_else(|| self.held()) {
            Some(why) => ("cannotUpdate".to_owned(), json!(why)),
            // A press may name any newer release of the channel.
            None => ("updatesTo".to_owned(), json!("newest")),
        };
        release.into_iter().chain([updates]).collect()
    }

    fn outcome(&self) -> Option<Value> {
        let record = journal::read(&self.journal())?;
        record.outcome(release::of_package(&self.around.own))
    }
}

impl Updates {
    fn journal(&self) -> PathBuf {
        journal::path(&self.options.get().base_dir)
    }

    /// Why nobody but whoever started this server can replace it.
    fn held(&self) -> Option<&'static str> {
        self.by_hand.as_ref()?;
        let base_dir = &self.options.get().base_dir;
        by_hand::why_not(&self.around, base_dir, std::process::id())
    }

    /// The machine, as an update of this server sees it.
    fn around(&self) -> Result<Arc<Around>, Refused> {
        let Some(start) = &self.by_hand else {
            return Ok(Arc::clone(&self.around));
        };
        if let Some(why) = self.held() {
            return Err(Refused(why.to_owned()));
        }
        let options = self.options.get();
        let own = server::record(&options.base_dir);
        let own = own.filter(|record| record.pid == std::process::id());
        let own = own.ok_or_else(|| Refused("This server is not ready yet.".to_owned()))?;
        let mut hand = ByHand::of(&own, &options.base_dir, start.clone());
        hand.static_dir.clone_from(&options.static_dir);
        if hand.output.is_none() {
            let output = std::fs::read_link("/proc/self/fd/1").ok();
            hand.output = output.filter(|output| output.is_file());
        }
        Ok(Arc::new(Around {
            by_hand: Some(Arc::new(Process::new(hand))),
            ..(*self.around).clone()
        }))
    }

    fn waits(&self) -> Option<waiting::Release> {
        let waits = self.waits.lock().unwrap_or_else(PoisonError::into_inner);
        waits.clone()
    }

    fn set_waits(&self, waits: Option<waiting::Release>) {
        *self.waits.lock().unwrap_or_else(PoisonError::into_inner) = waits;
    }

    /// Whether the organisation of this machine lets it update itself now.
    fn see_policy(&self) {
        let Some(own) = &self.own else { return };
        let cannot = ahead::forbidden(&self.around, release::Channel::of(own));
        *self.cannot.lock().unwrap_or_else(PoisonError::into_inner) = cannot;
    }

    /// What waits, after it can have changed.
    fn see_waits(&self) {
        let installed = || {
            let around = self.around().ok()?;
            Some(ahead::installed(&around)?.1)
        };
        let still = self.waits();
        let still = still.filter(|waits| installed().as_ref() == Some(&waits.version));
        self.set_waits(ahead::newer(&self.around).or(still));
    }

    /// The installed version as one that waits, when only the restart is left.
    async fn installed(&self, around: &Around) -> Option<waiting::Release> {
        let (folder, version) = ahead::installed(around)?;
        let speaks = ahead::says(around, &folder).await;
        Some(waiting::Release {
            version,
            speaks: speaks.unwrap_or_else(|| self.speaks.to_owned()),
            files: BTreeMap::new(),
        })
    }

    /// The package of `waits`, looked at once more before it is installed, here
    /// and at GitHub. What is not to be installed any more is offered no more.
    /// GitHub is not asked of the installed one: that runs from the next start
    /// on, whoever makes it.
    async fn ready(&self, around: &Around, waits: &waiting::Release) -> Result<PathBuf, Refused> {
        if let Some((folder, version)) = ahead::installed(around)
            && version == waits.version
        {
            return Ok(folder);
        }
        let why = match waiting::package(&self.around, waits).await {
            Err(why) => why,
            Ok(package) => {
                if !ahead::is_withdrawn(&self.around, waits).await {
                    return Ok(package);
                }
                Refused(format!(
                    "talia {} was withdrawn by its makers. Nothing was changed.",
                    waits.version
                ))
            }
        };
        if let Err(error) = ahead::throw_away(&self.around) {
            tracing::warn!("{error}");
        }
        self.set_waits(None);
        Err(why)
    }

    /// Looks for a newer release until the server stops.
    async fn look_ahead(&self, stop: CancellationToken) {
        let clock = Arc::clone(&self.env.get().clock);
        let (mut refused, mut warned) = (None, None);
        let mut wait = FIRST;
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = clock.sleep(wait) => {}
            }
            wait = AGAIN;
            let _one = tokio::select! {
                () = stop.cancelled() => return,
                one = self.looking.lock() => one,
            };
            self.see_policy();
            if self.installing.load(Ordering::SeqCst) {
                continue;
            }
            // What cannot be replaced says so itself.
            let Ok(around) = self.around() else {
                continue;
            };
            let before = self.waits();
            let looked = tokio::select! {
                () = stop.cancelled() => return,
                looked = ahead::look(&around, self.speaks, &mut refused) => looked,
            };
            match looked {
                Ok(waits) => {
                    let waits = match waits {
                        None => self.installed(&around).await,
                        waits => waits,
                    };
                    if waits != before
                        && let Some(waits) = &waits
                    {
                        tracing::info!("talia {} is ready to install", waits.version);
                    }
                    warned = None;
                    self.set_waits(waits);
                }
                Err(unfit) => {
                    let why = unfit.why;
                    // A policy says the same every hour.
                    if warned.as_ref() != Some(&why) {
                        tracing::warn!(
                            "could not prepare a newer talia: {}",
                            crate::one_line(&why.0)
                        );
                    }
                    warned = Some(why);
                    // What waited can have been replaced on the way, or a policy
                    // has come.
                    self.see_waits();
                }
            }
        }
    }

    /// `target` is the name of a release of this server's own channel. What
    /// upstream's clients ask for is none of talia.
    fn could_be(&self, own: &str, target: &str) -> bool {
        target != self.speaks
            && release::is_exact(target)
            && release::Channel::of(target) == release::Channel::of(own)
    }

    /// The release that `payload` names, when it is one that this server could
    /// have and that is newer than what waits.
    fn unseen(&self, payload: &Value) -> Option<String> {
        let own = self.own.as_ref()?;
        let target = payload["targetVersion"].as_str()?.trim();
        if !self.could_be(own, target)
            || self.held().is_some()
            || ahead::forbidden(&self.around, release::Channel::of(own)).is_some()
        {
            return None;
        }
        let waits = self.waits();
        let newest = waits.as_ref().map_or(own, |waits| &waits.version);
        release::compare(target, newest)
            .is_gt()
            .then(|| target.to_owned())
    }

    /// Looks now, because somebody knows of `target`. Gives the newest release,
    /// which is that one or a newer one. `comes` is called while its files are
    /// still being put there.
    async fn look_now(&self, target: &str, comes: impl Fn()) -> Result<waiting::Release, Refused> {
        let _one = self.looking.lock().await;
        let has_it = |waits: &waiting::Release| release::compare(&waits.version, target).is_ge();
        // Whoever had the lock can have fetched it.
        if let Some(waits) = self.waits().filter(has_it) {
            return Ok(waits);
        }
        let around = self.around()?;
        if let Some(installed) = self.installed(&around).await.filter(has_it) {
            self.set_waits(Some(installed.clone()));
            return Ok(installed);
        }
        let clock = Arc::clone(&self.env.get().clock);
        let (pause, mut tries) = PUBLISHED;
        let waits = loop {
            // What failed its checks an hour ago is tried again for a person.
            match ahead::look(&around, self.speaks, &mut None).await {
                Ok(waits) => break waits,
                Err(unfit) if unfit.comes && tries > 0 => {
                    tries -= 1;
                    comes();
                    clock.sleep(pause).await;
                }
                Err(unfit) => {
                    self.see_waits();
                    return Err(unfit.why);
                }
            }
        };
        let waits = match waits {
            None => self.installed(&around).await,
            waits => waits,
        };
        self.set_waits(waits.clone());
        waits.filter(has_it).ok_or_else(|| {
            Refused(format!(
                "talia {target} is not among the releases yet. Nothing was changed."
            ))
        })
    }

    /// The release that `payload` asks for.
    fn asked(&self, payload: &Value) -> Result<waiting::Release, RpcError> {
        let Some(own) = &self.own else {
            return Err(refusal(CANNOT));
        };
        if let Some(why) = ahead::forbidden(&self.around, release::Channel::of(own)) {
            return Err(refusal(why));
        }
        if let Some(why) = self.held() {
            return Err(refusal(why));
        }
        let Some(waits) = self.waits() else {
            return Err(refusal(format!(
                "talia {own} is the newest version that is ready here. It looks for a newer one \
                 every hour; `talia update` on the server machine does it at once."
            )));
        };
        let target = payload["targetVersion"].as_str().unwrap_or_default().trim();
        // The hour can have brought a newer one than the client has heard of.
        let is_passed = self.could_be(own, target)
            && release::compare(target, own).is_gt()
            && release::compare(target, &waits.version).is_lt();
        // A client that is of the version this server speaks asks for that, and
        // means the one that waits (`environment.rs` in talia-web).
        if is_passed || [self.speaks, &waits.version, &waits.speaks].contains(&target) {
            return Ok(waits);
        }
        Err(refusal(format!(
            "talia {} is what is ready here, not {target}. Update from talia's own web app, or \
             with `talia update` on the server machine.",
            waits.version
        )))
    }

    /// The whole of an update, up to where the service is about to restart. It
    /// goes on without the client who asked.
    async fn update(
        self: &Arc<Self>,
        payload: Value,
        steps: mpsc::UnboundedSender<Step>,
    ) -> Result<(), RpcError> {
        // Nobody listening any more is fine.
        let say = |step| drop(steps.send(step));
        let is_staging = payload["stageOnly"] == true;
        let id = self.env.get().uuids.v4();
        let waits = match self.unseen(&payload) {
            Some(_) if self.installing.load(Ordering::SeqCst) => {
                return Err(refusal(ONE_AT_A_TIME));
            }
            Some(target) => {
                let mut stage = json!({ "stage": "downloading" });
                if !is_staging {
                    stage["updateId"] = json!(id);
                }
                say(Step::Stage(stage.clone()));
                stage["note"] = json!(PUBLISHING);
                let comes = || say(Step::Stage(stage.clone()));
                let looked = self.look_now(&target, comes).await;
                looked.inspect_err(|why| {
                    if !is_staging {
                        self.not_found(&id, &target, &why.0);
                    }
                })?
            }
            None => self.asked(&payload)?,
        };
        let result = |id: Option<&str>| {
            let mut result = json!({ "targetVersion": waits.speaks, "method": "boot-service" });
            if let Some(id) = id {
                result["updateId"] = json!(id);
            }
            result
        };
        if is_staging {
            if self.installing.load(Ordering::SeqCst) {
                return Err(refusal(ONE_AT_A_TIME));
            }
            say(Step::Stage(json!({ "stage": "downloading" })));
            let around = self.around()?;
            self.ready(&around, &waits).await?;
            say(Step::Done(result(None)));
            return Ok(());
        }
        if self.installing.swap(true, Ordering::SeqCst) {
            return Err(refusal(ONE_AT_A_TIME));
        }
        let stage = |stage: &str| {
            say(Step::Stage(
                json!({ "stage": stage, "updateId": id, "targetVersion": waits.speaks }),
            ));
        };
        stage("downloading");
        let done = match self.hand_over(&id, &waits).await {
            Ok(()) => {
                stage("installing");
                self.follow(&id, || say(Step::Done(result(Some(&id)))))
                    .await
            }
            Err(why) => {
                // How an update outside ends stays noted, also while its program is ending.
                if why.0 != ONE_AT_A_TIME {
                    self.not_found(&id, &waits.version, &why.0);
                }
                Err(why.into())
            }
        };
        // It can be gone, or older than what somebody else has installed.
        self.see_waits();
        self.installing.store(false, Ordering::SeqCst);
        // Whoever pressed meanwhile was told that this one is in progress, and waits for its end.
        let is_its = |record: Record| record.id == id && !record.status.is_open();
        if done.is_err() && journal::read(&self.journal()).is_some_and(is_its) {
            self.tell_again().await;
        }
        done
    }

    /// Starts the program that does it, after everything that can be seen
    /// before.
    async fn hand_over(&self, id: &str, waits: &waiting::Release) -> Result<(), Refused> {
        let around = &*self.around()?;
        let (service, options) = ahead::service(around).await?;
        if options.base_dir != self.options.get().base_dir {
            return Err(Refused(CANNOT.to_owned()));
        }
        // One whose journal the next one would overwrite.
        if service.manager.has_handed_over().await? {
            return Err(Refused(ONE_AT_A_TIME.to_owned()));
        }
        let package = self.ready(around, waits).await?;
        let own = around.program_file.as_ref().and_then(|file| file.parent());
        let own = own.and_then(|own| own.canonicalize().ok());
        let is_installed =
            around.by_hand.is_some() && around.installed_folder().as_ref() == Some(&package);
        let begun = match own.filter(|_| is_installed) {
            Some(own) => Some(by_hand::begun(around, &options.base_dir, own, &package).await?),
            None => {
                around.check_database(&options.base_dir, &package).await?;
                None
            }
        };
        // Whoever installs at this moment. It is let go of for the program.
        drop(command::lock(around)?);
        let program = around.program_file.as_deref().unwrap_or(Path::new(""));
        let path = self.journal();
        let record = Record {
            id: id.to_owned(),
            from_version: self.speaks.to_owned(),
            from_release: self.own.clone().unwrap_or_default(),
            target_version: waits.speaks.clone(),
            release: waits.version.clone(),
            status: match begun {
                Some(_) => Status::Begun,
                None => Status::Pending,
            },
            tries: 0,
            reason: None,
            begun,
            by_hand: around.by_hand.as_ref().map(|it| it.about().clone()),
        };
        journal::write(&path, &record)
            .map_err(|error| Refused(format!("Could not write {}: {error}", path.display())))?;
        tracing::info!("installing talia {}", waits.version);
        let finishes = match around.by_hand {
            Some(_) => by_hand::COMMAND,
            None => press::COMMAND,
        };
        let words = ["service", finishes, id];
        let logs = path.with_file_name("logs");
        let handed = service.manager.hand_over(program, &words, &logs).await;
        handed.inspect_err(|why| self.failed(record, &why.0))
    }

    /// Notes for a client that lost the connection during the download, or that
    /// pressed after another, that there is no update to wait for. One that a
    /// program outside is at stays noted, and so does how this one ended.
    fn not_found(&self, id: &str, target: &str, why: &str) {
        let is_known = |record: Record| record.status.is_open() || record.id == id;
        if journal::read(&self.journal()).is_some_and(is_known) {
            return;
        }
        let record = Record {
            id: id.to_owned(),
            from_version: self.speaks.to_owned(),
            from_release: self.own.clone().unwrap_or_default(),
            target_version: self.speaks.to_owned(),
            release: target.to_owned(),
            status: Status::Pending,
            tries: 0,
            reason: None,
            begun: None,
            by_hand: None,
        };
        self.failed(record, why);
    }

    /// Notes that an update ended that nobody else will say anything of.
    fn failed(&self, mut record: Record, why: &str) {
        record.status = Status::Failed;
        record.reason = Some(why.to_owned());
        if let Err(error) = journal::write(&self.journal(), &record) {
            tracing::warn!(%error, "could not note how the update ended");
        }
    }

    /// Looks after the program outside for as long as this server lives.
    /// `installed` is called once: the service is about to restart.
    async fn follow(&self, id: &str, installed: impl Fn()) -> Result<(), RpcError> {
        let clock = Arc::clone(&self.env.get().clock);
        let (mut told, mut looks) = (false, 0);
        loop {
            clock.sleep(LOOK).await;
            tokio::task::yield_now().await;
            looks += 1;
            // Before the journal is read: it can end between the two.
            let is_over = looks % ASK == 0 && !self.has_program().await;
            let record = journal::read(&self.journal()).filter(|record| record.id == id);
            let Some(record) = record else {
                return Err(refusal("Another update came in between."));
            };
            let why = match record.status {
                Status::Installed | Status::Committed if !told => {
                    told = true;
                    installed();
                    continue;
                }
                // The next server has said so itself.
                Status::Committed => return Ok(()),
                Status::Failed | Status::RolledBack => {
                    let outcome = self.outcome().unwrap_or_default();
                    let why = outcome["reason"].as_str().unwrap_or_default();
                    why.to_owned()
                }
                _ if is_over => {
                    let why = "The program that installs the update ended before it was done. The \
                               version from before runs. `talia update` in a terminal says more.";
                    self.failed(record, why);
                    why.to_owned()
                }
                _ => continue,
            };
            tracing::warn!("the update failed: {}", crate::one_line(&why));
            if told {
                // The client waits for this server's next one.
                self.tell_again().await;
                return Ok(());
            }
            return Err(refusal(why));
        }
    }

    async fn has_program(&self) -> bool {
        let Ok(around) = self.around() else {
            return true;
        };
        let Ok((service, _)) = ahead::service(&around).await else {
            return true;
        };
        service.manager.has_handed_over().await.unwrap_or(true)
    }

    /// `ready` once more, with how the update ended.
    async fn tell_again(&self) {
        let Ok(environment) = self.environment.get().descriptor().await else {
            return;
        };
        let at = self.env.get().now().to_string();
        let mut ready = json!({ "at": at, "environment": environment });
        if let Some(outcome) = self.outcome() {
            ready["updateOutcome"] = outcome;
        }
        self.notices.get().publish_notice("ready", ready);
    }

    /// Begins an update that ends without the client, too.
    fn begin(self: &Arc<Self>, payload: Value) -> mpsc::UnboundedReceiver<Result<Step, RpcError>> {
        let (say, hear) = mpsc::unbounded_channel();
        let updates = Arc::clone(self);
        tokio::spawn(async move {
            let (steps, mut heard) = mpsc::unbounded_channel();
            let updating = updates.update(payload, steps);
            let forward = async {
                while let Some(step) = heard.recv().await {
                    let _ = say.send(Ok(step));
                }
            };
            let (done, ()) = tokio::join!(updating, forward);
            if let Err(why) = done {
                let _ = say.send(Err(why));
            }
        });
        hear
    }
}

/// `server.updateServerWithProgress`.
struct WithProgress(Arc<Updates>);

#[async_trait]
impl Streaming for WithProgress {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let mut steps = self.0.begin(request.payload);
        loop {
            let step = tokio::select! {
                step = steps.recv() => step,
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
            };
            match step {
                Some(Ok(Step::Stage(mut stage))) => {
                    stage["type"] = json!("progress");
                    sink.send(vec![stage]).await?;
                }
                Some(Ok(Step::Done(result))) => {
                    sink.send(vec![json!({ "type": "complete", "result": result })])
                        .await?;
                    return Ok(());
                }
                Some(Err(why)) => return Err(why),
                None => return Err(refusal("The update ended without a word.")),
            }
        }
    }
}

impl Feature for SelfUpdateFeature {
    fn name(&self) -> &'static str {
        "self-update"
    }

    fn register(&self, app: &mut Registry) {
        let serves = self.serves != Serves::Nobody;
        let own = ahead::own_release(&self.around).filter(|_| serves);
        let waits = own.and_then(|_| ahead::newer(&self.around));
        let cannot = ahead::why_not(&self.around, serves).map(str::to_owned);
        let updates = Arc::new(Updates {
            around: Arc::clone(&self.around),
            speaks: self.speaks,
            own: own.map(str::to_owned),
            by_hand: match &self.serves {
                Serves::ByHand(start) => Some(start.clone()),
                _ => None,
            },
            options: app.needs::<ServerOptions>(),
            env: app.needs::<Env>(),
            environment: app.needs::<dyn Environment>(),
            notices: app.needs::<dyn LifecycleNotices>(),
            waits: Mutex::new(waits),
            cannot: Mutex::new(cannot),
            looking: tokio::sync::Mutex::default(),
            installing: AtomicBool::new(false),
        });
        updates.see_policy();
        app.provides::<dyn ServerUpdates>(updates.clone());
        app.stream(
            "server.updateServerWithProgress",
            WithProgress(Arc::clone(&updates)),
        );
        let one = Arc::clone(&updates);
        app.unary("server.updateServer", move |request: RpcRequest| {
            let mut steps = one.begin(request.payload);
            async move {
                while let Some(step) = steps.recv().await {
                    if let Step::Done(result) = step? {
                        return Ok(result);
                    }
                }
                Err(refusal("The update ended without a word."))
            }
        });
        if updates.own.is_some() {
            app.on_start(Phase::Background, move |stop| {
                let updates = Arc::clone(&updates);
                async move {
                    tokio::spawn(async move { updates.look_ahead(stop).await });
                    Ok(())
                }
            });
        }
    }
}
