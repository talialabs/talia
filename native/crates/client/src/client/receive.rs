//! What the server says, on an open socket.

use super::opened::{ask_again_after, denied};
use super::*;
use crate::linked;

impl Worker {
    pub(super) async fn receive(&mut self, link: &mut Link, text: &str) -> Result<(), Ended> {
        let Received { message, reply } = link.conversation.receive(text).map_err(Ended::Lost)?;
        if let Some(reply) = reply {
            link.send(reply).await?;
        }
        match message {
            None => Ok(()),
            Some(Message::Defect(reason)) => Err(Ended::Lost(reason)),
            Some(Message::Chunk(id, values)) if id == link.shell => {
                let mut changed = false;
                let mut anew = false;
                let mut back = Vec::new();
                for value in values {
                    // An item this client cannot read must not hide the others.
                    match serde_json::from_str::<ShellItem>(value.get()) {
                        Ok(item) => {
                            changed |= self.shell.apply(item);
                            if let Some(kept) = &mut self.kept {
                                back.extend(kept.list_item(&value, wall()));
                            }
                        }
                        Err(_) => {
                            // One row that cannot be read stays as it was.
                            if !self.shell.is_copied()
                                && let Some(sequence) = crate::wire::unread_row(value.get())
                            {
                                self.shell.apply(ShellItem::Cursor { sequence });
                                // An app that can read it later asks for all, and gets it.
                                if let Some(kept) = &mut self.kept {
                                    kept.list_lacks_a_row();
                                }
                                continue;
                            }
                            // What came from the copy goes, and is no longer drawn.
                            changed |= self.shell.is_copied();
                            anew |= self.shell.unread();
                            if let Some(kept) = &mut self.kept {
                                kept.list_unread();
                            }
                        }
                    }
                }
                // Asked of each batch: a thread can say what the list remembers and not show.
                if self.shell.observe(wall()) || changed {
                    let shell = Arc::new(self.shell.view());
                    self.publish(|view| view.shell = shell);
                }
                if anew {
                    if let Some(interrupt) = link.conversation.interrupt(link.shell) {
                        link.send(interrupt).await?;
                    }
                    self.subscribe_shell(link).await?;
                }
                for thread in back {
                    if let Some(opened) = self.opened(Some(&thread)) {
                        opened.fold.forget_place();
                        opened.asked = false;
                    }
                }
                self.subscribe_threads(link).await?;
                self.subscribe_vcs(link).await
            }
            Some(Message::Chunk(id, values))
                if { self.checkouts.iter() }.any(|one| one.request == Some(id)) =>
            {
                for value in values {
                    let Ok(VcsEvent { local: Some(local) }) = serde_json::from_str(value.get())
                    else {
                        continue;
                    };
                    let revision = vcs::revision(&local);
                    let checkout =
                        { self.checkouts.iter_mut() }.find(|one| one.request == Some(id));
                    let Some(checkout) = checkout else {
                        break;
                    };
                    let changed = local.is_repo && checkout.revision != revision;
                    checkout.revision = revision;
                    checkout.of_before = false;
                    checkout.no_repository = !local.is_repo;
                    checkout.status = vcs::changes(local);
                    let cwd = checkout.cwd.clone();
                    self.publish_threads();
                    if changed {
                        let payload = vcs::preview_request(&cwd);
                        let origin = Origin::Diff { cwd };
                        self.call_again(link, "review.getDiffPreview", payload, origin)
                            .await?;
                    }
                }
                Ok(())
            }
            Some(Message::Chunk(id, values))
                if { self.run.as_ref() }.is_some_and(|run| run.request == Some(id)) =>
            {
                if let Some(run) = &mut self.run {
                    run.events(&values);
                }
                self.publish_run();
                Ok(())
            }
            Some(Message::Chunk(id, values))
                if { self.threads.iter() }.any(|one| one.request == Some(id)) =>
            {
                let opened = { self.threads.iter_mut() }.find(|one| one.request == Some(id));
                let Some(opened) = opened else {
                    return Ok(());
                };
                // Anything of it says that a stream that had failed is back.
                let mut changed = std::mem::take(&mut opened.failed) > 0;
                let thread = &mut opened.fold;
                if changed {
                    thread.clear_problem();
                }
                for value in values {
                    // The word that the copy is complete is nothing to keep.
                    let mut complete = false;
                    let before = thread.sequence();
                    let applied = serde_json::from_str::<ThreadItem>(value.get())
                        .map_err(|error| Gap(error.to_string()))
                        .and_then(|item| {
                            complete = matches!(item, ThreadItem::Synchronized { .. });
                            thread.apply(item)
                        });
                    match applied {
                        Ok(change) => {
                            changed |= change;
                            // Also what this version passes over: a later one may read it, and the
                            // server does not send it again.
                            let is_new = thread.sequence() != before;
                            if (is_new || change && !complete)
                                && let Some(kept) = &mut self.kept
                            {
                                kept.thread_item(thread.id(), &value);
                            }
                            // What was heard until now is of this run of the server.
                            if complete
                                && let Some(log) = thread.log()
                                && let Some(kept) = &mut self.kept
                            {
                                kept.thread_is_of(thread.id(), log);
                            }
                        }
                        Err(Gap(reason)) if thread.sequence().is_none() => {
                            thread.drop_copy();
                            thread.set_problem(format!("This thread cannot be read: {reason}"));
                            changed = true;
                        }
                        Err(Gap(_)) => {
                            thread.forget_place();
                            opened.asked = false;
                            return self.subscribe_threads(link).await;
                        }
                    }
                }
                if changed {
                    if let Some(kept) = &mut self.kept {
                        kept.thread_changed(thread.id(), thread.is_settled());
                    }
                    let id = thread.id().to_owned();
                    self.publish_thread(&id);
                    // An item that ended is asked about once more.
                    self.ask_details(link).await?;
                }
                Ok(())
            }
            Some(Message::Chunk(id, values)) => {
                if let Some(details) = self.details_of(id) {
                    details.frames(id, &values);
                    self.publish_details();
                } else {
                    self.follow_values(id, &values);
                }
                Ok(())
            }
            Some(Message::Exit(id, result)) => {
                if id == link.shell {
                    let why = result
                        .err()
                        .map_or_else(String::new, |refusal| refusal.text);
                    return Err(Ended::Lost(format!("The list of threads ended. {why}")));
                }
                if let Some(checkout) =
                    { self.checkouts.iter_mut() }.find(|one| one.request == Some(id))
                {
                    checkout.request = None;
                    // Nobody says any more that it still is as on the connection before.
                    if std::mem::take(&mut checkout.of_before) {
                        checkout.status = None;
                        checkout.no_repository = false;
                        self.publish_threads();
                    }
                    return Ok(());
                }
                if let Some(run) = &mut self.run
                    && run.request == Some(id)
                {
                    run.request = None;
                    run.opened = false;
                    if let Err(refusal) = result {
                        run.failed(&refusal.text);
                        self.publish_run();
                    }
                    return Ok(());
                }
                let opened = { self.threads.iter_mut() }.find(|one| one.request == Some(id));
                if let Some(opened) = opened {
                    opened.request = None;
                    if let Err(refusal) = result {
                        if !denied(&refusal) {
                            let wait = ask_again_after(opened.failed);
                            opened.again_at = Some(Instant::now() + wait);
                        }
                        opened.failed += 1;
                        opened.fold.drop_copy();
                        opened.fold.set_problem(refusal.text);
                        let thread = opened.fold.id().to_owned();
                        self.publish_thread(&thread);
                    }
                    return Ok(());
                }
                if let Some(details) = self.details_of(id) {
                    details.ended(id, result);
                    self.publish_details();
                    // The item may have ended while it was asked about.
                    return self.ask_details(link).await;
                }
                if self.follow_ended(id, result.as_ref().err()) {
                    return Ok(());
                }
                match self.answered(id, result) {
                    Some(Followup::Diff { cwd, preview }) => {
                        match &preview {
                            Some(known) => self.counted.insert(cwd.clone(), known.clone()),
                            None => self.counted.remove(&cwd),
                        };
                        let checkout = { self.checkouts.iter_mut() }.find(|one| one.cwd == cwd);
                        if let Some(checkout) = checkout {
                            checkout.preview = preview;
                            self.publish_threads();
                        }
                        Ok(())
                    }
                    Some(Followup::Opened { tag, input }) => {
                        // The card may show another action by now, or nothing.
                        if let Some(run) = self.run.as_mut().filter(|run| run.tag() == tag) {
                            run.opened = true;
                            run.attach(link).await?;
                        }
                        let origin = Origin::Typed { tag };
                        self.call(link, "terminal.write", input, origin).await
                    }
                    Some(Followup::Message(sending)) => self.step(link, sending).await,
                    Some(Followup::Answer(payload, origin)) => {
                        self.command(link, payload, origin).await
                    }
                    Some(Followup::Branch(thread, branch)) => {
                        let id = commands::id("command", random());
                        let payload = commands::branch(&id, &thread, &branch);
                        self.command(link, payload, Origin::Switched).await
                    }
                    None => Ok(()),
                }
            }
        }
    }

