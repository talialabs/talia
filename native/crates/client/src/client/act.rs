//! What the user does, on an open socket.

use super::calls::{Call, not_reached};
use super::*;

impl Worker {
    /// An answer that there is no connection for.
    pub(super) fn refuse(&self, action: Action) {
        if let Some((_, origin)) = answer_command(action, "") {
            self.unsent(origin, not_reached("Not connected."));
        }
    }

    /// A row was opened or closed while nothing can be asked.
    pub(super) fn want(&mut self, item: String, open: bool) {
        if open {
            self.details.open(item);
        } else {
            self.details.close(&item);
        }
        self.publish_details();
    }

    pub(super) async fn ask_details(&mut self, link: &mut Link) -> Result<(), Ended> {
        match &self.thread {
            Some(thread) => self.details.ask(link, thread).await,
            None => Ok(()),
        }
    }

    pub(super) async fn act(&mut self, link: &mut Link, action: Action) -> Result<(), Ended> {
        match action {
            Action::Close => {
                self.give_up();
                Err(Ended::Closed)
            }
            Action::Keep(done) => {
                self.keep_now(done);
                Ok(())
            }
            Action::Open(thread) => {
                for request in self.open(thread) {
                    link.interrupt(request).await?;
                }
                // Asked for first: reading the copy must not hold the answer back.
                self.subscribe_thread(link).await?;
                self.show_kept_thread().await;
                self.subscribe_vcs(link).await
            }
            Action::Send { thread, message } => {
                let shell = Arc::clone(&self.publisher.borrow().shell);
                let running = shell
                    .thread(&thread)
                    .is_some_and(|thread| thread.state.is_running());
                let id = commands::id("command", random());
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
                let run = Run::new(script, commands::id("terminal", random()));
                let payload = run.open();
                let terminal = run.terminal.clone();
                self.run = Some(run);
                self.publish_run();
                let origin = Origin::Terminal { terminal };
                self.call(link, "terminal.open", payload, origin).await
            }
            Action::CloseRun => {
                let Some(run) = self.run.take() else {
                    return Ok(());
                };
                self.publish_run();
                if let Some(request) = run.request {
                    link.interrupt(request).await?;
                }
                self.call(link, "terminal.close", run.close(), Origin::Other)
                    .await
            }
            Action::SaveScripts { project, scripts } => {
                let id = commands::id("command", random());
                let payload = json!({
                    "type": "project.update", "commandId": id, "projectId": project,
                    "scripts": scripts,
                });
                self.call(link, "projects.mutate", payload, Origin::Other)
                    .await
            }
            Action::Details { item, open: true } => {
                self.details.open(item);
                self.publish_details();
                self.ask_details(link).await
            }
            Action::Details { item, open: false } => {
                let request = self.details.close(&item);
                self.publish_details();
                match request {
                    Some(request) => link.interrupt(request).await,
                    None => Ok(()),
                }
            }
            action @ (Action::Decide { .. } | Action::Answer { .. } | Action::Dismiss { .. }) => {
                let id = commands::id("command", random());
                match answer_command(action, &id) {
                    Some((payload, origin)) => self.command(link, payload, origin).await,
                    None => Ok(()),
                }
            }
            Action::LoadOlder => {
                let Some(thread) = &mut self.thread else {
                    return Ok(());
                };
                if let Some(cursor) = thread.load_older() {
                    let (session, pages) = (self.session.clone(), link.pages.clone());
                    let trust = self.trust.clone();
                    let thread = thread.id().to_owned();
                    tokio::spawn(async move {
                        let page = http::history(&session, &trust, &thread, &cursor).await;
                        // The socket ended meanwhile.
                        let _ = pages.send(Page {
                            thread,
                            cursor,
                            page,
                        });
                    });
                    self.publish_thread();
                }
                Ok(())
            }
            Action::RetryNow => Ok(()),
            Action::Fetch {
                number,
                source,
                decode,
            } => {
                self.get(number, source, decode);
                Ok(())
            }
            Action::Save {
                number,
                folder,
                name,
                bytes,
            } => {
                self.save(number, folder, name, bytes);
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
            action @ (Action::Watch { .. }
            | Action::Tell { .. }
            | Action::Unwatch { .. }
            | Action::Screen { .. }) => {
                self.watching(action);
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

    /// Messages and answers that the server did not confirm, back to whoever wrote them.
    pub(super) fn give_up(&mut self) {
        const WHY: &str = "The server had not confirmed it.";
        for command in std::mem::take(&mut self.commands) {
            if matches!(command.origin, Origin::Message(_) | Origin::Request { .. }) {
                self.unsent(command.origin, not_reached(WHY));
            }
        }
    }

    pub(super) async fn step(
        &mut self,
        link: &mut Link,
        mut sending: Box<Sending>,
    ) -> Result<(), Ended> {
        let (method, payload) = sending.next(&commands::id("command", random()));
        let origin = Origin::Message(sending);
        // Every step of a message may arrive twice: the server takes each once, by its id.
        let call = Call::change(method, payload).repeatable();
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
        let timeout = COMMAND_TIMEOUT;
        let call = Call {
            method,
            payload,
            again: false,
            changes: true,
            timeout,
        };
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
        let mut command = Command {
            method: call.method,
            payload: call.payload,
            request: None,
            deadline: Instant::now() + call.timeout,
            until: (call.again && call.changes).then(|| SystemTime::now() + call.timeout),
            origin,
            again: call.again,
        };
        let sent = command.send(link).await;
        self.commands.push(command);
        sent
    }

    pub(super) fn turn_page(&mut self, page: Page) {
        let Some(thread) = &mut self.thread else {
            return;
        };
        if thread.id() != page.thread {
            return;
        }
        match page.page {
            Ok(rows) => {
                thread.add_older(&page.cursor, rows);
            }
            Err(_) => thread.older_failed(),
        }
        self.publish_thread();
    }

    /// Returns the requests of the rows that were open, to be ended.
    pub(super) fn open(&mut self, thread: Option<String>) -> Vec<RequestId> {
        if thread.as_deref() == self.thread.as_ref().map(ThreadFold::id) {
            return Vec::new();
        }
        let ends = self.details.clear();
        if let Some(kept) = &mut self.kept {
            kept.opened(thread.as_deref());
        }
        self.thread = thread.map(ThreadFold::new);
        self.publish_thread();
        self.publish_details();
        ends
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
