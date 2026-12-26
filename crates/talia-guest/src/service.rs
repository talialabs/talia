//! The share of a thread and what its guest may do with it
//! (`GuestShareService.ts`). Every request asks [`Shares::authorize`] again,
//! so a link that was closed, replaced or has run out stops at once.

use std::io::Read as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderMap;
use futures_util::StreamExt as _;
use futures_util::stream::{self, BoxStream};
use serde_json::{Value, json};
use talia_app::{GuestPass, Need, PublicHost, RpcError, RpcSink, ServerOptions, SinkClosed, Want};
use talia_contracts::{
    BlankStringError, ChatAttachment, GuestMessageId, GuestShareId, ThreadGuestMessageStatus,
    ThreadGuestShare, TrimmedNonEmptyString,
};
use talia_kernel::{
    AttachmentTexts, DispatchError, DispatchOptions, Dispatcher, Env, EventFilter, EventSink,
    ProviderSnapshot, ProviderSnapshots, Reads, RecordFilter, SettingsReader, Subscription,
};
use talia_model::{
    Command, CommandId, EventBody, InternalCommand, RecordField, Thread, ThreadId, TurnItem,
    TurnItemId,
};
use talia_prims::{DateTimeUtc, Random};
use talia_rules::{
    chat_attachment_id, guest_message_files, guest_message_fits, guest_share,
    is_guest_share_expired,
};
use talia_store::Store;
use talia_store::rusqlite::OptionalExtension as _;
use talia_thread_stream::shared::{
    SharedLive, SharedOptions, SharedThread, SharedThreads, strip_file_text,
};
use talia_web::{claims, guests};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::credentials::Credentials;
use crate::images::{SentReplies, host_image_type, matches_signature};
use crate::limits::{Kind, Limits, Place, Turn};
use crate::refusal::Refusal;
use crate::uploads::{Draft, Redeem, Submission, Upload, classify, declared_files};

/// `GUEST_SHARE_TTL_MS`
pub(crate) const SHARE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const SHARE_ID_BYTES: usize = 16;
/// How soon an open stream notices that its link stopped working in a way that
/// is no event of the thread, such as a tunnel that is gone. Closing or
/// replacing the link ends it at once.
pub(crate) const RECHECK: Duration = Duration::from_secs(30);
/// How long after the end of a share its connections are cut: whoever reads has
/// been told by then why it ended.
pub(crate) const GRACE: Duration = Duration::from_secs(5);

/// Why there is no link (`GuestShareCreateError`).
fn not_created(reason: &str) -> RpcError {
    RpcError::Fail(json!({ "_tag": "GuestShareCreateError", "reason": reason }))
}

#[expect(clippy::needless_pass_by_value, reason = "for `map_err`")]
pub(crate) fn died(error: impl ToString) -> RpcError {
    RpcError::Die(error.to_string())
}

pub(crate) struct Shares {
    pub(crate) options: Need<ServerOptions>,
    pub(crate) env: Need<Env>,
    pub(crate) settings: Need<dyn SettingsReader>,
    pub(crate) public: Need<dyn PublicHost>,
    pub(crate) reads: Need<dyn Reads>,
    pub(crate) store: Need<Store>,
    pub(crate) sink: Need<dyn EventSink>,
    pub(crate) dispatcher: Need<dyn Dispatcher>,
    pub(crate) threads: Need<SharedThreads>,
    pub(crate) texts: Need<dyn AttachmentTexts>,
    pub(crate) providers: Want<dyn ProviderSnapshots>,
    pub(crate) random: Arc<dyn Random>,
    pub(crate) credentials: Credentials,
    pub(crate) sent: SentReplies,
    pub(crate) limits: Limits,
}

/// A thread and its share, for somebody who may see them now.
struct Admitted {
    thread: Thread,
    share: ThreadGuestShare,
}

/// A share that worked, and since when its end is listened for.
struct Working {
    thread_id: ThreadId,
    share: ThreadGuestShare,
    sequence: i64,
}

enum Holder {
    Invite,
    Session,
}

/// The thread record an event carries, for the share and the view.
fn thread_of(event: &EventBody) -> Option<&Thread> {
    match event {
        EventBody::ThreadGuestShareUpdated(thread)
        | EventBody::ThreadMetadataUpdated(thread)
        | EventBody::ThreadModelSelectionUpdated(thread)
        | EventBody::ThreadProviderSwitched(thread) => Some(thread),
        _ => None,
    }
}

