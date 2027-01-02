//! What the user does, on an open socket.

use super::calls::{Call, not_reached};
use super::*;

impl Worker {
    /// An answer that there is no connection for.
    pub(super) fn refuse(&self, action: Action) {
        if let Some((_, origin)) = answer_call(action, "") {
            self.unsent(origin, not_reached("Not connected."));
        }
    }

    /// A row was opened or closed while nothing can be asked.
    pub(super) fn want(&mut self, thread: Option<&str>, item: String, open: bool) {
        if let Some(opened) = self.opened(thread) {
            if open {
                opened.details.open(item);
            } else {
                opened.details.close(&item);
            }
        }
        self.publish_details();
    }

    pub(super) async fn ask_details(&mut self, link: &mut Link) -> Result<(), Ended> {
        for one in &mut self.threads {
            one.details.ask(link, &one.fold).await?;
        }
        // What failed is being tried again.
        self.publish_details();
        Ok(())
    }

    pub(super) async fn act(&mut self, link: &mut Link, action: Action) -> Result<(), Ended> {
        match action {
            Action::Close => {
                self.give_up();
                Err(Ended::Closed)
            }
            Action::Keep(done) => {
                // Also what was asked of the server just before: the app may be closing.
                link.out.mark(done.clone());
                self.keep_now(done);
                Ok(())
            }
            Action::Open(thread) => {
                for request in self.open(thread) {
                    link.interrupt(request).await?;
                }
                // First the copy: the server is asked for what is new since.
                self.show_kept_threads().await;
                self.subscribe_threads(link).await?;
                self.subscribe_vcs(link).await
            }
            Action::OnScreen(threads) => {
                for request in self.watch(threads) {
                    link.interrupt(request).await?;
                }
                self.show_kept_threads().await;
                self.subscribe_threads(link).await?;
                self.subscribe_vcs(link).await
            }
            Action::Folders(folders) => {
                self.folders = folders;
                // Also where a thread has it followed already, and nothing new is asked.
                self.publish_threads();
                self.subscribe_vcs(link).await
            }
            Action::Ahead(threads) => {
                for request in self.load_ahead(threads) {
                    link.interrupt(request).await?;
                }
                self.show_kept_threads().await;
                self.subscribe_threads(link).await?;
                Ok(())
            }
            Action::Send { thread, message } => {
                let shell = Arc::clone(&self.publisher.borrow().shell);
                let running = shell
                    .thread(&thread)
                    .is_some_and(|thread| thread.is_running());
                let id = match message.id.as_str() {
                    "" => commands::id("command", random()),
                    given => given.to_owned(),
                };
                let sending = Sending::new(thread, message, id, running);
                self.step(link, Box::new(sending)).await
            }
            Action::Branches { cwd } => {
                let payload = json!({"cwd": cwd, "limit": 200});
                let origin = Origin::Branches { cwd };
                self.call_again(link, "vcs.listRefs", payload, origin).await
            }
            Action::Switch {
                thread,
                cwd,
                branch,
            } => {
                let payload = json!({"cwd": cwd, "refName": branch});
                let origin = Origin::Switch { thread, branch };
                self.call(link, "vcs.switchRef", payload, origin).await
            }
            Action::Queued { thread, run, into } => {
                let id = commands::id("command", random());
                let payload = match into {
                    Some(into) => commands::steer_queued(&id, &thread, &run, &into),
                    None => commands::unqueue(&id, &thread, &run),
                };
                self.command(link, payload, Origin::Other).await
            }
            Action::Stop { thread } => {
                let id = commands::id("command", random());
                self.command(link, commands::stop(&id, &thread), Origin::Other)
                    .await
            }
            Action::Run(script) => {
                if let Some(old) = self.run.take().and_then(|run| run.request) {
                    link.interrupt(old).await?;
                }
                let run = Run::new(script);
                let payload = run.open();
                let (tag, input) = (run.tag(), run.input());
                self.run = Some(run);
                self.publish_run();
                let origin = Origin::Terminal { tag, input };
                self.call(link, "terminal.open", payload, origin).await
            }
            Action::HoldFamily {
                thread,
                list,
                answer,
            } => {
                self.hold_family(&thread, list, &answer);
                Ok(())
            }
            Action::CloseRun => {
                let Some(run) = self.run.take() else {
                    return Ok(());
                };
                self.publish_run();
                match run.request {
                    Some(request) => link.interrupt(request).await,
                    None => Ok(()),
                }
            }
            Action::Details { item, open } => self.details(link, None, item, open).await,
            Action::DetailsOf { thread, item, open } => {
                self.details(link, Some(&thread), item, open).await
            }
            action @ (Action::Decide { .. } | Action::Answer { .. } | Action::Dismiss { .. }) => {
                let id = commands::id("command", random());
                match answer_call(action, &id) {
                    Some((call, origin)) => self.start(link, call, origin).await,
                    None => Ok(()),
                }
            }
            Action::LoadOlder => {
                self.load_older(link, None);
                Ok(())
            }
            Action::LoadOlderOf(thread) => {
                self.load_older(link, Some(&thread));
                Ok(())
            }
            Action::RetryNow => {
                self.hears_press();
                self.look_anew();
                Ok(())
            }
            Action::Reach => {
                self.look_anew();
                Ok(())
            }
            Action::NewOrder(order) => {
                let changed = self.put_in_order(order);
                self.go_by_new_ways(changed)
            }
            Action::PairDirectly(origin) => {
                self.pair_directly(&origin);
                Ok(())
            }
            Action::Unpair(origin) => {
                let changed = self.unpair(&origin);
                self.go_by_new_ways(changed)
            }
            Action::Ways(ways) => {
                let changed = self.change_ways(ways);
                self.go_by_new_ways(changed)
            }
            Action::UseFound { origin, yes } => {
                let changed = self.use_found(&origin, yes);
                self.go_by_new_ways(changed)
            }
            Action::AllowUnencrypted(yes) => {
                let changed = self.allow_unencrypted(yes);
                // Also over one that the server does not tell any more.
                self.go_by_new_ways(changed || !yes && self.gate.at().is_none())
            }
            Action::Hidden(hidden) => {
                self.ways.hide(hidden);
                Ok(())
            }
            Action::Wake(wake) => match self.wakes.take(wake) {
                Some(wake) => {
                    match wake {
                        Wake::Seen => self.look_if_seen(),
                        Wake::Network | Wake::Slept => self.look_anew(),
                    }
                    self.probe(link, wake).await
                }
                None => Ok(()),
            },
            Action::Fetch {
                number,
                source,
                decode,
            } => {
                self.get(number, source, decode);
                Ok(())
            }
            Action::PlayOn { address, open } => {
                self.relay.play(&address, open);
                Ok(())
            }
            Action::Save {
                number,
                folder,
                name,
                bytes,
                over,
            } => {
                self.save(number, folder, name, bytes, over);
                Ok(())
            }
            Action::SnapShot {
                number,
                desktop,
                ask,
                captured_at,
            } => {
                self.snap_shot(number, desktop, ask, captured_at);
                Ok(())
            }
            Action::Upload {
                number,
                path,
                mime,
                bytes,
            } => {
                self.put(number, path, mime, bytes);
                Ok(())
            }
            Action::Voice(ask) => {
                self.voice(ask);
                Ok(())
            }
            Action::ReadAloud(ask) => {
                self.read_aloud(ask);
                Ok(())
            }
            Action::Access { number, ask } => {
                self.access(number, ask);
                Ok(())
            }
            Action::Connect { number, ask } => {
                self.connect_link(number, ask);
                Ok(())
            }
            action @ (Action::Watch { .. }
            | Action::Tell { .. }
            | Action::Unwatch { .. }
            | Action::Screen { .. }
            | Action::Forward { .. }
            | Action::Door { .. }
            | Action::DeviceHub { .. }
            | Action::Host { .. }
            | Action::BrowserFile { .. }) => {
                self.watching(action);
                Ok(())
            }
            Action::Call { number, call } if call.is_posted() => {
                self.post(number, call);
                Ok(())
            }
            Action::Call { number, call } => {
                let origin = Origin::Called { number };
                self.start(link, call.ready(), origin).await
            }
            Action::Follow { number, follow } => self.follow(link, number, follow).await,
            Action::Unfollow { number } => match self.unfollow(number) {
                Some(request) => link.interrupt(request).await,
                None => Ok(()),
            },
        }
    }