    /// What a request of an open row was for.
    fn details_of(&mut self, request: RequestId) -> Option<&mut Details> {
        let mut all = self.threads.iter_mut().map(|one| &mut one.details);
        all.find_map(|details| details.has(request).then_some(details))
    }

    /// Returns what there is left to do.
    pub(super) fn answered(
        &mut self,
        id: RequestId,
        result: Result<Option<Box<RawValue>>, Refusal>,
    ) -> Option<Followup> {
        let index = self
            .commands
            .iter()
            .position(|command| command.request == Some(id))?;
        let command = self.commands.remove(index);
        self.answered_after(command.sent.elapsed());
        let value = match result {
            Err(mut refusal) => {
                match command.origin {
                    Origin::Message(mut sending) => {
                        if sending.goes_after(&mut refusal.text) {
                            return Some(Followup::Message(sending));
                        }
                        self.unsent(Origin::Message(sending), refusal);
                    }
                    origin => self.unsent(origin, refusal),
                }
                return None;
            }
            Ok(value) => value.and_then(|value| serde_json::from_str::<Value>(value.get()).ok()),
        };
        match command.origin {
            Origin::Message(mut sending) => {
                let sequence = value.as_ref().and_then(|value| value["sequence"].as_i64());
                if sending.goes_on(value) {
                    return Some(Followup::Message(sending));
                }
                let (thread, message) = (sending.thread, sending.message);
                self.tell(Event::Sent {
                    thread,
                    message,
                    sequence: sequence.unwrap_or_default(),
                });
                None
            }
            Origin::Answer(answering) => {
                let Some(payload) = answering.command(value.as_ref()) else {
                    let refusal = Refusal {
                        tag: String::new(),
                        text: "The server did not keep every picture.".to_owned(),
                    };
                    self.unsent(Origin::Answer(answering), refusal);
                    return None;
                };
                let origin = Origin::Request {
                    thread: answering.thread,
                    request: answering.request,
                    feedback: None,
                };
                Some(Followup::Answer(payload, origin))
            }
            Origin::Switch { thread, branch } => Some(Followup::Branch(thread, branch)),
            Origin::Terminal { tag, input } => Some(Followup::Opened { tag, input }),
            Origin::Typed { tag } => {
                let run = self.run.as_mut().filter(|run| run.tag() == tag);
                if let Some(run) = run {
                    run.typed();
                    self.publish_run();
                }
                None
            }
            Origin::Diff { cwd } => Some(Followup::Diff {
                cwd,
                preview: value.as_ref().and_then(vcs::preview),
            }),
            Origin::Branches { cwd } => {
                let branches = Arc::new((cwd, catalog::branches(&value?)));
                self.publish(|view| view.branches = branches);
                None
            }
            Origin::Called { number } => {
                let mut answer = value.unwrap_or_default();
                // Whoever stands there would be paired with. The person does that by hand.
                if command.method == linked::PAIR && self.gate.active().is_plain() {
                    answer = linked::withhold(&answer);
                    self.tell(Event::OfferWithheld);
                }
                let answer = Ok(answer);
                self.tell(Event::Answered { number, answer });
                None
            }
            Origin::Request { request, .. } => {
                self.tell(Event::Taken { request });
                None
            }
            Origin::Switched | Origin::Other => None,
        }
    }