fn ends_share(event: &EventBody, share_id: &GuestShareId) -> bool {
    match event {
        EventBody::ThreadArchived(_) | EventBody::ThreadDeleted(_) => true,
        event => thread_of(event)
            .is_some_and(|thread| guest_share(thread).is_none_or(|share| share.id != *share_id)),
    }
}

/// The thread's model as the owner's composer labels it, and nothing else of
/// the owner's providers (`guestThreadModel`).
fn model_view(thread: &Thread, providers: &[ProviderSnapshot]) -> Value {
    let selection = &thread.model_selection;
    let provider = { providers.iter() }.find(|found| found.instance_id == selection.instance_id);
    let models = provider.and_then(|provider| serde_json::to_value(&provider.models).ok());
    let model = models
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|models| {
            let slug = selection.model.as_str();
            models.iter().find(|model| model["slug"] == slug)
        });
    let mut view = json!({
        "driver": provider.map(|provider| &provider.driver),
        "name": model.map_or(json!(selection.model), |model| model["name"].clone()),
    });
    for key in ["shortName", "subProvider"] {
        if let Some(value) = model.and_then(|model| model.get(key)) {
            view[key] = value.clone();
        }
    }
    view
}

/// The share as its guest sees it, or nothing before the guest has joined
/// (`guestShareView`).
fn view_event(thread: &Thread, providers: &[ProviderSnapshot]) -> Option<Value> {
    let share = guest_share(thread)?;
    let guest = share.guest_name.as_ref()?;
    let view = json!({
        "shareId": share.id,
        "title": thread.title,
        "guestName": guest,
        "expiresAt": share.expires_at,
        "messages": share.messages,
        "model": model_view(thread, providers),
    });
    Some(json!({ "type": "view", "view": view }))
}

fn has_room(share: &ThreadGuestShare, files: Option<u64>) -> Result<(), Refusal> {
    guest_message_fits(share, files).map_err(|why| Refusal::of_command(Some(why)))
}

fn thread_event(item: Value) -> Value {
    json!({ "type": "thread", "item": item })
}

fn ended() -> Value {
    json!({ "type": "ended" })
}

/// Events for one guest. Nothing happens before somebody reads them, and what
/// makes them stops when nobody does any more.
pub(crate) type Events = BoxStream<'static, Value>;

fn when_read<F>(make: impl FnOnce(mpsc::Sender<Value>) -> F + Send + 'static) -> Events
where
    F: Future<Output = ()> + Send + 'static,
{
    let started = async move {
        let (sender, receiver) = mpsc::channel(16);
        let making = make(sender.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = making => {}
                () = sender.closed() => {}
            }
        });
        stream::unfold(receiver, |mut receiver| async move {
            Some((receiver.recv().await?, receiver))
        })
    };
    stream::once(started).flatten().boxed()
}

/// The frames of a command on their way to a guest.
struct Frames {
    out: mpsc::Sender<Value>,
    /// For what is read before the first of them.
    turn: Option<Turn>,
}