    async fn details(
        &mut self,
        link: &mut Link,
        thread: Option<&str>,
        item: String,
        open: bool,
    ) -> Result<(), Ended> {
        let Some(opened) = self.opened(thread) else {
            return Ok(());
        };
        let request = if open {
            opened.details.open(item);
            None
        } else {
            opened.details.close(&item)
        };
        self.publish_details();
        match request {
            Some(request) => link.interrupt(request).await,
            None => self.ask_details(link).await,
        }
    }

    fn load_older(&mut self, link: &Link, thread: Option<&str>) {
        let Some(opened) = self.opened(thread) else {
            return;
        };
        let Some(cursor) = opened.fold.load_older() else {
            return;
        };
        let thread = opened.fold.id().to_owned();
        self.publish_thread(&thread);
        let (keys, pages) = (self.gate.keys(), link.pages.clone());
        tokio::spawn(async move {
            let page = http::history(&keys, &thread, &cursor).await;
            // The socket ended meanwhile.
            let _ = pages.send(Page {
                thread,
                cursor,
                page,
            });
        });
    }

    /// Messages and answers that the server did not confirm, back to whoever wrote them.
    pub(super) fn give_up(&mut self) {
        const WHY: &str = "The server had not confirmed it.";
        for command in std::mem::take(&mut self.commands) {
            if matches!(
                command.origin,
                Origin::Message(_) | Origin::Answer(_) | Origin::Request { .. }
            ) {
                self.unsent(command.origin, not_reached(WHY));
            }
        }
    }