    pub(super) fn unsent(&self, origin: Origin, refusal: Refusal) {
        // What the server did not refuse itself it may have, unless nothing was sent.
        let lost = refusal.tag == NOT_REACHED && !refusal.never_sent();
        let reason = refusal.text.as_str();
        match origin {
            Origin::Called { number } => self.tell(Event::Answered {
                number,
                answer: Err(refusal),
            }),
            Origin::Message(sending) => {
                // Before the last step nothing of the message itself has gone.
                let maybe_arrived = lost && sending.at_message();
                self.not_sent(sending.thread, sending.message, reason, maybe_arrived);
            }
            // Nothing of the answer itself has gone.
            Origin::Answer(answering) => self.tell(Event::NotAnswered {
                thread: answering.thread,
                request: answering.request,
                feedback: None,
                reason: reason.to_owned(),
                maybe_arrived: false,
            }),
            Origin::Terminal { .. } | Origin::Typed { .. } => self.fail(reason),
            Origin::Request {
                thread,
                request,
                feedback,
            } => self.tell(Event::NotAnswered {
                thread,
                request,
                feedback,
                reason: reason.to_owned(),
                maybe_arrived: lost,
            }),
            Origin::Other => self.fail(reason),
            Origin::Switch { .. } => self.tell(Event::FailedAt {
                title: "Failed to switch ref.",
                reason: reason.to_owned(),
            }),
            Origin::Switched => self.tell(Event::FailedAt {
                title: "Checkout switched, but the thread could not be updated",
                reason: reason.to_owned(),
            }),
            // The counts of the status stay.
            Origin::Branches { .. } | Origin::Diff { .. } => {}
        }
    }
}