#[async_trait::async_trait]
impl RpcSink for Frames {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        self.turn = None;
        for item in items {
            self.out.send(item).await.map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

impl Shares {
    fn enabled(&self) -> bool {
        self.settings.get().current().guest_sharing_enabled
    }

    fn attachments(&self) -> PathBuf {
        self.options.get().state_dir.join("attachments")
    }

    fn command_id(&self, what: &str) -> Result<CommandId, BlankStringError> {
        let uuid = self.env.get().uuids.v4();
        CommandId::new(format!("server:guest-share:{what}:{uuid}"))
    }

    /// Whether nothing outside the thread keeps the link from working.
    fn is_served(&self, share: &ThreadGuestShare) -> bool {
        self.enabled() && self.public.get().serving().as_deref() == Some(share.host.as_str())
    }

    async fn dispatch(&self, command: InternalCommand) -> Result<(), DispatchError> {
        let options = DispatchOptions::default();
        let command = Command::from(command);
        self.dispatcher.get().dispatch(command, options).await?;
        Ok(())
    }

    /// The same for a guest, who learns only the reasons meant for them.
    async fn dispatch_for_guest(&self, command: InternalCommand) -> Result<(), Refusal> {
        self.dispatch(command).await.map_err(|error| {
            let refusal = match &error {
                DispatchError::Dispatch { cause, .. } | DispatchError::Rejected { cause, .. } => {
                    Refusal::of_command(cause.as_ref().map(ToString::to_string).as_deref())
                }
                _ => Refusal::Rejected,
            };
            if refusal == Refusal::Rejected {
                tracing::warn!(%error, "a guest's request was refused");
            }
            refusal
        })
    }

    /// `guestShare.create`
    pub(crate) async fn create(&self, thread_id: &ThreadId) -> Result<Value, RpcError> {
        if !self.enabled() {
            return Err(not_created("disabled"));
        }
        let host = self.public.get().serving();
        let host = host.and_then(|host| TrimmedNonEmptyString::try_from(host).ok());
        let host = host.ok_or_else(|| not_created("connect_unavailable"))?;
        let share_id = {
            use base64::Engine as _;
            let mut drawn = [0; SHARE_ID_BYTES];
            self.random.fill(&mut drawn);
            let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(drawn);
            GuestShareId::new(id).map_err(died)?
        };
        let now = self.env.get().clock.now_millis();
        let ttl = i64::try_from(SHARE_TTL.as_millis()).unwrap_or(i64::MAX);
        let expires = DateTimeUtc::from_millis(now.saturating_add(ttl))
            .ok_or_else(|| RpcError::Die("the clock is out of range".to_owned()))?;
        let open = InternalCommand::ThreadGuestShareOpen {
            command_id: self.command_id("open").map_err(died)?,
            thread_id: thread_id.clone(),
            share_id: share_id.clone(),
            host: host.clone(),
            expires_at: expires.to_string(),
        };
        self.dispatch(open).await.map_err(|error| {
            tracing::warn!(%error, %thread_id, "a guest link could not be made");
            not_created("thread_unavailable")
        })?;
        let thread = self.reads.get().find_thread(thread_id).await;
        let thread = { thread.ok().flatten() }.ok_or_else(|| not_created("read_failed"))?;
        let share = guest_share(&thread).filter(|share| share.id == share_id);
        let share = share.ok_or_else(|| not_created("changed"))?;
        let credential = self.credentials.invite(&share_id).await;
        let credential = credential.map_err(died)?;
        Ok(json!({ "url": format!("https://{host}/guest#{credential}"), "share": share }))
    }

    async fn find_thread_of(&self, share_id: &GuestShareId) -> Result<Option<ThreadId>, Refusal> {
        let share_id = share_id.as_str().to_owned();
        let read = move |conn: &talia_store::rusqlite::Connection| {
            // Written as the index of migration 152 is.
            const SHARE: &str = "CASE WHEN json_valid(payload_json) \
                 THEN json_extract(payload_json, '$.guestShare.id') END";
            let sql = format!(
                "SELECT thread_id FROM orchestration_v2_projection_threads \
                 WHERE {SHARE} = ?1 AND {SHARE} IS NOT NULL LIMIT 1"
            );
            let found = conn
                .prepare_cached(&sql)?
                .query_row([share_id], |row| row.get::<_, String>(0))
                .optional()?;
            Ok::<_, talia_store::Error>(found)
        };
        let found = self.store.get().read(read).await.map_err(|error| {
            tracing::error!(%error, "could not look for a guest's thread");
            Refusal::Inactive
        })?;
        Ok(found.and_then(|id| ThreadId::new(id).ok()))
    }

    /// Lets in whoever has a good token for a share that still works.
    async fn authorize(&self, token: &str, holder: Holder) -> Result<Admitted, Refusal> {
        let claims = match holder {
            Holder::Session => self.credentials.open_session(token).await,
            Holder::Invite => match self.credentials.open_invite(token).await {
                Some(share_id) => {
                    let thread_id = self.find_thread_of(&share_id).await?;
                    thread_id.map(|thread_id| (thread_id, share_id))
                }
                None => None,
            },
        };
        let (thread_id, share_id) = claims.ok_or(Refusal::Invalid)?;
        let thread = self.reads.get().find_thread(&thread_id).await;
        let thread = { thread.ok().flatten() }.ok_or(Refusal::Inactive)?;
        let share = guest_share(&thread).ok_or(Refusal::Inactive)?.clone();
        let works = share.id == share_id
            && thread.archived_at.is_none()
            && thread.deleted_at.is_none()
            && !is_guest_share_expired(&share, self.env.get().now())
            && (matches!(holder, Holder::Invite) || share.guest_name.is_some())
            && self.is_served(&share);
        if !works {
            return Err(Refusal::Inactive);
        }
        Ok(Admitted { thread, share })
    }

    /// The share a session is for, by its signature alone.
    pub(crate) async fn share_of(&self, session: &str) -> Option<GuestShareId> {
        let (_, share_id) = self.credentials.open_session(session).await?;
        Some(share_id)
    }

    /// The same for an invite.
    pub(crate) async fn invited(&self, credential: &str) -> Option<GuestShareId> {
        self.credentials.open_invite(credential).await
    }

    /// Makes an answer when it is the share's turn. What it reads goes on when
    /// nobody waits for it any more, so its place and its turn are given back
    /// only once it has ended, whoever hangs up. Who hangs up before their turn
    /// has cost nothing.
    pub(crate) async fn in_turn<T: Send + 'static>(
        &self,
        share_id: &GuestShareId,
        answer: impl Future<Output = Result<T, Refusal>> + Send + 'static,
    ) -> Result<(T, Place), Refusal> {
        let place = self.limits.take(share_id, Kind::Answer);
        let place = place.ok_or(Refusal::TooMuchOpen)?;
        let turn = place.turn().await;
        let made = tokio::spawn(async move {
            let _turn = turn;
            Ok((answer.await?, place))
        });
        made.await.map_err(|_| Refusal::Rejected)?
    }

    /// What lets the guest of an [answer](Self::in_turn) in: their connection is
    /// theirs as long as the share works.
    pub(crate) fn pass(self: &Arc<Self>, session: String, place: Place) -> GuestPass {
        let (ended, is_first) = place.ended();
        if is_first {
            tokio::spawn(Arc::clone(self).watch(session, ended.clone()));
        }
        let place = Box::new(place);
        GuestPass { place, ended }
    }

    /// Cuts what the share has open once it works no more: `ended` only reaches
    /// a guest who reads.
    async fn watch(self: Arc<Self>, session: String, nothing_open: CancellationToken) {
        let clock = &self.env.get().clock;
        let ends = async {
            // Most answers are over by then, and cost no look.
            clock.sleep(GRACE).await;
            if let Ok(working) = self.listen(&session).await {
                self.until_over(&session, &working).await;
            }
            clock.sleep(GRACE).await;
            self.share_of(&session).await
        };
        tokio::select! {
            share_id = ends => {
                if let Some(share_id) = share_id {
                    self.limits.cut(&share_id);
                }
            }
            () = nothing_open.cancelled() => {}
        }
    }

    /// Whether the session can still open its share.
    pub(crate) async fn check(&self, session: &str) -> Result<(), Refusal> {
        self.authorize(session, Holder::Session).await.map(|_| ())
    }

    /// Spends an invite. Returns the share and the session for its cookie.
    pub(crate) async fn redeem(&self, asked: Redeem) -> Result<(GuestShareId, String), Refusal> {
        let Admitted { thread, share } = self.authorize(&asked.credential, Holder::Invite).await?;
        let name = asked.name.try_into().map_err(|_| Refusal::BadRequest)?;
        // The decision says so too, but keeps a row of every refusal.
        if share.guest_name.is_some() {
            return Err(Refusal::Used);
        }
        self.dispatch_for_guest(InternalCommand::ThreadGuestShareRedeem {
            command_id: self.command_id("redeem").map_err(|_| Refusal::Rejected)?,
            thread_id: thread.id.clone(),
            share_id: share.id.clone(),
            guest_name: name,
        })
        .await?;
        let session = self.credentials.session(&thread.id, &share.id).await;
        let session = session.map_err(|error| {
            tracing::error!(%error, "could not sign a guest's session");
            Refusal::Rejected
        })?;
        Ok((share.id, session))
    }

    fn stored(&self, attachments: &[ChatAttachment]) -> Vec<PathBuf> {
        let directory = self.attachments();
        { attachments.iter() }
            .filter_map(|file| claims::path_of(&directory, &serde_json::to_value(file).ok()?))
            .collect()
    }

    async fn remove_stored(&self, attachments: &[ChatAttachment]) {
        claims::release(&self.stored(attachments)).await;
    }

    /// Stores the files as the thread's attachments, so a message can wait
    /// longer than an upload may. Sending uses them as they are; dismissing the
    /// message or ending the share deletes them.
    async fn store_uploads(
        &self,
        thread_id: &ThreadId,
        drafts: Vec<Draft>,
        uploads: Vec<Upload>,
    ) -> Result<Vec<ChatAttachment>, Refusal> {
        let directory = self.attachments();
        let mut stored = Vec::new();
        for (draft, upload) in drafts.into_iter().zip(uploads) {
            let file_name = (!draft.is_image).then_some(draft.name.as_str());
            let uuids = &*self.env.get().uuids;
            let written = async {
                let id = guests::new_attachment_id(thread_id.as_str(), file_name, uuids)?;
                let kind = if draft.is_image { "image" } else { "file" };
                let wire = json!({
                    "type": kind, "id": id, "name": draft.name,
                    "mimeType": draft.mime_type, "sizeBytes": upload.bytes.len(),
                });
                let path = claims::path_of(&directory, &wire)?;
                let attachment: ChatAttachment = serde_json::from_value(wire).ok()?;
                let write = async {
                    tokio::fs::create_dir_all(&directory).await?;
                    tokio::fs::write(&path, &upload.bytes).await
                };
                if let Err(error) = write.await {
                    tracing::error!(%error, "could not store a guest's file");
                    claims::release(&[path]).await;
                    return None;
                }
                Some(attachment)
            };
            match written.await {
                Some(attachment) => stored.push(attachment),
                None => {
                    self.remove_stored(&stored).await;
                    return Err(Refusal::Rejected);
                }
            }
        }
        Ok(stored)
    }

    /// Lets in a message before it is read: no other of the share is on its
    /// way, and there is room for one of this length.
    pub(crate) async fn admit_message(
        &self,
        session: &str,
        headers: &HeaderMap,
    ) -> Result<Place, Refusal> {
        let Admitted { share, .. } = self.authorize(session, Holder::Session).await?;
        // First, so that nothing is added between the look and the message.
        let place = self.limits.take(&share.id, Kind::Message);
        let place = place.ok_or(Refusal::Busy)?;
        if let Some(files) = declared_files(headers)? {
            let Admitted { share, .. } = self.authorize(session, Holder::Session).await?;
            has_room(&share, (files > 0).then_some(files))?;
        }
        Ok(place)
    }

    /// Records a guest's message, which waits for the owner. For one that
    /// [`admit_message`](Self::admit_message) let in.
    pub(crate) async fn submit(&self, session: &str, sent: Submission) -> Result<(), Refusal> {
        let Admitted { thread, share } = self.authorize(session, Holder::Session).await?;
        if sent.share_id != share.id.as_str() {
            return Err(Refusal::StalePage);
        }
        if sent.text.is_empty() && sent.uploads.is_empty() {
            return Err(Refusal::Empty);
        }
        // Before anything of it is on the disk.
        let drafts = classify(&sent.uploads)?;
        let bytes = sent
            .uploads
            .iter()
            .map(|file| file.bytes.len() as u64)
            .sum();
        let files = (!drafts.is_empty()).then_some(bytes);
        has_room(&share, files)?;
        let attachments = self.store_uploads(&thread.id, drafts, sent.uploads).await?;
        let submit = async {
            let id = GuestMessageId::new(self.env.get().uuids.v4());
            let command = InternalCommand::ThreadGuestMessageSubmit {
                command_id: self.command_id("submit").map_err(|_| Refusal::Rejected)?,
                thread_id: thread.id.clone(),
                share_id: share.id.clone(),
                guest_message_id: id.map_err(|_| Refusal::Rejected)?,
                text: sent.text,
                attachments: attachments.clone(),
            };
            self.dispatch_for_guest(command).await
        };
        let submitted = submit.await;
        if submitted.is_err() {
            self.remove_stored(&attachments).await;
        } else if !attachments.is_empty() {
            self.texts.get().prepare(&attachments).await;
            self.remove_late_texts(&attachments).await;
        }
        submitted
    }

    /// The message can be dismissed, or the share closed, while the text is
    /// taken out: the clean-up then came too early for it. It removes the file
    /// first, so a file that is still here takes its text along later.
    async fn remove_late_texts(&self, attachments: &[ChatAttachment]) {
        for path in self.stored(attachments) {
            if matches!(tokio::fs::try_exists(&path).await, Ok(false)) {
                claims::release(&[path]).await;
            }
        }
    }

    /// Ends once the link is served no more, as far as the thread cannot say.
    async fn until_not_served(&self, share: &ThreadGuestShare) {
        let mut changes = self.settings.get().changes();
        while self.is_served(share) {
            self.next_look(&mut changes).await;
        }
    }

    /// Ends when the settings change, and after [`RECHECK`] anyway.
    async fn next_look(&self, changes: &mut BoxStream<'static, ()>) {
        tokio::select! {
            Some(()) = changes.next() => {}
            () = self.env.get().clock.sleep(RECHECK) => {}
        }
    }

    fn stream_place(&self, share: &ThreadGuestShare) -> Result<Place, Refusal> {
        let place = self.limits.take(&share.id, Kind::Stream);
        place.ok_or(Refusal::TooMuchOpen)
    }

    async fn until_expired(&self, share: &ThreadGuestShare) {
        let expires = DateTimeUtc::parse(&share.expires_at).map_or(0, DateTimeUtc::millis);
        let left = expires.saturating_sub(self.env.get().clock.now_millis());
        let left = Duration::from_millis(u64::try_from(left).unwrap_or(0));
        self.env.get().clock.sleep(left).await;
    }

    /// Notes a reply that goes to the guest, whose pictures may load from now on.
    fn note(&self, share_id: &GuestShareId, item: &TurnItem) {
        if let TurnItem::AssistantMessage(reply) = item {
            let (thread, id) = (reply.thread_id.as_str(), reply.id.as_str());
            self.sent.note(share_id, thread, id, &reply.text);
        }
    }

    /// The thread as the owner's client gets it, and the share itself.
    pub(crate) async fn stream(
        self: Arc<Self>,
        session: &str,
        options: SharedOptions,
    ) -> Result<Events, Refusal> {
        let Admitted { thread, share } = self.authorize(session, Holder::Session).await?;
        let place = self.stream_place(&share)?;
        let opened = self.threads.get().open(&thread.id, options).await;
        let opened = opened.map_err(|error| {
            tracing::warn!(%error, "a guest's thread could not be read");
            Refusal::Inactive
        })?;
        // The share can end before that read. The live events start after it.
        let now = &opened.thread;
        let is_same = guest_share(now).is_some_and(|now| now.id == share.id)
            && now.archived_at.is_none()
            && now.deleted_at.is_none();
        // Read once: a provider set up later shows after the guest reconnects.
        let providers = { self.providers.get() }.map_or_else(Vec::new, |all| all.current());
        let view = view_event(now, &providers).filter(|_| is_same);
        let view = view.ok_or(Refusal::Inactive)?;
        Ok(when_read(move |out| async move {
            let _place = place;
            let _open = self.sent.open(&share.id);
            // The whole thread, twice: it goes before the stream stays open.
            let SharedThread {
                thread,
                shown,
                snapshot,
                live,
            } = opened;
            drop(thread);
            for item in shown {
                self.note(&share.id, &item);
            }
            let first = vec![view, thread_event(snapshot)];
            let events = self.follow(&share, first, live, &providers, &out);
            tokio::select! {
                () = events => {}
                // A tunnel that is gone, or guest links switched off, closes it
                // without a word, so a tunnel that comes back keeps the guest.
                () = self.until_not_served(&share) => {}
                () = self.until_expired(&share) => {
                    let _ = out.send(ended()).await;
                }
            }
        }))
    }

    async fn follow(
        &self,
        share: &ThreadGuestShare,
        mut ready: Vec<Value>,
        mut live: SharedLive,
        providers: &[ProviderSnapshot],
        out: &mpsc::Sender<Value>,
    ) {
        loop {
            for event in ready.drain(..) {
                if out.send(event).await.is_err() {
                    return;
                }
            }
            // A failed read closes the stream without `ended`: the browser
            // comes back, and is told then whether the link still works.
            let Ok(Some(events)) = live.next().await else {
                return;
            };
            let mut batch = Vec::new();
            let mut has_ended = false;
            for event in events {
                if ends_share(event.body(), &share.id) {
                    has_ended = true;
                    break;
                }
                if let EventBody::TurnItemUpdated(item) = event.body() {
                    self.note(&share.id, item);
                }
                let view = thread_of(event.body()).and_then(|now| view_event(now, providers));
                batch.push(event);
                if let Some(view) = view {
                    let Ok(encoded) = live.encode(std::mem::take(&mut batch)) else {
                        return;
                    };
                    ready.extend(encoded.into_iter().map(thread_event));
                    ready.push(view);
                }
            }
            let Ok(encoded) = live.encode(batch) else {
                return;
            };
            ready.extend(encoded.into_iter().map(thread_event));
            if has_ended {
                ready.push(ended());
                for event in ready {
                    let _ = out.send(event).await;
                }
                return;
            }
        }
    }

    /// An item of the shared thread, read after the check of the session.
    async fn thread_item(
        &self,
        session: &str,
        item_id: &str,
    ) -> Result<(Admitted, TurnItem), Refusal> {
        let admitted = self.authorize(session, Holder::Session).await?;
        let item_id = TurnItemId::new(item_id).map_err(|_| Refusal::Unavailable)?;
        let item = self.threads.get().item(&admitted.thread.id, &item_id).await;
        let item = { item.ok().flatten() }.ok_or(Refusal::Unavailable)?;
        Ok((admitted, item))
    }

    /// One item as the owner's opened row loads it, without the text of files.
    pub(crate) async fn item(&self, session: &str, item_id: &str) -> Result<Value, Refusal> {
        let (_, mut item) = self.thread_item(session, item_id).await?;
        if talia_timeline::is_expired(&item) {
            return Err(Refusal::Unavailable);
        }
        strip_file_text(&mut item);
        Ok(json!({ "item": talia_timeline::detail(item) }))
    }

    /// The file of a page an agent showed in the thread, and its title.
    pub(crate) async fn render(
        &self,
        session: &str,
        item_id: &str,
    ) -> Result<(PathBuf, String), Refusal> {
        let (_, item) = self.thread_item(session, item_id).await?;
        let TurnItem::DynamicTool(tool) = item else {
            return Err(Refusal::Unavailable);
        };
        let page = tool
            .output
            .as_ref()
            .and_then(Option::as_ref)
            .and_then(|output| {
                let name = tool.tool_name.as_ref().map(TrimmedNonEmptyString::as_str);
                talia_timeline::html_page_of_tool(name, output)
            });
        let (id, title) = page.ok_or(Refusal::Unavailable)?;
        let folder = self.attachments();
        let path = guests::path_of_thread(&folder, tool.thread_id.as_str(), &id);
        Ok((path.await.ok_or(Refusal::Unavailable)?, title))
    }

    /// Older turns, as the owner's client pages them.
    pub(crate) async fn history(
        &self,
        session: &str,
        cursor: &str,
        compact_ids: bool,
        compact_item_bodies: bool,
    ) -> Result<Value, Refusal> {
        let Admitted { thread, share } = self.authorize(session, Holder::Session).await?;
        let mut note = |item: &Value| {
            if item["type"] == "assistant_message"
                && let (Some(thread), Some(id), Some(text)) = (
                    item["threadId"].as_str(),
                    item["id"].as_str(),
                    item["text"].as_str(),
                )
            {
                self.sent.note(&share.id, thread, id, text);
            }
        };
        let threads = self.threads.get();
        let page = threads.history(
            &thread.id,
            cursor,
            compact_ids,
            compact_item_bodies,
            &mut note,
        );
        page.await.map_err(|_| Refusal::Unavailable)
    }

    /// Ends when a look at the share finds that it works no more.
    async fn until_revoked(&self, session: &str) {
        let mut changes = self.settings.get().changes();
        while self.check(session).await.is_ok() {
            self.next_look(&mut changes).await;
        }
    }

    /// Ends when an event after `sequence` ends the share, or cannot be read.
    async fn until_ended(&self, thread_id: &ThreadId, share_id: &GuestShareId, sequence: i64) {
        let mut events = self.sink.get().subscribe(Subscription {
            thread_id: Some(thread_id.clone()),
            after_sequence: sequence,
            through_sequence: None,
            kind: None,
            filter: EventFilter::Lifecycle,
            bounded: true,
        });
        while let Some(Ok(stored)) = events.next().await {
            if ends_share(&stored.event.body, share_id) {
                return;
            }
        }
    }

    /// Starts to listen for the end of the share. One that ended before that is
    /// refused here.
    async fn listen(&self, session: &str) -> Result<Working, Refusal> {
        let claims = self.credentials.open_session(session).await;
        let (thread_id, _) = claims.ok_or(Refusal::Invalid)?;
        let sequence = self.sink.get().latest_sequence(Some(&thread_id)).await;
        let sequence = sequence.map_err(|_| Refusal::Unavailable)?;
        let Admitted { share, .. } = self.authorize(session, Holder::Session).await?;
        Ok(Working {
            thread_id,
            share,
            sequence,
        })
    }

    /// Ends with the share, however it ends.
    async fn until_over(&self, session: &str, working: &Working) {
        let Working {
            thread_id,
            share,
            sequence,
        } = working;
        tokio::select! {
            () = self.until_ended(thread_id, &share.id, *sequence) => {}
            () = self.until_expired(share) => {}
            () = self.until_revoked(session) => {}
        }
    }

    /// What a command prints, until it settles or the link ends.
    pub(crate) async fn command_output(
        self: Arc<Self>,
        session: String,
        item_id: &str,
    ) -> Result<Events, Refusal> {
        let (Admitted { share, .. }, item) = self.thread_item(&session, item_id).await?;
        let TurnItem::CommandExecution(command) = item else {
            return Err(Refusal::Unavailable);
        };
        let place = self.stream_place(&share)?;
        let working = self.listen(&session).await?;
        Ok(when_read(move |out| async move {
            let turn = place.turn().await;
            let mut frames = Frames { out, turn };
            let threads = self.threads.get();
            tokio::select! {
                _ = threads.command_output(&command.thread_id, &command.id, &mut frames) => {}
                () = self.until_over(&session, &working) => {}
            }
        }))
    }

    /// A file of the thread or of one of the guest's messages, never one of a
    /// message that was dismissed.
    pub(crate) async fn attachment(
        &self,
        session: &str,
        id: &str,
    ) -> Result<(PathBuf, ChatAttachment), Refusal> {
        let Admitted { thread, share } = self.authorize(session, Holder::Session).await?;
        let is_asked = |file: &&ChatAttachment| chat_attachment_id(file) == id;
        let sent = { share.messages.iter() }
            .filter(|message| message.status != ThreadGuestMessageStatus::Dismissed)
            .flat_map(guest_message_files)
            .find(is_asked);
        let mut found = sent.cloned();
        if found.is_none() {
            let fields = [RecordField::Messages];
            let records = { self.reads.get() }
                .thread_records(&thread.id, &fields, RecordFilter::default())
                .await
                .map_err(|_| Refusal::Unavailable)?;
            let files = records
                .messages
                .iter()
                .flat_map(|message| &message.attachments);
            found = { files }.find(is_asked).cloned();
        }
        // A fork shows messages that stay in the thread it was forked from.
        if found.is_none() && thread.forked_from.is_some() {
            let inherited = self
                .threads
                .get()
                .inherited_attachment(&thread.id, id)
                .await;
            found = inherited.map_err(|_| Refusal::Unavailable)?;
        }
        let found = found.ok_or(Refusal::Unavailable)?;
        let wire = serde_json::to_value(&found).map_err(|_| Refusal::Unavailable)?;
        let path = claims::path_of(&self.attachments(), &wire).ok_or(Refusal::Unavailable)?;
        match tokio::fs::try_exists(&path).await {
            Ok(true) => Ok((path, found)),
            _ => Err(Refusal::Unavailable),
        }
    }

    /// A picture of this machine that a reply the guest was sent shows.
    pub(crate) async fn media(
        &self,
        session: &str,
        path: String,
    ) -> Result<(PathBuf, &'static str), Refusal> {
        let Admitted { share, .. } = self.authorize(session, Holder::Session).await?;
        let mime_type = host_image_type(&path).ok_or(Refusal::Unavailable)?;
        let sent = self.sent.clone();
        let read = move || {
            // The bytes must be the picture the name says.
            let mut header = Vec::new();
            let is_picture = sent.show(&share.id, &path)
                && std::fs::metadata(&path).is_ok_and(|file| file.is_file())
                && std::fs::File::open(&path)
                    .and_then(|file| file.take(12).read_to_end(&mut header))
                    .is_ok()
                && matches_signature(mime_type, &header);
            is_picture.then(|| PathBuf::from(path))
        };
        let path = tokio::task::spawn_blocking(read).await;
        let path = { path.ok().flatten() }.ok_or(Refusal::Unavailable)?;
        Ok((path, mime_type))
    }
}