    pub(super) async fn step(
        &mut self,
        link: &mut Link,
        mut sending: Box<Sending>,
    ) -> Result<(), Ended> {
        if sending.stopped {
            // Stop was pressed while its pictures went up: nothing of the message itself has gone.
            let refusal = Refusal {
                tag: String::new(),
                text: crate::send::STOPPED.to_owned(),
            };
            self.unsent(Origin::Message(sending), refusal);
            return Ok(());
        }
        let (method, payload) = sending.next(&commands::id("command", random()));
        let origin = Origin::Message(sending);
        // Every step of a message may arrive twice: the server takes each once, by its id.
        let mut call = Call::change(method, payload).repeatable();
        if method == UPLOAD {
            call = call.within(UPLOAD_TIMEOUT);
        }
        self.start(link, call, origin).await
    }

    /// A command of `orchestration.dispatchCommand`, sent once.
    pub(super) async fn command(
        &mut self,
        link: &mut Link,
        payload: Value,
        origin: Origin,
    ) -> Result<(), Ended> {
        let method = "orchestration.dispatchCommand";
        self.call(link, method, payload, origin).await
    }

    /// Sent once: if the connection ends first, it has failed.
    pub(super) async fn call(
        &mut self,
        link: &mut Link,
        method: &'static str,
        payload: Value,
        origin: Origin,
    ) -> Result<(), Ended> {
        let call = Call::change(method, payload);
        self.start(link, call, origin).await
    }

    /// [`Worker::call`] for a read.
    pub(super) async fn call_again(
        &mut self,
        link: &mut Link,
        method: &'static str,
        payload: Value,
        origin: Origin,
    ) -> Result<(), Ended> {
        let call = Call::read(method, payload);
        self.start(link, call, origin).await
    }

    async fn start(&mut self, link: &mut Link, call: Call, origin: Origin) -> Result<(), Ended> {
        if call.payload["type"] == "thread.stop" {
            self.stops(&call.payload["threadId"]);
        }
        let mut command = Command {
            method: call.method,
            payload: call.payload,
            request: None,
            sent: Instant::now(),
            deadline: Instant::now() + call.timeout,
            until: (call.again && call.changes).then(|| SystemTime::now() + call.timeout),
            origin,
            again: call.again,
        };
        let sent = command.send(link).await;
        self.commands.push(command);
        sent
    }

    /// A Stop goes out: what was sent to `thread` before it starts nothing after it.
    fn stops(&mut self, thread: &Value) {
        for command in &mut self.commands {
            if let Origin::Message(sending) = &mut command.origin
                && *thread == sending.thread
            {
                sending.stopped = true;
            }
        }
    }

    pub(super) fn turn_page(&mut self, page: Page) {
        let Some(opened) = self.opened(Some(&page.thread)) else {
            return;
        };
        match page.page {
            Ok(rows) => {
                opened.fold.add_older(&page.cursor, rows);
            }
            Err(error) => opened.fold.older_failed(Unloaded::from(&error)),
        }
        self.publish_thread(&page.thread);
    }

    pub(super) fn expire(&mut self) {
        let (now, on_the_wall) = (Instant::now(), SystemTime::now());
        let (late, rest) = std::mem::take(&mut self.commands)
            .into_iter()
            .partition(|command| {
                command.deadline <= now || command.until.is_some_and(|until| until <= on_the_wall)
            });
        self.commands = rest;
        let late: Vec<Command> = late;
        for command in late {
            self.unsent(
                command.origin,
                not_reached("The server did not confirm it in time."),
            );
        }
    }

    pub(super) fn not_sent(
        &self,
        thread: String,
        message: Outgoing,
        reason: &str,
        maybe_arrived: bool,
    ) {
        self.tell(Event::NotSent {
            thread,
            message,
            reason: reason.to_owned(),
            maybe_arrived,
        });
    }

    pub(super) fn fail(&self, reason: &str) {
        self.tell(Event::Failed {
            reason: reason.to_owned(),
        });
    }
}
